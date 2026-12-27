//! 本地数据:加密库、账号名单、分组、maFile、登录会话、代理配置。
//! 数据库结构和密文格式与 Node 版相同,旧数据可以直接复制过来用。

mod accounts;
mod csv;
mod db;
mod groups;
mod import;
pub mod mafile;
mod profile;
pub mod proxies;
mod schema;
mod sessions;
mod unsure;
mod uu;
mod vault;

use std::path::PathBuf;

pub use accounts::{Account, account_key};
pub use csv::{ExportRow, accounts_to_csv, parse_accounts_csv, text_cell};
pub use db::Store;
pub use groups::Group;
pub use import::{NewAccount, parse_accounts_text};
pub use profile::{ProfileBackup, ProfileLibrary};
pub use sessions::{Session, session_key};
pub use unsure::{Paying, UnsurePayment};
pub use uu::{UuBinding, UuToken};
pub use vault::Vault;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("数据库出错：{0}")]
    Db(#[from] rusqlite::Error),
    #[error("读写文件出错：{0}")]
    Io(#[from] std::io::Error),
    #[error("数据格式不对：{0}")]
    Json(#[from] serde_json::Error),
    #[error("主密钥文件的内容不对，应该是 32 字节的 base64 或 64 位十六进制")]
    BadMasterKey,
    #[error("主密钥和数据库对不上，请换回原来的 master.key")]
    WrongMasterKey,
    #[error("密文校验失败")]
    BadSecret,
    #[error("系统随机数不可用")]
    Random,
    #[error("找不到 {}", .0.display())]
    Missing(PathBuf),
    #[error("{0}")]
    Invalid(String),
}

impl Error {
    pub(crate) fn invalid(text: impl Into<String>) -> Self {
        Self::Invalid(text.into())
    }
}
