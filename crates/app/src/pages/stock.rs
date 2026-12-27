//! 库存页里不管画面的部分:交易状态、磨损、筛选、排序、堆叠、统计。

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Datelike, Local};
use steam::inventory::{Category, Item};

use super::natural;

/// 稀有度从低到高:颜色和名字(武器、箱子和印花、探员叫法不同)
const RARITIES: [(u32, &[&str]); 7] = [
    (0xb0c3d9, &["消费级", "普通级"]),
    (0x5e98d9, &["工业级"]),
    (0x4b69ff, &["军规级", "高级"]),
    (0x8847ff, &["受限", "奇异"]),
    (0xd32ce6, &["保密", "卓越"]),
    (0xeb4b4b, &["隐秘", "非凡", "大师"]),
    (0xe4ae39, &["违禁"]),
];

/// 磨损区间的上限、名字、颜色
pub const WEARS: [(f32, &str, u32); 5] = [
    (0.07, "崭新出厂", 0x22c55e),
    (0.15, "略有磨损", 0x84cc16),
    (0.38, "久经沙场", 0xeab308),
    (0.45, "破损不堪", 0xf97316),
    (1.0, "战痕累累", 0xef4444),
];

pub fn wear_name(wear: f32) -> &'static str {
    WEARS.iter().find(|(max, ..)| wear < *max).unwrap_or(&WEARS[4]).1
}

