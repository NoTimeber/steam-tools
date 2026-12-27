//! Valve 的 BinaryKV:GC 商店价目表和钱包扣款请求用它。

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("BinaryKV 数据不完整或格式不对")]
pub struct BadKv;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Table(Table),
    Text(String),
    /// 放得下有符号和无符号的 64 位整数
    Int(i128),
    Float(f32),
}

/// 按出现的顺序;键可能重复。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Table(pub Vec<(String, Value)>);

/// 嵌套上限,防止坏数据把栈用完(真实数据只有五六层)
const MAX_DEPTH: usize = 32;

impl Value {
    pub fn table(&self) -> Option<&Table> {
        if let Self::Table(table) = self { Some(table) } else { None }
    }

    fn number(&self) -> Option<i128> {
        match self {
            Self::Int(value) => Some(*value),
            Self::Float(value) => Some(value.round() as i128),
            Self::Text(text) => text.trim().parse().ok(),
            Self::Table(_) => None,
        }
    }

    /// 整数,或写成文字的整数。
    pub fn int(&self) -> Option<i64> {
        self.number()?.try_into().ok()
    }
}

impl Table {
    /// 不分大小写;重复的键以最后一个为准。
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.iter().rfind(|(name, _)| name.eq_ignore_ascii_case(key)).map(|(_, value)| value)
    }

    pub fn table(&self, key: &str) -> Option<&Table> {
        self.get(key)?.table()
    }

    pub fn int(&self, key: &str) -> Option<i64> {
        self.get(key)?.int()
    }

    /// 64 位编号,可能比 i64 能放的还大。
    pub fn id(&self, key: &str) -> Option<u64> {
        self.get(key)?.number()?.try_into().ok()
    }
}

pub fn parse(bytes: &[u8]) -> Result<Table, BadKv> {
    Reader(bytes).table(0)
}

struct Reader<'b>(&'b [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], BadKv> {
        let (head, rest) = self.0.split_first_chunk().ok_or(BadKv)?;
        self.0 = rest;
        Ok(*head)
    }

    fn text(&mut self) -> Result<String, BadKv> {
        let end = self.0.iter().position(|byte| *byte == 0).ok_or(BadKv)?;
        let text = String::from_utf8_lossy(&self.0[..end]).into_owned();
        self.0 = &self.0[end + 1..];
        Ok(text)
    }

    fn table(&mut self, depth: usize) -> Result<Table, BadKv> {
        if depth > MAX_DEPTH {
            return Err(BadKv);
        }
        let mut entries = Vec::new();
        loop {
            let [kind] = self.take()?;
            if kind == 8 || kind == 11 {
                return Ok(Table(entries));
            }
            let mut name = self.text()?;
            if kind == 0 && name.is_empty() && entries.is_empty() {
                // 有的数据在根节点名字前多一个空名字
                name = self.text()?;
            }
            let value = match kind {
                0 => Value::Table(self.table(depth + 1)?),
                1 => Value::Text(self.text()?),
                // 整数、指针、颜色
                2 | 4 | 6 => Value::Int(i32::from_le_bytes(self.take()?).into()),
                3 => Value::Float(f32::from_le_bytes(self.take()?)),
                7 => Value::Int(u64::from_le_bytes(self.take()?).into()),
                10 => Value::Int(i64::from_le_bytes(self.take()?).into()),
                _ => return Err(BadKv),
            };
            entries.push((name, value));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_nested_tables_and_numbers() {
        let mut bytes = b"\0root\0\x01name\0key\0\x02n\0".to_vec();
        bytes.extend((-5_i32).to_le_bytes());
        bytes.extend(b"\x07big\0");
        bytes.extend((1_u64 << 40).to_le_bytes());
        bytes.extend([8, 8]);
        let root = parse(&bytes).unwrap();
        let table = root.table("ROOT").unwrap();
        assert_eq!(table.get("name"), Some(&Value::Text("key".into())));
        assert_eq!((table.int("n"), table.int("big")), (Some(-5), Some(1 << 40)));
        assert_eq!(parse(&bytes[..bytes.len() - 3]), Err(BadKv));
        assert_eq!(parse(&[]), Err(BadKv));
        assert_eq!(parse(&b"\0a\0".repeat(100)), Err(BadKv));
    }
}
