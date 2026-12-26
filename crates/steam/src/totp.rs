//! 手机令牌:登录验证码、确认用的签名和设备 ID。

use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, Mac};
use sha1::{Digest, Sha1};

const ALPHABET: &[u8; 26] = b"23456789BCDFGHJKMNPQRTVWXY";
pub const PERIOD: i64 = 30;

/// Steam 时间减本机时间(秒),查到后所有验证码和签名都按它算
static OFFSET: AtomicI64 = AtomicI64::new(0);

pub fn set_offset(seconds: i64) {
    OFFSET.store(seconds, Ordering::Relaxed);
}

/// Steam 现在的时间(秒)。
pub fn now() -> i64 {
    let local = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO).as_secs();
    local as i64 + OFFSET.load(Ordering::Relaxed)
}

/// 密钥是 base64;有的工具存成 40 位十六进制。
fn decode_secret(secret: &str) -> Option<Vec<u8>> {
    let secret = secret.trim();
    if secret.len() == 40 && secret.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return (0..40).step_by(2).map(|at| u8::from_str_radix(&secret[at..at + 2], 16).ok()).collect();
    }
    STANDARD.decode(secret).ok().filter(|key| !key.is_empty())
}

fn hmac(key: &[u8], data: &[u8]) -> [u8; 20] {
    let mut mac = <Hmac<Sha1> as Mac>::new_from_slice(key).expect("HMAC 接受任意长度的密钥");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

/// `time` 这一刻的 5 位验证码;密钥格式不对为 None。
pub fn auth_code(shared_secret: &str, time: i64) -> Option<String> {
    let key = decode_secret(shared_secret)?;
    let digest = hmac(&key, &((time / PERIOD) as u64).to_be_bytes());
    let start = usize::from(digest[19] & 0x0f);
    let mut value =
        u32::from_be_bytes([digest[start], digest[start + 1], digest[start + 2], digest[start + 3]]) & 0x7fff_ffff;
    let mut code = String::with_capacity(5);
    for _ in 0..5 {
        code.push(char::from(ALPHABET[value as usize % ALPHABET.len()]));
        value /= ALPHABET.len() as u32;
    }
    Some(code)
}

/// 手机确认接口的签名。
pub fn confirmation_key(identity_secret: &str, time: i64, tag: &str) -> Option<String> {
    let key = decode_secret(identity_secret)?;
    let data = [&(time as u64).to_be_bytes()[..], tag.as_bytes()].concat();
    Some(STANDARD.encode(hmac(&key, &data)))
}

/// 按 SteamID 算的设备 ID,maFile 里没有时用。
pub fn device_id(steam_id: &str) -> String {
    let hex: String = Sha1::digest(steam_id.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect();
    format!("android:{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 对照值由 Node 版用的 steam-totp 库算出,密钥是假的。
    const SECRET: &str = "ZmFrZSBzaGFyZWQgc2VjcmV0IDE=";

    #[test]
    fn codes_match_steam_totp() {
        for (time, code) in [(1600000000, "BB9VP"), (1700000029, "5TYKT"), (1700000030, "5TYKT"), (1790000000, "38T2P")]
        {
            assert_eq!(auth_code(SECRET, time).unwrap(), code);
            assert_eq!(auth_code("66616b6520736861726564207365637265742031", time).unwrap(), code);
        }
        assert_eq!(auth_code("不是密钥", 0), None);
    }

    #[test]
    fn confirmation_key_and_device_id_match_steam_totp() {
        assert_eq!(confirmation_key(SECRET, 1700000000, "conf").unwrap(), "b2L1UraTwofQNb2hXo9PoSM4HiQ=");
        assert_eq!(device_id("76561198000000001"), "android:ca748b58-133d-73d0-adcd-109baa02c0fa");
    }
}
