//! 粘贴的「账号----密码」名单。

use crate::{Error, Result};

/// 要导入的一个账号;空的密码 / 密钥表示没填。
#[derive(Clone, PartialEq, Eq)]
pub struct NewAccount {
    pub name: String,
    pub password: String,
    pub shared_secret: String,
}

/// 每行一个「账号----密码」,空行和 `#` 开头的行跳过。报错只写行号,不带内容。
pub fn parse_accounts_text(text: &str) -> Result<Vec<NewAccount>> {
    let mut accounts = Vec::new();
    let mut bad = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line.split_once("----") {
            Some((name, password)) if !name.trim().is_empty() && !password.trim().is_empty() => {
                accounts.push(NewAccount {
                    name: name.trim().to_owned(),
                    password: password.trim().to_owned(),
                    shared_secret: String::new(),
                });
            }
            _ => bad.push((index + 1).to_string()),
        }
    }
    if !bad.is_empty() {
        return Err(Error::invalid(format!("第 {} 行格式错误，请使用 账号----密码", bad.join(", "))));
    }
    if accounts.is_empty() {
        return Err(Error::invalid("没有可导入的账号"));
    }
    Ok(accounts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_reports_line_numbers_only() {
        let list = parse_accounts_text("# 注释\r\nalice----p----w\r\n\r\n bob ---- x ").unwrap();
        assert_eq!((list[0].name.as_str(), list[0].password.as_str()), ("alice", "p----w"));
        assert_eq!((list[1].name.as_str(), list[1].password.as_str()), ("bob", "x"));
        let error = parse_accounts_text("alice----a\nsecret\nx----").err().unwrap().to_string();
        assert_eq!(error, "第 2, 3 行格式错误，请使用 账号----密码");
    }
}
