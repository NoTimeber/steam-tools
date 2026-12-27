//! 换取校验参数(uk)时用的加密:内容用随机 AES 密钥加密,密钥再用固定的 RSA 公钥加密。

use aes::Aes128;
use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rand_core::OsRng;
use rsa::pkcs8::DecodePublicKey;
use rsa::{Pkcs1v15Encrypt, RsaPublicKey};

const BLOCK: usize = 16;
const PUBLIC_KEY: &str = concat!(
    "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAv9BDdhCDahZNFuJeesx3",
    "gzoQfD7pE0AeWiNBZlc21ph6kU9zd58X/1warV3C1VIX0vMAmhOcj5u86i+L2Lb",
    "2V68dX2Nb70MIDeW6Ibe8d0nF8D30tPsM7kaAyvxkY6ECM6RHGNhV4RrzkHmf5D",
    "eR9bybQGE0A9jcjuxszD1wsW/n19eeom7MroHqlRorp5LLNR8bSbmhTw6M/RQ/F",
    "m3lKjKcvs1QNVyBNimrbD+ZVPE/KHSZLQ1jdF6tppvFnGxgJU9NFmxGFU0hx6cZ",
    "iQHkhOQfGDFkElxgtj8gFJ1narTwYbvfe5nGSiznv/EUJSjTHxzX1TEkex0+5j4",
    "vSANt1QIDAQAB",
);

pub struct Crypt {
    key: [u8; BLOCK],
}

impl Crypt {
    pub fn new(key: [u8; BLOCK]) -> Self {
        Self { key }
    }

    fn cipher(&self) -> Aes128 {
        Aes128::new(GenericArray::from_slice(&self.key))
    }

    /// 加密后的 AES 密钥,base64。
    pub fn sealed_key(&self) -> Option<String> {
        let key = RsaPublicKey::from_public_key_der(&STANDARD.decode(PUBLIC_KEY).ok()?).ok()?;
        Some(STANDARD.encode(key.encrypt(&mut OsRng, Pkcs1v15Encrypt, &self.key).ok()?))
    }

    /// AES-128-ECB、PKCS7 补齐,base64。
    pub fn encrypt(&self, text: &str) -> String {
        let mut bytes = text.as_bytes().to_vec();
        let pad = BLOCK - bytes.len() % BLOCK;
        bytes.resize(bytes.len() + pad, pad as u8);
        let cipher = self.cipher();
        for block in bytes.as_chunks_mut::<BLOCK>().0 {
            cipher.encrypt_block(GenericArray::from_mut_slice(block));
        }
        STANDARD.encode(bytes)
    }

    pub fn decrypt(&self, text: &str) -> Option<String> {
        let mut bytes = STANDARD.decode(text.trim()).ok()?;
        if bytes.is_empty() || bytes.len() % BLOCK != 0 {
            return None;
        }
        let cipher = self.cipher();
        for block in bytes.as_chunks_mut::<BLOCK>().0 {
            cipher.decrypt_block(GenericArray::from_mut_slice(block));
        }
        let pad = usize::from(*bytes.last()?);
        if !(1..=BLOCK).contains(&pad) || !bytes.iter().rev().take(pad).all(|byte| usize::from(*byte) == pad) {
            return None;
        }
        bytes.truncate(bytes.len() - pad);
        String::from_utf8(bytes).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_as_node() {
        let crypt = Crypt::new(*b"0123456789abcdef");
        // node:crypto 的 aes-128-ecb 算出来的
        assert_eq!(crypt.encrypt(r#"{"iud":"x"}"#), SEALED);
        assert_eq!(crypt.decrypt(SEALED).as_deref(), Some(r#"{"iud":"x"}"#));
        assert_eq!(crypt.decrypt("AAAA"), None);
        assert_eq!(STANDARD.decode(crypt.sealed_key().unwrap()).unwrap().len(), 256);
        for text in ["", "正好十六个字节吗", "0123456789abcdef"] {
            assert_eq!(crypt.decrypt(&crypt.encrypt(text)).as_deref(), Some(text));
        }
    }

    const SEALED: &str = "XeewlKPZ9vHV0Jq5AaBH3A==";
}
