//! 账号名单的 CSV 导入和导出,规则和网页版相同。

use std::collections::HashMap;

use crate::{Error, NewAccount, Result, account_key};

struct Row {
    line: usize,
    cells: Vec<String>,
}

/// 认 BOM、CRLF / LF / CR 换行和双引号;空行跳过,单元格不去空格。
fn parse_rows(content: &str) -> Result<Vec<Row>> {
    let text = content.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n");
    let mut rows = Vec::new();
    let mut line = 1;
    let mut row = Row { line, cells: Vec::new() };
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    loop {
        let next = chars.next();
        if next == Some('\n') {
            line += 1;
        }
        match next {
            None if quoted => return Err(Error::invalid(format!("第 {} 行的双引号没有配对", row.line))),
            Some('"') if quoted => {
                if chars.next_if_eq(&'"').is_some() {
                    cell.push('"');
                } else {
                    quoted = false;
                }
            }
            Some(ch) if quoted => cell.push(ch),
            Some('"') if cell.is_empty() => quoted = true,
            Some(',') => row.cells.push(std::mem::take(&mut cell)),
            None | Some('\n') => {
                row.cells.push(std::mem::take(&mut cell));
                let done = std::mem::replace(&mut row, Row { line, cells: Vec::new() });
                if done.cells.iter().any(|value| !value.trim().is_empty()) {
                    rows.push(done);
                }
                if next.is_none() {
                    return Ok(rows);
                }
            }
            Some(ch) => cell.push(ch),
        }
    }
}

/// 20 字节的 base64:27 个字符加一个 `=`。
fn is_shared_secret(text: &str) -> bool {
    text.len() == 28
        && text.ends_with('=')
        && text.bytes().take(27).all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/'))
}

/// 表头是 username,password,sharedSecret(顺序、大小写随意,sharedSecret 可以没有)。报错只写行号。
pub fn parse_accounts_csv(content: &str) -> Result<Vec<NewAccount>> {
    let mut rows = parse_rows(content)?.into_iter();
    let header: Vec<String> = rows
        .next()
        .map(|row| row.cells.iter().map(|cell| cell.trim().to_lowercase().replace('_', "")).collect())
        .unwrap_or_default();
    let column = |name: &str| header.iter().position(|cell| cell == name);
    let (Some(name_at), Some(password_at)) = (column("username"), column("password")) else {
        return Err(Error::invalid("第一行要是表头 username,password,sharedSecret"));
    };
    let secret_at = column("sharedsecret");

    let mut accounts = Vec::new();
    let mut errors = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for row in rows {
        let cell = |at: usize| row.cells.get(at).map_or("", String::as_str);
        let (name, password) = (cell(name_at).trim(), cell(password_at));
        let secret = secret_at.map_or("", cell).trim();
        let line = row.line;
        if name.is_empty() {
            errors.push(format!("第 {line} 行缺少账号"));
        } else if password.trim().is_empty() {
            errors.push(format!("第 {line} 行缺少密码"));
        } else if let Some(first) = seen.get(&account_key(name)) {
            errors.push(format!("第 {line} 行和第 {first} 行的账号重复"));
        } else if !secret.is_empty() && !is_shared_secret(secret) {
            errors.push(format!("第 {line} 行的 sharedSecret 格式不对"));
        } else {
            seen.insert(account_key(name), line);
            accounts.push(NewAccount {
                name: name.to_owned(),
                password: password.to_owned(),
                shared_secret: secret.to_owned(),
            });
        }
    }
    if !errors.is_empty() {
        let more = if errors.len() > 10 { format!("，共 {} 处", errors.len()) } else { String::new() };
        errors.truncate(10);
        return Err(Error::invalid(format!("{}{more}", errors.join("；"))));
    }
    if accounts.is_empty() {
        return Err(Error::invalid("文件里没有账号"));
    }
    Ok(accounts)
}

/// 导出的一行。没有密码和密钥。
pub struct ExportRow {
    pub name: String,
    pub group: String,
    pub status: String,
    pub steam_id: String,
    pub country: String,
    pub balance: Option<f64>,
    pub currency: String,
}

/// `= + - @` 开头的前面加 `'`,免得 Excel 当公式执行。
pub fn text_cell(text: &str) -> String {
    let text = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{text}") } else { text.to_owned() };
    if text.contains(['"', ',', '\r', '\n']) { format!("\"{}\"", text.replace('"', "\"\"")) } else { text }
}

/// 带 BOM、CRLF,Excel 能直接打开。
pub fn accounts_to_csv(rows: &[ExportRow]) -> String {
    let mut out = String::from("\u{feff}序号,账号,分组,会话,SteamID,国家,余额,币种\r\n");
    for (index, row) in rows.iter().enumerate() {
        let balance = row.balance.map(|value| format!("{value:.2}")).unwrap_or_default();
        let cells = [
            (index + 1).to_string(),
            text_cell(&row.name),
            text_cell(&row.group),
            text_cell(&row.status),
            text_cell(&row.steam_id),
            text_cell(&row.country),
            balance,
            text_cell(&row.currency),
        ];
        out.push_str(&cells.join(","));
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAA=";

    #[test]
    fn reads_reordered_quoted_columns() {
        let text = format!(
            "\u{feff}Password,note,Shared_Secret,USERNAME\r\n\"a,\"\"b \",x,{SECRET},alice\r\n\r\npw,,,bob\r\n"
        );
        let list = parse_accounts_csv(&text).unwrap();
        assert_eq!((list[0].name.as_str(), list[0].password.as_str()), ("alice", "a,\"b "));
        assert_eq!(list[0].shared_secret, SECRET);
        assert_eq!((list[1].name.as_str(), list[1].shared_secret.as_str()), ("bob", ""));
    }

    #[test]
    fn errors_name_lines_not_contents() {
        let error = |text: &str| parse_accounts_csv(text).err().unwrap().to_string();
        assert_eq!(
            error("username,password,sharedSecret\nalice,a,\n,b,\nbob,,\nALICE,x,\ncarol,c,bad\n"),
            "第 3 行缺少账号；第 4 行缺少密码；第 5 行和第 2 行的账号重复；第 6 行的 sharedSecret 格式不对"
        );
        assert_eq!(error("alice,a"), "第一行要是表头 username,password,sharedSecret");
        assert_eq!(error("username,password\n"), "文件里没有账号");
        assert_eq!(error("username,password\na,\"b\nc"), "第 2 行的双引号没有配对");
    }

    #[test]
    fn export_defuses_formulas() {
        let row = ExportRow {
            name: "=cmd".into(),
            group: "a,b".into(),
            status: "在线".into(),
            steam_id: String::new(),
            country: "CN".into(),
            balance: Some(1.5),
            currency: "CNY".into(),
        };
        let text = accounts_to_csv(&[row]);
        assert!(text.ends_with("\r\n1,'=cmd,\"a,b\",在线,,CN,1.50,CNY\r\n"));
    }
}
