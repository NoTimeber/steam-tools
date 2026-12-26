//! 建表语句,和 Node 版的 src/store/schema.ts 一致(同一个数据库文件两边都能打开)。

pub struct Migration {
    pub version: i64,
    pub name: &'static str,
    pub sql: &'static str,
}

pub const MIGRATIONS: &[Migration] = &[
    Migration { version: 1, name: "credential-store", sql: include_str!("../sql/001-credential-store.sql") },
    Migration { version: 2, name: "steam-login-intents", sql: include_str!("../sql/002-steam-login-intents.sql") },
    Migration { version: 3, name: "c5-sweeper", sql: include_str!("../sql/003-c5-sweeper.sql") },
    Migration { version: 4, name: "account-groups", sql: include_str!("../sql/004-account-groups.sql") },
    Migration { version: 5, name: "proxy-usage", sql: include_str!("../sql/005-proxy-usage.sql") },
    Migration { version: 6, name: "eco-sweeper", sql: include_str!("../sql/006-eco-sweeper.sql") },
];
