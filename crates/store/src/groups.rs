//! 账户分组。

use std::collections::HashMap;

use rusqlite::params;

use crate::db::now_iso;
use crate::vault::random;
use crate::{Error, Result, Store, account_key};

const NAME_MAX: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub id: String,
    pub name: String,
}

/// 随机 UUID v4。
pub(crate) fn new_id() -> Result<String> {
    let mut bytes: [u8; 16] = random()?;
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]))
}

/// 去掉多余空白并检查长度。
pub(crate) fn clean_name(name: &str) -> Result<String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    match name.chars().count() {
        0 => Err(Error::invalid("请填分组名")),
        count if count > NAME_MAX => Err(Error::invalid(format!("分组名最多 {NAME_MAX} 个字"))),
        _ => Ok(name),
    }
}

impl Store {
    pub fn groups(&self) -> Result<Vec<Group>> {
        let mut statement = self.db.prepare_cached("SELECT id, name FROM account_groups ORDER BY position, name")?;
        let rows = statement.query_map([], |row| Ok(Group { id: row.get(0)?, name: row.get(1)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// 账号键 → 分组 id。
    pub fn group_members(&self) -> Result<HashMap<String, String>> {
        let mut statement = self.db.prepare_cached("SELECT account_key, group_id FROM account_group_members")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn free_name(&self, name: &str, except: &str) -> Result<String> {
        let name = clean_name(name)?;
        let lower = name.to_lowercase();
        if self.groups()?.iter().any(|group| group.id != except && group.name.to_lowercase() == lower) {
            return Err(Error::invalid(format!("已经有叫“{name}”的分组了")));
        }
        Ok(name)
    }

    pub fn create_group(&self, name: &str) -> Result<Group> {
        let group = Group { id: new_id()?, name: self.free_name(name, "")? };
        let position: i64 =
            self.db.query_row("SELECT COALESCE(MAX(position), -1) + 1 FROM account_groups", [], |row| row.get(0))?;
        self.insert_group(&group, position as usize)?;
        Ok(group)
    }

    pub(crate) fn insert_group(&self, group: &Group, position: usize) -> Result<()> {
        self.db.execute(
            "INSERT INTO account_groups (id, name, position, updated_at) VALUES (?, ?, ?, ?)",
            params![group.id, group.name, position as i64, now_iso()],
        )?;
        Ok(())
    }

    pub fn rename_group(&self, id: &str, name: &str) -> Result<()> {
        let name = self.free_name(name, id)?;
        self.db.execute(
            "UPDATE account_groups SET name = ?, updated_at = ? WHERE id = ?",
            params![name, now_iso(), id],
        )?;
        Ok(())
    }

    /// 删分组;里面的账号变成未分组,关联的代理组一起去掉。
    pub fn remove_group(&self, id: &str) -> Result<()> {
        let mut proxies = self.proxies()?;
        self.transaction(|| {
            self.db.execute("DELETE FROM account_groups WHERE id = ?", [id])?;
            if proxies.account_groups.remove(id).is_some() {
                self.set_proxies(&proxies)?;
            }
            Ok(())
        })
    }

    /// 和前一个(`up`)或后一个分组换位置。
    pub fn move_group(&self, id: &str, up: bool) -> Result<()> {
        let mut groups = self.groups()?;
        let Some(from) = groups.iter().position(|group| group.id == id) else { return Ok(()) };
        let to = if up { from.checked_sub(1) } else { Some(from + 1).filter(|to| *to < groups.len()) };
        let Some(to) = to else { return Ok(()) };
        groups.swap(from, to);
        self.transaction(|| {
            for (position, group) in groups.iter().enumerate() {
                self.db.execute(
                    "UPDATE account_groups SET position = ?, updated_at = ? WHERE id = ?",
                    params![position as i64, now_iso(), group.id],
                )?;
            }
            Ok(())
        })
    }

    /// `group_id` 为空时移出分组。
    pub fn assign_group(&self, names: &[String], group_id: &str) -> Result<()> {
        self.transaction(|| {
            for name in names {
                let key = account_key(name);
                if group_id.is_empty() {
                    self.db.execute("DELETE FROM account_group_members WHERE account_key = ?", [key])?;
                } else {
                    self.assign_one(&key, group_id)?;
                }
            }
            Ok(())
        })
    }

    pub(crate) fn assign_one(&self, key: &str, group_id: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO account_group_members (account_key, group_id, updated_at) VALUES (?, ?, ?)
             ON CONFLICT(account_key) DO UPDATE SET group_id = excluded.group_id, updated_at = excluded.updated_at",
            params![key, group_id, now_iso()],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_keep_order_and_release_members() {
        let store = Store::in_memory().unwrap();
        let one = store.create_group("  主力   号 ").unwrap();
        let two = store.create_group("Spare").unwrap();
        assert_eq!(one.name, "主力 号");
        assert!(store.create_group("SPARE").is_err());
        assert!(store.create_group(&"长".repeat(21)).is_err());
        store.rename_group(&two.id, "spare").unwrap();
        store.move_group(&two.id, true).unwrap();
        assert_eq!(store.groups().unwrap()[0].id, two.id);
        store.assign_group(&["Alice".into(), "bob".into()], &one.id).unwrap();
        store.assign_group(&["bob".into()], "").unwrap();
        assert_eq!(store.group_members().unwrap(), HashMap::from([("alice".to_owned(), one.id.clone())]));
        store.remove_group(&one.id).unwrap();
        assert!(store.group_members().unwrap().is_empty());
    }
}
