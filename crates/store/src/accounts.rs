//! 账号名单。

use std::collections::HashMap;

use rusqlite::{Row, params};

use crate::db::now_iso;
use crate::import::NewAccount;
use crate::{Result, Store};

const PASSWORD: &str = "account.password";
const SHARED_SECRET: &str = "account.shared_secret";
const TWO_FACTOR: &str = "account.two_factor_code";
const INITIALIZED: &str = "accounts.initialized";

#[derive(Clone, PartialEq)]
pub struct Account {
    /// Node 版网页用的 id,这边只原样保留
    pub client_id: String,
    pub name: String,
    pub password: String,
    pub shared_secret: String,
    pub two_factor_code: String,
    pub remember: bool,
    pub has_mafile: bool,
    pub steam_id: String,
    pub country: String,
    pub balance: Option<f64>,
    pub currency: Option<i64>,
    pub has_wallet: bool,
    pub active_game: String,
    pub source: String,
}

impl Default for Account {
    fn default() -> Self {
        Self {
            client_id: String::new(),
            name: String::new(),
            password: String::new(),
            shared_secret: String::new(),
            two_factor_code: String::new(),
            remember: true,
            has_mafile: false,
            steam_id: String::new(),
            country: String::new(),
            balance: None,
            currency: None,
            has_wallet: false,
            active_game: "cs2".to_owned(),
            source: String::new(),
        }
    }
}

impl Account {
    pub fn key(&self) -> String {
        account_key(&self.name)
    }
}

pub fn account_key(name: &str) -> String {
    name.trim().to_lowercase()
}

impl Store {
    pub fn accounts(&self) -> Result<Vec<Account>> {
        let mut statement = self.db.prepare_cached("SELECT * FROM accounts ORDER BY position")?;
        let mut rows = statement.query([])?;
        let mut accounts = Vec::new();
        while let Some(row) = rows.next()? {
            accounts.push(self.account_of(row)?);
        }
        Ok(accounts)
    }

    fn account_of(&self, row: &Row<'_>) -> Result<Account> {
        let open = |column: &str, purpose: &str| -> Result<String> {
            match row.get::<_, Option<String>>(column)? {
                Some(sealed) if !sealed.is_empty() => self.vault.decrypt(&sealed, purpose),
                _ => Ok(String::new()),
            }
        };
        Ok(Account {
            client_id: row.get("client_id")?,
            name: row.get("account_name")?,
            password: open("password", PASSWORD)?,
            shared_secret: open("shared_secret", SHARED_SECRET)?,
            two_factor_code: open("two_factor_code", TWO_FACTOR)?,
            remember: row.get("remember")?,
            has_mafile: row.get("has_mafile")?,
            steam_id: row.get("steam_id")?,
            country: row.get("country")?,
            balance: row.get("balance")?,
            currency: row.get("currency")?,
            has_wallet: row.get("has_wallet")?,
            active_game: row.get("active_game")?,
            source: row.get("source")?,
        })
    }

    /// 按账号名合并:已有的只更新填了的密码 / 密钥,新的加到最后。返回 (新增, 更新)。
    pub fn import_accounts(&self, items: &[NewAccount], source: &str) -> Result<(usize, usize)> {
        let mut accounts = self.accounts()?;
        let mut index: HashMap<String, usize> =
            accounts.iter().enumerate().map(|(position, account)| (account.key(), position)).collect();
        let (mut added, mut updated) = (0, 0);
        for item in items {
            let key = account_key(&item.name);
            if key.is_empty() {
                continue;
            }
            let position = match index.get(&key) {
                Some(&position) => {
                    updated += 1;
                    position
                }
                None => {
                    added += 1;
                    accounts.push(Account {
                        name: item.name.trim().to_owned(),
                        source: source.to_owned(),
                        ..Account::default()
                    });
                    index.insert(key, accounts.len() - 1);
                    accounts.len() - 1
                }
            };
            let account = &mut accounts[position];
            if !item.password.is_empty() {
                account.password.clone_from(&item.password);
            }
            if !item.shared_secret.is_empty() {
                account.shared_secret.clone_from(&item.shared_secret);
            }
        }
        self.transaction(|| self.write_accounts(&accounts))?;
        Ok((added, updated))
    }

    pub(crate) fn write_accounts(&self, accounts: &[Account]) -> Result<()> {
        self.db.execute("DELETE FROM accounts", [])?;
        for (position, account) in accounts.iter().enumerate() {
            self.insert_account(account, position)?;
        }
        self.set_setting(INITIALIZED, &true)
    }

