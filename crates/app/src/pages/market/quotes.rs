//! 查到的行情和价格走势,求购和出售两边共用。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use steam::market::{Point, Quote};

use crate::core::market::Topic;
use crate::pages::Cx;

/// 参考价多久算可能过时
const STALE: Duration = Duration::from_secs(120);
/// 同一件的走势多久内不重查,这个接口限流很紧
const PRICES_KEPT: Duration = Duration::from_secs(300);
/// 最多留几件
const KEPT: usize = 100;

/// 查过的一样东西;重查失败时旧的还留着。
pub struct Fetched<T> {
    pub value: Option<T>,
    pub at: Option<Instant>,
    pub loading: bool,
    pub error: String,
}

impl<T> Default for Fetched<T> {
    fn default() -> Self {
        Self { value: None, at: None, loading: false, error: String::new() }
    }
}

impl<T> Fetched<T> {
    fn put(&mut self, result: Result<T, String>) {
        self.loading = false;
        match result {
            Ok(value) => {
                (self.value, self.at) = (Some(value), Some(Instant::now()));
                self.error.clear();
            }
            Err(error) => self.error = error,
        }
    }

    /// 从没查过
    fn is_new(&self) -> bool {
        self.value.is_none() && !self.loading && self.error.is_empty()
    }
}

/// 「刚刚」「35 秒前」「3 分钟前」,和是不是可能过时了。
pub fn freshness(age: Duration) -> (String, bool) {
    let text = match age.as_secs() {
        0..10 => "刚刚".to_owned(),
        seconds @ 10..60 => format!("{seconds} 秒前"),
        seconds @ 60..3600 => format!("{} 分钟前", seconds / 60),
        seconds => format!("{} 小时前", seconds / 3600),
    };
    (text, age > STALE)
}

#[derive(Default)]
pub struct Quotes {
    quotes: HashMap<Topic, Fetched<Arc<Quote>>>,
    prices: HashMap<Topic, Fetched<Arc<Vec<Point>>>>,
}

impl Quotes {
    pub fn quote(&self, topic: &Topic) -> Option<&Fetched<Arc<Quote>>> {
        self.quotes.get(topic)
    }

    pub fn prices(&self, topic: &Topic) -> Option<&Fetched<Arc<Vec<Point>>>> {
        self.prices.get(topic)
    }

    /// 没查过的才查。
    pub fn want(&mut self, cx: &mut Cx<'_>, name: &str, topic: &Topic) {
        if self.quotes.get(topic).is_none_or(Fetched::is_new) {
            self.refresh(cx, name, vec![topic.clone()]);
        }
    }

    /// 重新查;正在查的不重复。
    pub fn refresh(&mut self, cx: &mut Cx<'_>, name: &str, mut topics: Vec<Topic>) {
        if self.quotes.len() > KEPT {
            self.quotes.retain(|topic, entry| entry.loading || topics.contains(topic));
        }
        topics.retain(|topic| {
            let entry = self.quotes.entry(topic.clone()).or_default();
            !std::mem::replace(&mut entry.loading, true)
        });
        cx.core.load_quotes(name.to_owned(), topics);
    }

    /// 查走势;5 分钟内查过的只有 `again` 才重查。
    pub fn want_prices(&mut self, cx: &mut Cx<'_>, name: &str, topic: &Topic, again: bool) {
        if self.prices.len() > KEPT {
            self.prices.retain(|known, entry| entry.loading || known == topic);
        }
        let entry = self.prices.entry(topic.clone()).or_default();
        let old = entry.at.is_some_and(|at| at.elapsed() > PRICES_KEPT) && entry.error.is_empty();
        if !entry.loading && (again || old || entry.is_new()) {
            entry.loading = true;
            entry.error.clear();
            cx.core.load_prices(name.to_owned(), topic.clone());
        }
    }

    pub fn put_quote(&mut self, topic: Topic, result: Result<Quote, String>) {
        self.quotes.entry(topic).or_default().put(result.map(Arc::new));
    }

    pub fn put_prices(&mut self, topic: Topic, result: Result<Vec<Point>, String>) {
        self.prices.entry(topic).or_default().put(result.map(Arc::new));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn age_is_spoken() {
        let say = |seconds| freshness(Duration::from_secs(seconds));
        assert_eq!(say(3), ("刚刚".into(), false));
        assert_eq!(say(35), ("35 秒前".into(), false));
        assert_eq!(say(180), ("3 分钟前".into(), true));
        assert_eq!(say(7300), ("2 小时前".into(), true));
    }

    #[test]
    fn a_failed_refresh_keeps_the_old_value() {
        let mut entry = Fetched::default();
        assert!(entry.is_new());
        entry.put(Ok(5));
        entry.put(Err("限流".into()));
        assert_eq!((entry.value, entry.error.as_str()), (Some(5), "限流"));
        assert!(!entry.is_new());
    }
}
