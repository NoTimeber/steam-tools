//! 商店里卖的商品:名称、分类、价格。CS2 的名称来自随程序带的表(data/gen-store-items.mjs 生成),
//! 压缩着放,用到时才解开;TF2 只卖曼恩公司补给箱钥匙。

use std::collections::HashMap;
use std::io::Read;

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};

use super::sheet::{self, Entry, Prices};
use crate::gc::Game;

const ITEMS: &[u8] = include_bytes!("../../data/store-items.tsv.gz");
const STICKERS: &[u8] = include_bytes!("../../data/sticker-names.tsv.gz");

pub const TF2_KEY: u32 = 5021;
/// TF2 钥匙在价目表里的名字
const TF2_KEY_ENTRY: &str = "Decoder Ring";
/// 价目表里没有的币种(美元总是没有)用这些
const TF2_KEY_PRICES: [(&str, i64); 37] = [
    ("USD", 249),
    ("GBP", 185),
    ("EUR", 219),
    ("RUB", 19100),
    ("BRL", 1249),
    ("JPY", 38500),
    ("NOK", 2350),
    ("IDR", 4_289_900),
    ("MYR", 975),
    ("PHP", 14800),
    ("SGD", 330),
    ("THB", 8100),
    ("VND", 6_600_000),
    ("KRW", 369_000),
    ("UAH", 10800),
    ("MXN", 4399),
    ("CAD", 339),
    ("AUD", 355),
    ("NZD", 415),
    ("CNY", 1700),
    ("TWD", 7900),
    ("HKD", 1930),
    ("INR", 22700),
    ("AED", 925),
    ("SAR", 935),
    ("ZAR", 4099),
    ("COP", 890_000),
    ("PEN", 840),
    ("CLP", 220_500),
    ("CHF", 190),
    ("CRC", 114_000),
    ("ILS", 745),
    ("KZT", 115_000),
    ("KWD", 75),
    ("PLN", 890),
    ("QAR", 899),
    ("UYU", 9600),
];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub def_index: u32,
    pub name: String,
    pub category: String,
    pub prices: Prices,
}

fn unpack(table: &[u8]) -> String {
    let mut text = String::new();
    // 表是随程序带的,测试里检查过能解开
    let _ = GzDecoder::new(table).read_to_string(&mut text);
    text
}

/// 没查过 GC 时的 TF2 商品。
pub fn tf2_default() -> Vec<Item> {
    vec![tf2_key(Prices::default())]
}

fn tf2_key(live: Prices) -> Item {
    let mut prices = Prices(TF2_KEY_PRICES.iter().map(|(iso, price)| ((*iso).to_owned(), *price)).collect());
    prices.0.extend(live.0);
    Item { def_index: TF2_KEY, name: "Mann Co. Supply Crate Key".into(), category: "钥匙".into(), prices }
}

/// 从 GC 的价目表整理出商品,按显示顺序排好。
pub fn catalog(game: Game, raw_sheet: &[u8]) -> Result<Vec<Item>, String> {
    let entries = sheet::read(raw_sheet)?;
    Ok(match game {
        Game::Cs2 => cs2(entries),
        Game::Tf2 => {
            let is_key = |entry: &Entry| entry.def_index == Some(TF2_KEY) || entry.name == TF2_KEY_ENTRY;
            entries.into_iter().find(is_key).map(|entry| tf2_key(entry.prices)).into_iter().collect()
        }
    })
}

fn cs2(entries: Vec<Entry>) -> Vec<Item> {
    let text = unpack(ITEMS);
    let rows: Vec<Row<'_>> = text.lines().filter_map(Row::parse).collect();
    let mut by_index = HashMap::with_capacity(rows.len());
    let mut by_name = HashMap::with_capacity(rows.len() * 2);
    for (at, row) in rows.iter().enumerate() {
        by_index.insert(row.def_index, at);
        for name in [row.key, row.token].into_iter().filter(|name| !name.is_empty()) {
            by_name.entry(name).or_insert(at);
        }
    }
    let mut items: Vec<(usize, Item)> = Vec::with_capacity(entries.len());
    for Entry { name, def_index, prices } in entries {
        let at = match def_index {
            Some(index) => by_index.get(&index).copied(),
            None => by_name.get(name.trim().to_lowercase().as_str()).copied(),
        };
        let item = match (at, def_index) {
            (Some(at), _) => {
                let row = &rows[at];
                Item { def_index: row.def_index, name: row.name.into(), category: row.category.into(), prices }
            }
            // 比名称表还新的商品:有编号就能买,名称只能用条目名
            (None, Some(def_index)) => Item { def_index, name, category: "其他".into(), prices },
            (None, None) => continue,
        };
        if items.iter().all(|(_, other)| other.def_index != item.def_index) {
            items.push((at.unwrap_or(usize::MAX), item));
        }
    }
    items.sort_by_key(|(at, _)| *at);
    items.into_iter().map(|(_, item)| item).collect()
}