/// 最多 10 位小数,去掉末尾的 0。
pub fn wear_text(wear: f32) -> String {
    let text = format!("{wear:.10}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn tier(rarity: &str) -> usize {
    RARITIES.iter().position(|(_, names)| names.contains(&rarity)).map_or(0, |at| at + 1)
}

/// 稀有度颜色:Steam 给了就用它的,没有按名字补。
pub fn rarity_rgb(item: &Item) -> Option<u32> {
    item.about.rarity_rgb.or_else(|| Some(RARITIES[tier(&item.about.rarity).checked_sub(1)?].0))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Trade {
    Tradable,
    /// 解锁时间(秒)
    Cooling(i64),
    Locked,
}

impl Trade {
    /// 有解锁时间看时间,没有看 Steam 的标记。
    pub fn of(item: &Item, now: i64) -> Self {
        match item.tradable_after {
            Some(at) if at > now => Self::Cooling(at),
            Some(_) => Self::Tradable,
            None if item.about.tradable => Self::Tradable,
            None => Self::Locked,
        }
    }

    pub fn label(self, now: i64) -> String {
        match self {
            Self::Tradable => "可交易".to_owned(),
            Self::Cooling(at) => format!("{} 解锁", short_time(at, now)),
            Self::Locked => "不可交易".to_owned(),
        }
    }

    pub fn detail(self, now: i64) -> String {
        match self {
            Self::Tradable => "可交易".to_owned(),
            Self::Cooling(at) => format!("{} 解锁，还有 {}", full_time(at), wait(at - now)),
            Self::Locked => "Steam 标记为不可交易，没给解锁时间".to_owned(),
        }
    }
}

fn local(at: i64) -> DateTime<Local> {
    DateTime::from_timestamp(at, 0).unwrap_or_default().with_timezone(&Local)
}

fn full_time(at: i64) -> String {
    local(at).format("%Y-%m-%d %H:%M").to_string()
}

/// 今年的不写年份。
pub fn short_time(at: i64, now: i64) -> String {
    let time = local(at);
    let form = if time.year() == local(now).year() { "%m-%d %H:%M" } else { "%Y-%m-%d" };
    time.format(form).to_string()
}

fn wait(seconds: i64) -> String {
    let minutes = (seconds + 59).max(60) / 60;
    match (minutes / 1440, minutes % 1440 / 60, minutes % 60) {
        (0, 0, minutes) => format!("{minutes} 分钟"),
        (0, hours, 0) => format!("{hours} 小时"),
        (0, hours, minutes) => format!("{hours} 小时 {minutes} 分"),
        (days, 0, _) => format!("{days} 天"),
        (days, hours, _) => format!("{days} 天 {hours} 小时"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TradeFilter {
    #[default]
    All,
    Tradable,
    Cooling,
    Locked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Order {
    /// Steam 给的顺序,新得到的在前
    #[default]
    Newest,
    Name,
    Rarity,
    Unlock,
    Wear,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Filters {
    pub search: String,
    pub category: Option<Category>,
    pub trade: TradeFilter,
    /// 空的是全部
    pub rarity: String,
    pub order: Order,
    pub stacked: bool,
}

impl Filters {
    fn accepts(&self, item: &Item, words: &[String], now: i64) -> bool {
        let about = &item.about;
        let trade = match self.trade {
            TradeFilter::All => true,
            TradeFilter::Tradable => Trade::of(item, now) == Trade::Tradable,
            TradeFilter::Cooling => matches!(Trade::of(item, now), Trade::Cooling(_)),
            TradeFilter::Locked => Trade::of(item, now) == Trade::Locked,
        };
        trade
            && self.category.is_none_or(|category| about.category == Some(category))
            && (self.rarity.is_empty() || about.rarity == self.rarity)
            && (words.is_empty() || {
                let text = format!("{} {} {} {}", about.name, about.market_name, about.kind, item.asset_id);
                let text = text.to_lowercase();
                words.iter().all(|word| text.contains(word))
            })
    }

    /// 要显示的每一格:里面是物品在 `items` 里的位置,不堆叠时一格一件。
    pub fn apply(&self, items: &[Item], now: i64) -> Vec<Vec<usize>> {
        let words: Vec<String> = self.search.to_lowercase().split_whitespace().map(str::to_owned).collect();
        let mut picked: Vec<usize> = (0..items.len()).filter(|at| self.accepts(&items[*at], &words, now)).collect();
        let by_name = |a: &Item, b: &Item| natural(&a.about.name, &b.about.name);
        let compare = |a: &Item, b: &Item| match self.order {
            Order::Newest => Ordering::Equal,
            Order::Name => by_name(a, b),
            Order::Rarity => tier(&b.about.rarity).cmp(&tier(&a.about.rarity)).then_with(|| by_name(a, b)),
            Order::Unlock => Trade::of(a, now).cmp(&Trade::of(b, now)).then_with(|| by_name(a, b)),
            // 没有磨损的排最后
            Order::Wear => a.wear.unwrap_or(2.0).total_cmp(&b.wear.unwrap_or(2.0)).then_with(|| by_name(a, b)),
        };
        if self.order != Order::Newest {
            picked.sort_by(|a, b| compare(&items[*a], &items[*b]));
        }
        if !self.stacked {
            return picked.into_iter().map(|at| vec![at]).collect();
        }
        let mut stacks: Vec<Vec<usize>> = Vec::new();
        let mut places: HashMap<&str, usize> = HashMap::new();
        for at in picked {
            let place = *places.entry(items[at].stack_key()).or_insert_with(|| {
                stacks.push(Vec::new());
                stacks.len() - 1
            });
            stacks[place].push(at);
        }
        stacks
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    pub total: usize,
    pub kinds: usize,
    pub tradable: usize,
    pub cooling: usize,
    pub locked: usize,
    /// 最早解锁的时间
    pub next_unlock: Option<i64>,
    pub categories: BTreeMap<Category, usize>,
    /// 稀有度从高到低,和件数
    pub rarities: Vec<(String, usize)>,
}

impl Stats {
    pub fn of(items: &[Item], now: i64) -> Self {
        let mut stats = Self { total: items.len(), ..Self::default() };
        let mut rarities: HashMap<&str, usize> = HashMap::new();
        for item in items {
            match Trade::of(item, now) {
                Trade::Tradable => stats.tradable += 1,
                Trade::Locked => stats.locked += 1,
                Trade::Cooling(at) => {
                    stats.cooling += 1;
                    stats.next_unlock = Some(stats.next_unlock.map_or(at, |next| next.min(at)));
                }
            }
            if let Some(category) = item.about.category {
                *stats.categories.entry(category).or_default() += 1;
            }
            if !item.about.rarity.is_empty() {
                *rarities.entry(&item.about.rarity).or_default() += 1;
            }
        }
        stats.kinds = items.iter().map(Item::stack_key).collect::<HashSet<_>>().len();
        stats.rarities = rarities.into_iter().map(|(name, count)| (name.to_owned(), count)).collect();
        stats.rarities.sort_by(|(a, _), (b, _)| tier(b).cmp(&tier(a)).then_with(|| a.cmp(b)));
        stats
    }
}

#[cfg(test)]
pub mod tests {
    use std::sync::Arc;

    use steam::inventory::About;

    use super::*;

    pub const NOW: i64 = 1_790_000_000;

    pub fn item(asset_id: u64, name: &str, rarity: &str, tradable_after: Option<i64>, wear: Option<f32>) -> Item {
        let about = About {
            name: name.to_owned(),
            market_name: format!("en {name}"),
            rarity: rarity.to_owned(),
            category: name.contains('|').then_some(Category::Skin),
            kind: "步枪".to_owned(),
            tradable: true,
            marketable: true,
            ..About::default()
        };
        Item { app: 730, asset_id, about: Arc::new(about), amount: 1, tradable_after, wear, seed: wear.map(|_| 7) }
    }

    fn sample() -> Vec<Item> {
        vec![
            item(1, "箱子 10", "普通级", None, None),
            item(2, "AK | 红线", "保密", Some(NOW + 3600), Some(0.2)),
            item(3, "箱子 9", "普通级", Some(NOW - 1), None),
            item(4, "AK | 红线", "保密", Some(NOW + 60), Some(0.1)),
        ]
    }

    #[test]
    fn filters_and_orders() {
        let items = sample();
        let apply = |filters: Filters| filters.apply(&items, NOW).concat();
        assert_eq!(apply(Filters::default()), [0, 1, 2, 3]);
        assert_eq!(apply(Filters { order: Order::Name, ..Filters::default() }), [1, 3, 2, 0]);
        assert_eq!(apply(Filters { order: Order::Wear, ..Filters::default() }), [3, 1, 2, 0]);
        assert_eq!(apply(Filters { order: Order::Unlock, ..Filters::default() }), [2, 0, 3, 1]);
        assert_eq!(apply(Filters { trade: TradeFilter::Cooling, ..Filters::default() }), [1, 3]);
        assert_eq!(apply(Filters { search: "ak 红".into(), ..Filters::default() }), [1, 3]);
        assert_eq!(apply(Filters { category: Some(Category::Skin), ..Filters::default() }), [1, 3]);
        let stacked = Filters { stacked: true, order: Order::Wear, ..Filters::default() };
        assert_eq!(stacked.apply(&items, NOW), [vec![3, 1], vec![2], vec![0]]);
    }

    #[test]
    fn counts() {
        let stats = Stats::of(&sample(), NOW);
        assert_eq!((stats.total, stats.kinds, stats.tradable, stats.cooling, stats.locked), (4, 3, 2, 2, 0));
        assert_eq!(stats.next_unlock, Some(NOW + 60));
        assert_eq!(stats.rarities, [("保密".to_owned(), 2), ("普通级".to_owned(), 2)]);
    }

    #[test]
    fn words_for_wear_and_waiting() {
        assert_eq!((wear_name(0.0699), wear_name(0.07), wear_name(1.0)), ("崭新出厂", "略有磨损", "战痕累累"));
        assert_eq!((wear_text(0.25), wear_text(0.0)), ("0.25".to_owned(), "0".to_owned()));
        assert_eq!(wait(10), "1 分钟");
        assert_eq!(wait(5 * 3600 + 20 * 60), "5 小时 20 分");
        assert_eq!(wait(3 * 86400 + 5 * 3600), "3 天 5 小时");
    }
}
