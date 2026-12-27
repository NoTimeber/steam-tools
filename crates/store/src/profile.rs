//! 改 Steam 个人资料前存下的原样,和批量填写用的资料库。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{Result, Store, account_key};

const LIBRARY: &str = "desktop.profile.library";
/// 每个账号最多留几次;最早那次总是留着
const KEPT: usize = 5;

pub(crate) fn backup_key(key: &str) -> String {
    format!("desktop.profile.backup.{key}")
}

/// 一次修改前的样子,只有那次要改的几项。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileBackup {
    /// 是哪一次修改:那次开始的时间,毫秒
    pub run: i64,
    pub name: Option<String>,
    pub summary: Option<String>,
    /// 国家、州省、城市的代码
    pub place: Option<[String; 3]>,
    /// 头像图片,base64
    pub avatar: Option<String>,
}

/// 批量改资料时从里面挑的内容。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileLibrary {
    pub names: Vec<String>,
    pub summaries: Vec<String>,
    /// 国家代码
    pub countries: Vec<String>,
    /// 头像图片的位置
    pub avatars: Vec<PathBuf>,
    /// 按顺序分配时下次从第几个开始(从 0 数):名称、头像、简介、国家
    pub next: [usize; 4],
}

impl Store {
    pub fn profile_library(&self) -> Result<ProfileLibrary> {
        Ok(self.setting(LIBRARY)?.unwrap_or_default())
    }

    pub fn set_profile_library(&self, library: &ProfileLibrary) -> Result<()> {
        self.set_setting(LIBRARY, library)
    }

    fn profile_backups(&self, name: &str) -> Result<Vec<ProfileBackup>> {
        Ok(self.setting(&backup_key(&account_key(name)))?.unwrap_or_default())
    }

    /// 最近一次修改前的样子。
    pub fn profile_backup(&self, name: &str) -> Result<Option<ProfileBackup>> {
        Ok(self.profile_backups(name)?.pop())
    }

    /// 改之前存下。同一次修改里重试时,先存的才是原样,只补上没有的项。
    pub fn save_profile_backup(&self, name: &str, backup: ProfileBackup) -> Result<()> {
        let mut backups = self.profile_backups(name)?;
        match backups.last_mut().filter(|last| last.run == backup.run) {
            Some(last) => {
                last.name = last.name.take().or(backup.name);
                last.summary = last.summary.take().or(backup.summary);
                last.place = last.place.take().or(backup.place);
                last.avatar = last.avatar.take().or(backup.avatar);
            }
            None => backups.push(backup),
        }
        while backups.len() > KEPT {
            backups.remove(1);
        }
        self.set_setting(&backup_key(&account_key(name)), &backups)
    }

    /// 还原好了,划掉这一次。
    pub fn remove_profile_backup(&self, name: &str, run: i64) -> Result<()> {
        let mut backups = self.profile_backups(name)?;
        backups.retain(|backup| backup.run != run);
        self.set_setting(&backup_key(&account_key(name)), &backups)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewAccount;

    fn named(run: i64, name: &str) -> ProfileBackup {
        ProfileBackup { run, name: Some(name.into()), ..ProfileBackup::default() }
    }

    #[test]
    fn the_first_look_is_kept() {
        let store = Store::in_memory().unwrap();
        assert_eq!(store.profile_backup("Fake").unwrap(), None);
        store.save_profile_backup("Fake", named(1, "原名")).unwrap();
        // 同一次里重试:名称已经改过了,不能盖掉原名
        let again = ProfileBackup { summary: Some("简介".into()), ..named(1, "改到一半") };
        store.save_profile_backup("fake", again).unwrap();
        let backup = store.profile_backup("FAKE").unwrap().unwrap();
        assert_eq!((backup.name.as_deref(), backup.summary.as_deref()), (Some("原名"), Some("简介")));
        for run in 2..=9 {
            store.save_profile_backup("Fake", named(run, "后来")).unwrap();
        }
        for run in [9, 8, 7, 6, 1] {
            assert_eq!(store.profile_backup("Fake").unwrap().unwrap().run, run);
            store.remove_profile_backup("Fake", run).unwrap();
        }
        assert_eq!(store.profile_backup("Fake").unwrap(), None);
    }

    #[test]
    fn removed_accounts_leave_no_backup() {
        let store = Store::in_memory().unwrap();
        let account = NewAccount { name: "Fake".into(), password: "x".into(), shared_secret: String::new() };
        store.import_accounts(&[account], "test").unwrap();
        store.save_profile_backup("Fake", named(1, "原名")).unwrap();
        store.remove_accounts(&["Fake".into()]).unwrap();
        assert_eq!(store.profile_backup("Fake").unwrap(), None);
    }

    #[test]
    fn library_round_trips() {
        let store = Store::in_memory().unwrap();
        assert_eq!(store.profile_library().unwrap(), ProfileLibrary::default());
        let library = ProfileLibrary { names: vec!["甲".into()], next: [1, 0, 0, 0], ..ProfileLibrary::default() };
        store.set_profile_library(&library).unwrap();
        assert_eq!(store.profile_library().unwrap(), library);
    }
}
