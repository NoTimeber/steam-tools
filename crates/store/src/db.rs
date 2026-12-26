//! 打开数据库、执行迁移、读写 settings 表,以及从旧版复制数据。

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::time::Duration;

use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::schema::MIGRATIONS;
use crate::vault::Vault;
use crate::{Error, Result};

const KEY_ID: &str = "vault.keyId";
const DB_FILE: &str = "steam-tools.db";
const KEY_FILE: &str = "master.key";

pub struct Store {
    pub(crate) db: Connection,
    pub(crate) vault: Vault,
}

pub(crate) fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

impl Store {
    /// 打开 `home/data/steam-tools.db`,主密钥在 `home/secrets/master.key`;没有就新建。
    pub fn open(home: &Path) -> Result<Self> {
        let data = home.join("data");
        let (db_file, key_file) = (data.join(DB_FILE), home.join("secrets").join(KEY_FILE));
        fs::create_dir_all(&data)?;
        // 有数据却没有密钥:生成新密钥也解不开旧数据,直接报错
        if db_file.exists() && !key_file.exists() {
            return Err(Error::Missing(key_file));
        }
        let vault = Vault::load(&key_file)?;
        let db = Connection::open(db_file)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        Self::with(db, vault)
    }

    /// 只在内存里的库,测试用。
    pub fn in_memory() -> Result<Self> {
        Self::with(Connection::open_in_memory()?, Vault::new(&[1; 32]))
    }

    fn with(db: Connection, vault: Vault) -> Result<Self> {
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.pragma_update(None, "foreign_keys", "ON")?;
        let store = Self { db, vault };
        store.migrate()?;
        match store.setting::<String>(KEY_ID)? {
            Some(id) if id != store.vault.key_id() => return Err(Error::WrongMasterKey),
            Some(_) => {}
            None => store.set_setting(KEY_ID, &store.vault.key_id())?,
        }
        Ok(store)
    }

    fn migrate(&self) -> Result<()> {
        self.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version    INTEGER PRIMARY KEY,
                name       TEXT NOT NULL,
                applied_at TEXT NOT NULL
            )",
        )?;
        let applied: BTreeSet<i64> = self
            .db
            .prepare("SELECT version FROM schema_migrations")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for migration in MIGRATIONS.iter().filter(|item| !applied.contains(&item.version)) {
            self.transaction(|| {
                self.db.execute_batch(migration.sql)?;
                self.db.execute(
                    "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?, ?, ?)",
                    params![migration.version, migration.name, now_iso()],
                )?;
                Ok(())
            })?;
        }
        Ok(())
    }

    /// 不能嵌套。
    pub(crate) fn transaction<T>(&self, run: impl FnOnce() -> Result<T>) -> Result<T> {
        let transaction = self.db.unchecked_transaction()?;
        let result = run()?;
        transaction.commit()?;
        Ok(result)
    }

    pub fn setting<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let text: Option<String> =
            self.db.query_row("SELECT value FROM settings WHERE key = ?", [key], |row| row.get(0)).optional()?;
        Ok(text.map(|text| serde_json::from_str(&text)).transpose()?)
    }

    pub fn set_setting(&self, key: &str, value: &impl Serialize) -> Result<()> {
        self.db.execute(
            "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            params![key, serde_json::to_string(value)?, now_iso()],
        )?;
        Ok(())
    }

    /// 把旧版(Node 版)文件夹里的账号、分组、maFile、登录会话和代理复制进来。
    /// 旧数据库只读打开,旧文件一个字节都不改;返回复制的账号数。
    /// 这边必须还没有账号:免得把两份名单混在一起。
    pub fn copy_from_old(&self, old_home: &Path) -> Result<usize> {
        if !self.accounts()?.is_empty() {
            return Err(Error::invalid("这里已经有账号了，只能在名单为空时从旧版复制"));
        }
        let (db_file, key_file) = (old_home.join("data").join(DB_FILE), old_home.join("secrets").join(KEY_FILE));
        for file in [&db_file, &key_file] {
            if !file.exists() {
                return Err(Error::Missing(file.clone()));
            }
        }
        let old_vault = Vault::from_file(&key_file)?;
        let old = Connection::open_with_flags(&db_file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        old.busy_timeout(Duration::from_secs(5))?;
        let old = Self { db: old, vault: old_vault };
        if old.setting::<String>(KEY_ID)?.is_some_and(|id| id != old.vault.key_id()) {
            return Err(Error::WrongMasterKey);
        }
        // 同一个读事务里读完,旧程序正在写也只会看到一个时刻的数据
        let snapshot = old.db.unchecked_transaction()?;
        let accounts = old.accounts()?;
        let (groups, members) = (old.groups()?, old.group_members()?);
        let proxies = old.proxies()?;
        let mafiles = old.all_mafiles()?;
        let sessions = old.all_sessions()?;
        drop(snapshot);

        self.transaction(|| {
            self.write_accounts(&accounts)?;
            for (position, group) in groups.iter().enumerate() {
                self.insert_group(group, position)?;
            }
            for (key, group_id) in &members {
                self.assign_one(key, group_id)?;
            }
            for (name, mafile) in &mafiles {
                self.put_mafile(name, mafile)?;
            }
            for session in &sessions {
                self.put_session(session)?;
            }
            self.set_proxies(&proxies)
        })?;
        Ok(accounts.len())
    }
}
