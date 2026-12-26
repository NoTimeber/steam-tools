//! maFile:整份加密存,只在用到时解开。

use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use crate::db::now_iso;
use crate::{Error, Result, Store, account_key};

const PURPOSE: &str = "mafile";

/// 从 maFile 里取出来用的几项,没有的为空。
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secrets {
    pub shared_secret: String,
    pub identity_secret: String,
    pub device_id: String,
    pub steam_id: String,
    pub refresh_token: String,
}

fn field(value: &Value, names: &[&str]) -> String {
    names
        .iter()
        .find_map(|name| match value.get(name)? {
            Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_owned()),
            Value::Number(number) if number.as_u64() != Some(0) => Some(number.to_string()),
            _ => None,
        })
        .unwrap_or_default()
}

pub fn secrets_of(mafile: &Value) -> Secrets {
    let session = mafile.get("Session").unwrap_or(&Value::Null);
    let steam_id = field(mafile, &["SteamID", "steamID", "steam_id"]);
    Secrets {
        shared_secret: field(mafile, &["shared_secret", "sharedSecret"]),
        identity_secret: field(mafile, &["identity_secret", "identitySecret"]),
        device_id: field(mafile, &["device_id", "deviceId"]),
        steam_id: if steam_id.is_empty() { field(session, &["SteamID", "steamID"]) } else { steam_id },
        refresh_token: field(session, &["RefreshToken", "refreshToken"]),
    }
}

/// 解析一个 maFile 文件,返回账号名和内容。
pub fn parse(text: &str) -> Result<(String, Value)> {
    let value: Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| Error::invalid("不是有效的 maFile"))?;
    let name = field(&value, &["account_name", "accountName"]);
    if name.is_empty() {
        return Err(Error::invalid("缺少 account_name"));
    }
    if !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-')) {
        return Err(Error::invalid("账号名包含非法字符，无法保存"));
    }
    Ok((name, value))
}

impl Store {
    /// 存 maFile;名单里没有这个账号就加上。
    pub fn import_mafile(&self, name: &str, mafile: &Value) -> Result<()> {
        let secrets = secrets_of(mafile);
        let known = self.accounts()?.iter().any(|account| account.key() == account_key(name));
        if !known {
            let item = crate::NewAccount {
                name: name.to_owned(),
                password: String::new(),
                shared_secret: secrets.shared_secret,
            };
            self.import_accounts(&[item], "mafile")?;
        }
        self.transaction(|| {
            self.put_mafile(name, mafile)?;
            self.db.execute("UPDATE accounts SET has_mafile = 1 WHERE account_key = ?", [account_key(name)])?;
            Ok(())
        })?;
        self.update_profile(name, &secrets.steam_id, "")
    }

    pub(crate) fn put_mafile(&self, name: &str, mafile: &Value) -> Result<()> {
        self.db.execute(
            "INSERT INTO mafiles (account_key, account_name, steam_id, data, updated_at) VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(account_key) DO UPDATE SET account_name = excluded.account_name,
                steam_id = excluded.steam_id, data = excluded.data, updated_at = excluded.updated_at",
            params![
                account_key(name),
                name,
                secrets_of(mafile).steam_id,
                self.vault.encrypt(&mafile.to_string(), PURPOSE)?,
                now_iso(),
            ],
        )?;
        Ok(())
    }

    pub fn mafile_secrets(&self, name: &str) -> Result<Option<Secrets>> {
        let sealed: Option<String> = self
            .db
            .prepare_cached("SELECT data FROM mafiles WHERE account_key = ?")?
            .query_row([account_key(name)], |row| row.get(0))
            .optional()?;
        let Some(sealed) = sealed else { return Ok(None) };
        let value: Value = serde_json::from_str(&self.vault.decrypt(&sealed, PURPOSE)?)?;
        Ok(Some(secrets_of(&value)))
    }

    pub(crate) fn all_mafiles(&self) -> Result<Vec<(String, Value)>> {
        let mut statement = self.db.prepare("SELECT account_name, data FROM mafiles")?;
        let rows = statement
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(name, sealed)| Ok((name, serde_json::from_str(&self.vault.decrypt(&sealed, PURPOSE)?)?)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mafile_adds_account_and_keeps_big_steam_id() {
        let store = Store::in_memory().unwrap();
        let text = r#"{"account_name":"alice","shared_secret":"s","identity_secret":"i","device_id":"android:1",
            "Session":{"SteamID":76561198000000001,"RefreshToken":"r"}}"#;
        let (name, value) = parse(text).unwrap();
        store.import_mafile(&name, &value).unwrap();
        let account = &store.accounts().unwrap()[0];
        assert!(account.has_mafile);
        assert_eq!(account.steam_id, "76561198000000001");
        let secrets = store.mafile_secrets("ALICE").unwrap().unwrap();
        assert_eq!((secrets.identity_secret.as_str(), secrets.refresh_token.as_str()), ("i", "r"));
        assert!(parse(r#"{"account_name":"../x"}"#).is_err());
        assert!(parse("{}").is_err());
    }
}
