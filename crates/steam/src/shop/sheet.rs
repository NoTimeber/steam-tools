//! GC 商店的价目表:解压、解析,取出每个商品在各币种的价格。

use std::collections::BTreeMap;
use std::io::Cursor;

use serde::{Deserialize, Serialize};

use crate::kv::{self, Table};
use crate::lzma;

/// 币种 ISO 代码 → 价格(最小单位)。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Prices(pub BTreeMap<String, i64>);

impl Prices {
    pub fn get(&self, iso: &str) -> Option<i64> {
        self.0.get(iso).copied()
    }

    /// 只收大于 0 的。
    fn add(&mut self, table: Option<&Table>) {
        for (iso, value) in table.into_iter().flat_map(|table| &table.0) {
            if let Some(price) = value.int().filter(|price| *price > 0)
                && !iso.is_empty()
            {
                self.0.insert(iso.trim().to_ascii_uppercase(), price);
            }
        }
    }
}

/// 商店里的一个条目。
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    /// 条目自己带的物品编号;一般没有,要按名字查
    pub def_index: Option<u32>,
    pub prices: Prices,
}

fn unpack(raw: &[u8]) -> Result<Table, String> {
    let bad = |error: kv::BadKv| error.to_string();
    if raw.is_empty() {
        return Err("GC 给的价目表是空的".to_owned());
    }
    if raw[0] == 0 {
        return kv::parse(raw).map_err(bad);
    }
    if lzma::is_valve_lzma(raw) {
        return kv::parse(&lzma::decompress(raw).map_err(|error| error.to_string())?).map_err(bad);
    }
    // 标准的 .lzma
    let mut plain = Vec::new();
    lzma_rs::lzma_decompress(&mut Cursor::new(raw), &mut plain)
        .map_err(|error| format!("价目表解压失败：{error:?}"))?;
    kv::parse(&plain).map_err(bad)
}

/// 所有有价格的条目。
pub fn read(raw: &[u8]) -> Result<Vec<Entry>, String> {
    let root = unpack(raw)?;
    let store = root.table("store").unwrap_or(&root);
    // 价位(美分)→ 各币种价格,TF2 的条目只写价位
    let tiers = store.table("inventoryvalvegcpricesheet");
    let entries = store.table("entries").ok_or("价目表里没有商品")?;
    let entries = entries.0.iter().filter_map(|(name, entry)| {
        let entry = entry.table()?;
        let int = |keys: &[&str]| keys.iter().find_map(|key| entry.int(key).filter(|value| *value > 0));
        let mut prices = Prices::default();
        prices.add(entry.table("prices"));
        if let Some(tier) = int(&["base_price", "price", "regular_price", "current_price"]) {
            prices.add(tiers.and_then(|tiers| tiers.table(&tier.to_string())));
        }
        let def_index = int(&["item_def", "item_def_id", "def_index", "defindex", "item_definition_index"]);
        let def_index = def_index.and_then(|index| u32::try_from(index).ok());
        (!prices.0.is_empty()).then(|| Entry { name: name.clone(), def_index, prices })
    });
    Ok(entries.collect())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Read;

    use super::*;

    pub fn sample(gz: &[u8]) -> Vec<u8> {
        let mut raw = Vec::new();
        flate2::read::GzDecoder::new(gz).read_to_end(&mut raw).unwrap();
        raw
    }

    pub const CS2: &[u8] = include_bytes!("../../data/test/cs2-sheet.bkv.gz");
    pub const TF2: &[u8] = include_bytes!("../../data/test/tf2-sheet.bkv.gz");

    #[test]
    fn compressed_sheets_read_the_same() {
        let raw = sample(CS2);
        let plain = read(&raw).unwrap();
        assert_eq!(plain.len(), 250);

        let mut standard = Vec::new();
        lzma_rs::lzma_compress(&mut Cursor::new(&raw), &mut standard).unwrap();
        assert_eq!(read(&standard).unwrap(), plain);
        // Valve 的头:魔数、解压后大小、压缩后大小、属性
        let mut valve = b"LZMA".to_vec();
        valve.extend((raw.len() as u32).to_le_bytes());
        valve.extend((standard.len() as u32 - 13).to_le_bytes());
        valve.extend(&standard[..5]);
        valve.extend(&standard[13..]);
        assert_eq!(read(&valve).unwrap(), plain);

        assert!(read(&[]).is_err());
        assert!(read(&raw[..raw.len() / 2]).is_err());
        assert!(read(b"\0a\0\x08\x08").is_err());
    }

    #[test]
    fn tiers_give_prices() {
        let entries = read(&sample(TF2)).unwrap();
        let key = entries.iter().find(|entry| entry.name == "Decoder Ring").unwrap();
        assert_eq!(
            (key.prices.get("CNY"), key.prices.get("RUB"), key.prices.get("USD")),
            (Some(1700), Some(21200), None)
        );
    }
}
