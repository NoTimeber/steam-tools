//! CS2 上架定价:对标市场上磨损相近的在售价。规则照网页版(来自 Steamauto)。价格都是分。

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// 磨损分段的边界,相邻两个是一段(前闭后开)
const EDGES: [f64; 26] = [
    0.001, 0.01, 0.02, 0.03, 0.04, 0.07, 0.08, 0.09, 0.10, 0.11, 0.15, 0.18, 0.21, 0.24, 0.27, 0.38, 0.39, 0.40, 0.41,
    0.42, 0.45, 0.50, 0.63, 0.76, 0.9, 1.0,
];
/// 高过这个价的看最低两个,不高过的取第三低(避开乱标的超低价)
const HIGH: i64 = 1000;
const THIRD: usize = 2;
const KEPT: Duration = Duration::from_secs(300);

/// 市场在售价 → 该挂多少;没有在售是 `None`。
pub fn price_of(prices: &[i64]) -> Option<i64> {
    let mut prices: Vec<i64> = prices.iter().copied().filter(|price| *price > 0).collect();
    prices.sort_unstable();
    let (lowest, last) = (*prices.first()?, *prices.last()?);
    let Some(second) = prices.get(1) else { return Some(lowest) };
    if lowest > HIGH {
        // 最低的比第二低便宜 5% 以上就当它是乱标的
        return Some(if second * 100 < lowest * 105 { lowest } else { *second });
    }
    Some(prices.get(THIRD).copied().unwrap_or(last))
}

/// 要依次查哪些磨损区间:先查所在那段,没货就放宽上限,最后放到 1。不在任何一段里是空的。
pub fn ranges(wear: f64) -> Vec<(f64, f64)> {
    let Some(at) = EDGES.windows(2).position(|edge| edge[0] <= wear && wear < edge[1]) else { return Vec::new() };
    let from = EDGES[at];
    let mut ranges: Vec<_> = EDGES[at + 1..].iter().map(|to| (from, *to)).collect();
    ranges.dedup();
    ranges
}

/// 查过的价留一会。
#[derive(Default)]
pub struct Known(HashMap<(String, u64, u64), (i64, Instant)>);

impl Known {
    fn key(template: &str, range: (f64, f64)) -> (String, u64, u64) {
        (template.to_owned(), range.0.to_bits(), range.1.to_bits())
    }

    pub fn get(&self, template: &str, range: (f64, f64)) -> Option<i64> {
        self.0.get(&Self::key(template, range)).filter(|(_, at)| at.elapsed() < KEPT).map(|(price, _)| *price)
    }

    pub fn put(&mut self, template: &str, range: (f64, f64), price: i64) {
        self.0.insert(Self::key(template, range), (price, Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_follow_the_market() {
        for (prices, expected) in [
            (vec![10000, 10490, 20000], Some(10000)),
            (vec![10000, 10500, 20000], Some(10500)),
            (vec![12046, 5010, 5100], Some(5010)),
            (vec![50, 900, 950, 980], Some(950)),
            (vec![50, 900], Some(900)),
            (vec![333], Some(333)),
            (vec![0, -1], None),
            (vec![], None),
        ] {
            assert_eq!(price_of(&prices), expected, "{prices:?}");
        }
    }

    #[test]
    fn ranges_widen_to_the_end() {
        assert_eq!(ranges(0.16)[..3], [(0.15, 0.18), (0.15, 0.21), (0.15, 0.24)]);
        assert_eq!(ranges(0.95), [(0.9, 1.0)]);
        let all = ranges(0.0015);
        assert_eq!((all.len(), all[24]), (25, (0.001, 1.0)));
        for wear in [0.0001, 1.0, f64::NAN] {
            assert!(ranges(wear).is_empty(), "{wear}");
        }
    }

    #[test]
    fn found_prices_are_kept() {
        let mut known = Known::default();
        known.put("7", (0.15, 0.18), 3100);
        assert_eq!(known.get("7", (0.15, 0.18)), Some(3100));
        assert_eq!((known.get("7", (0.15, 0.21)), known.get("8", (0.15, 0.18))), (None, None));
    }
}
