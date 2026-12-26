//! 字段级加密,格式和 Node 版的 src/core/vault.ts 相同:
//! `v1.<主密钥指纹 8 位>.<base64url(iv | authTag | 密文)>`,AES-256-GCM,用途(purpose)作为 AAD。

use std::fs;
use std::io::Write;
use std::path::Path;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::alphabet::STANDARD as STANDARD_ALPHABET;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, STANDARD, URL_SAFE_NO_PAD};
use base64::engine::DecodePaddingMode;
use sha2::{Digest, Sha256};

use crate::{Error, Result};

const KEY_BYTES: usize = 32;
const IV_BYTES: usize = 12;
const TAG_BYTES: usize = 16;

const LENIENT: GeneralPurpose = GeneralPurpose::new(
    &STANDARD_ALPHABET,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

pub struct Vault {
    cipher: Aes256Gcm,
    key_id: String,
}

impl Vault {
    pub fn new(key: &[u8; KEY_BYTES]) -> Self {
        let digest = Sha256::new().chain_update("steam-tools/key-id/").chain_update(key).finalize();
        let key_id = digest[..4].iter().map(|byte| format!("{byte:02x}")).collect();
        Self { cipher: Aes256Gcm::new(key.into()), key_id }
    }

    /// 读主密钥文件;没有就生成一把。
    pub fn load(file: &Path) -> Result<Self> {
        if file.exists() {
            return Self::from_file(file);
        }
        let key: [u8; KEY_BYTES] = random()?;
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        // create_new:万一文件刚好出现了,绝不覆盖
        let mut out = fs::OpenOptions::new().write(true).create_new(true).open(file)?;
        out.write_all(format!("{}\n", STANDARD.encode(key)).as_bytes())?;
        out.sync_all()?;
        Ok(Self::new(&key))
    }

    /// 只读已有的主密钥文件,不会生成。
    pub fn from_file(file: &Path) -> Result<Self> {
        let text = fs::read_to_string(file)?;
        let key = decode_key(text.trim()).ok_or(Error::BadMasterKey)?;
        Ok(Self::new(&key))
    }

    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    pub fn encrypt(&self, plaintext: &str, purpose: &str) -> Result<String> {
        let iv: [u8; IV_BYTES] = random()?;
        let payload = Payload { msg: plaintext.as_bytes(), aad: purpose.as_bytes() };
        let mut body = self.cipher.encrypt(Nonce::from_slice(&iv), payload).map_err(|_| Error::BadSecret)?;
        // aes-gcm 把 tag 放在最后,Node 版放在密文前面
        let tag = body.split_off(body.len() - TAG_BYTES);
        let raw = [&iv[..], &tag, &body].concat();
        Ok(format!("v1.{}.{}", self.key_id, URL_SAFE_NO_PAD.encode(raw)))
    }

    pub fn decrypt(&self, sealed: &str, purpose: &str) -> Result<String> {
        let mut parts = sealed.split('.');
        let (Some("v1"), Some(key_id), Some(body), None) = (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(Error::BadSecret);
        };
        if key_id != self.key_id {
            return Err(Error::WrongMasterKey);
        }
        let raw = URL_SAFE_NO_PAD.decode(body).map_err(|_| Error::BadSecret)?;
        if raw.len() < IV_BYTES + TAG_BYTES {
            return Err(Error::BadSecret);
        }
        let (iv, rest) = raw.split_at(IV_BYTES);
        let (tag, body) = rest.split_at(TAG_BYTES);
        let msg = [body, tag].concat();
        let payload = Payload { msg: &msg, aad: purpose.as_bytes() };
        let plain = self.cipher.decrypt(Nonce::from_slice(iv), payload).map_err(|_| Error::BadSecret)?;
        String::from_utf8(plain).map_err(|_| Error::BadSecret)
    }
}

fn decode_key(text: &str) -> Option<[u8; KEY_BYTES]> {
    if text.len() == KEY_BYTES * 2 && text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        let mut key = [0; KEY_BYTES];
        for (index, byte) in key.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
        }
        return Some(key);
    }
    LENIENT.decode(text).ok()?.try_into().ok()
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| Error::Random)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_other_purpose_tampering_and_other_key() {
        let vault = Vault::new(&[7; 32]);
        let sealed = vault.encrypt("密码 pa:ss", "account.password").unwrap();
        assert_eq!(vault.decrypt(&sealed, "account.password").unwrap(), "密码 pa:ss");
        assert!(matches!(vault.decrypt(&sealed, "mafile"), Err(Error::BadSecret)));
        let mut tampered = sealed.clone().into_bytes();
        let middle = tampered.len() - 10;
        tampered[middle] = if tampered[middle] == b'A' { b'B' } else { b'A' };
        assert!(vault.decrypt(std::str::from_utf8(&tampered).unwrap(), "account.password").is_err());
        assert!(matches!(Vault::new(&[8; 32]).decrypt(&sealed, "account.password"), Err(Error::WrongMasterKey)));
    }

    #[test]
    fn key_text_can_be_hex_or_base64() {
        assert_eq!(decode_key(&"0a".repeat(32)), Some([10; 32]));
        assert_eq!(decode_key(&STANDARD.encode([10; 32])), Some([10; 32]));
        assert_eq!(decode_key("AAAA"), None);
    }
}