struct Row<'t> {
    def_index: u32,
    key: &'t str,
    token: &'t str,
    name: &'t str,
    category: &'t str,
}

impl<'t> Row<'t> {
    fn parse(line: &'t str) -> Option<Self> {
        let mut cells = line.split('\t');
        let def_index = cells.next()?.parse().ok()?;
        let mut next = || cells.next();
        Some(Self { def_index, key: next()?, token: next()?, name: next()?, category: next()? })
    }
}

/// 这些印花的名称和排序位置;没有的不在里面。
pub fn sticker_names(ids: &[u32]) -> HashMap<u32, (usize, String)> {
    let text = unpack(STICKERS);
    let rows = text.lines().enumerate().filter_map(|(at, line)| {
        let (id, name) = line.split_once('\t')?;
        Some((id.parse().ok()?, (at, name)))
    });
    let mut names: HashMap<u32, (usize, &str)> = rows.collect();
    ids.iter().filter_map(|id| names.remove(id).map(|(at, name)| (*id, (at, name.to_owned())))).collect()
}

#[cfg(test)]
mod tests {
    use super::super::sheet::tests::{CS2, TF2, sample};
    use super::*;

    /// 和网页版的结果逐项一致:编号、名称、分类、顺序、价格。
    #[test]
    fn cs2_catalog_matches_the_web_version() {
        let items = catalog(Game::Cs2, &sample(CS2)).unwrap();
        let expected = include_str!("../../data/test/cs2-catalog.tsv");
        let rows: Vec<String> = items
            .iter()
            .map(|item| {
                let price = |iso| item.prices.get(iso).unwrap_or(0);
                let sum: i64 = item.prices.0.values().sum();
                let Item { def_index, name, category, .. } = item;
                format!("{def_index}\t{name}\t{category}\t{}\t{}\t{sum}", price("USD"), price("CNY"))
            })
            .collect();
        assert_eq!(rows.len(), 250);
        for (row, wanted) in rows.iter().zip(expected.lines()) {
            assert_eq!(row, wanted);
        }
        assert_eq!(rows.len(), expected.lines().count());
    }

    #[test]
    fn tf2_sells_only_keys() {
        let items = catalog(Game::Tf2, &sample(TF2)).unwrap();
        assert_eq!((items.len(), items[0].def_index, items[0].category.as_str()), (1, TF2_KEY, "钥匙"));
        let price = |iso| items[0].prices.get(iso);
        // 价目表里有的用它的,没有的补上
        assert_eq!((price("RUB"), price("PLN"), price("USD")), (Some(21200), Some(950), Some(249)));
        assert_eq!(tf2_default()[0].prices.get("RUB"), Some(19100));
    }

    #[test]
    fn unknown_items_need_a_number() {
        let prices = Prices([("USD".to_owned(), 5)].into());
        let entry = |name: &str, def_index| Entry { name: name.into(), def_index, prices: prices.clone() };
        let items = cs2(vec![entry("全新", Some(999_999)), entry("谁也不认识", None), entry("name TAG", None)]);
        let found: Vec<(u32, &str)> = items.iter().map(|item| (item.def_index, item.name.as_str())).collect();
        assert_eq!(found, [(1200, "名称标签"), (999_999, "全新")]);
    }

    #[test]
    fn stickers_have_names() {
        let names = sticker_names(&[12188, 4_000_000_000]);
        assert_eq!(names.len(), 1);
        assert!(names[&12188].1.contains("MATYS"));
    }
}