    fn insert_account(&self, account: &Account, position: usize) -> Result<()> {
        let seal = |value: &str, purpose: &str| -> Result<Option<String>> {
            if value.is_empty() { Ok(None) } else { self.vault.encrypt(value, purpose).map(Some) }
        };
        self.db
            .prepare_cached(
                "INSERT INTO accounts (
                    account_key, account_name, position, client_id, password, shared_secret, two_factor_code,
                    remember, has_mafile, steam_id, country, balance, currency, has_wallet, active_game, source,
                    updated_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )?
            .execute(params![
                account.key(),
                account.name,
                position as i64,
                account.client_id,
                seal(&account.password, PASSWORD)?,
                seal(&account.shared_secret, SHARED_SECRET)?,
                seal(&account.two_factor_code, TWO_FACTOR)?,
                account.remember,
                account.has_mafile,
                account.steam_id,
                account.country,
                account.balance,
                account.currency,
                account.has_wallet,
                account.active_game,
                account.source,
                now_iso(),
            ])?;
        Ok(())
    }

    /// 登录后更新账号的资料;空的 steam_id / country 不覆盖。
    pub fn update_profile(&self, name: &str, steam_id: &str, country: &str) -> Result<()> {
        self.db.execute(
            "UPDATE accounts SET steam_id = COALESCE(NULLIF(?, ''), steam_id),
                country = COALESCE(NULLIF(?, ''), country), updated_at = ? WHERE account_key = ?",
            params![steam_id, country, now_iso(), account_key(name)],
        )?;
        Ok(())
    }

    /// 还不知道国家时才填。
    pub fn guess_country(&self, name: &str, country: &str) -> Result<()> {
        self.db.execute(
            "UPDATE accounts SET country = ? WHERE account_key = ? AND COALESCE(country, '') = ''",
            params![country, account_key(name)],
        )?;
        Ok(())
    }

    pub fn update_wallet(
        &self,
        name: &str,
        has_wallet: bool,
        balance: Option<f64>,
        currency: Option<i64>,
    ) -> Result<()> {
        self.db.execute(
            "UPDATE accounts SET has_wallet = ?, balance = ?, currency = ?, updated_at = ? WHERE account_key = ?",
            params![has_wallet, balance, currency, now_iso(), account_key(name)],
        )?;
        Ok(())
    }

    /// 删账号,连同它的 maFile、登录会话、分组和代理绑定。
    pub fn remove_accounts(&self, names: &[String]) -> Result<()> {
        let mut proxies = self.proxies()?;
        self.transaction(|| {
            for name in names {
                let key = account_key(name);
                for table in ["accounts", "mafiles", "account_group_members", "steam_login_intents"] {
                    self.db.execute(&format!("DELETE FROM {table} WHERE account_key = ?"), [&key])?;
                }
                self.db.execute("DELETE FROM settings WHERE key = ?", [crate::profile::backup_key(&key)])?;
                self.remove_session(name)?;
                proxies.accounts.remove(&key);
            }
            self.set_proxies(&proxies)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, password: &str, secret: &str) -> NewAccount {
        NewAccount { name: name.into(), password: password.into(), shared_secret: secret.into() }
    }

    #[test]
    fn import_merges_by_name_and_keeps_order() {
        let store = Store::in_memory().unwrap();
        assert_eq!(store.import_accounts(&[item("Alice", "a", "s"), item("bob", "b", "")], "text").unwrap(), (2, 0));
        store.update_profile("alice", "76561198000000001", "CN").unwrap();
        store.update_wallet("ALICE", true, Some(12.5), Some(23)).unwrap();
        assert_eq!(store.import_accounts(&[item("ALICE", "new", ""), item("carol", "c", "")], "csv").unwrap(), (1, 1));
        let accounts = store.accounts().unwrap();
        assert_eq!(accounts.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Alice", "bob", "carol"]);
        let alice = &accounts[0];
        assert_eq!((alice.password.as_str(), alice.shared_secret.as_str()), ("new", "s"));
        assert_eq!(
            (alice.steam_id.as_str(), alice.balance, alice.currency),
            ("76561198000000001", Some(12.5), Some(23))
        );
        let raw: String = store.db.query_row("SELECT password FROM accounts LIMIT 1", [], |row| row.get(0)).unwrap();
        assert!(raw.starts_with("v1."), "密码要加密存");
        store.remove_accounts(&["alice".into()]).unwrap();
        assert_eq!(store.accounts().unwrap().len(), 2);
    }
}
