//! 一轮 CS2 上架:库存里能卖的按磨损定价挂上去,再把在售的跟着市场改价。不用 Steam 在线。

use ::uu::pricing::{Known, price_of, ranges};
use ::uu::{OnSale, Stock, Tally, UuError};
use serde_json::Value;

use super::ListCounts;
use crate::log::Level;
use crate::money;

const CNY: Option<i64> = Some(23);

/// 上架要用到的悠悠接口,测试时换成假的。
pub trait Shop {
    async fn stock(&self) -> Result<Vec<Stock>, UuError>;
    /// 自己控制查得多快
    async fn market_prices(&self, template: &str, range: (f64, f64)) -> Result<Vec<i64>, UuError>;
    async fn sell(&self, items: &[(String, i64)]) -> Result<Tally, UuError>;
    async fn on_sale(&self) -> Result<Vec<OnSale>, UuError>;
    async fn reprice(&self, items: &[(String, i64)]) -> Result<Tally, UuError>;
    fn stopped(&self) -> bool;
    fn note(&self, level: Level, text: String);
    fn count(&self, counts: ListCounts);
}

/// 网页版存的上架设置;页面上没有入口,没存过就是默认。
#[derive(Debug, Default, PartialEq)]
pub struct Rules {
    white: Vec<String>,
    black: Vec<String>,
    /// 分,0 是不限
    max: i64,
    /// 只算价,不上架不改价
    dry_run: bool,
    keep_price: bool,
}

impl Rules {
    pub fn of(config: &Value) -> Self {
        let words = |field: &str| {
            let words = config[field].as_array().into_iter().flatten().filter_map(Value::as_str);
            words.filter(|word| !word.is_empty()).map(str::to_owned).collect()
        };
        let max = &config["maxPrice"];
        let max = max.as_f64().or_else(|| max.as_str()?.trim().parse().ok()).unwrap_or(0.0);
        Self {
            white: words("whitelist"),
            black: words("blacklist"),
            max: (max * 100.0).round().max(0.0) as i64,
            dry_run: config["dryRun"] == true,
            keep_price: config["reprice"] == false,
        }
    }

    fn allows(&self, name: &str) -> bool {
        (self.white.is_empty() || self.white.iter().any(|word| name.contains(word)))
            && !self.black.iter().any(|word| name.contains(word))
    }

    fn too_high(&self, price: i64) -> bool {
        self.max > 0 && price > self.max
    }
}

fn yuan(price: i64) -> String {
    money::format(price as f64 / 100.0, CNY)
}

pub async fn pass(shop: &impl Shop, rules: &Rules) -> Result<(), UuError> {
    let mut known = Known::default();
    let stock = shop.stock().await?;
    let mut selling = Vec::new();
    for item in stock.iter().filter(|item| rules.allows(&item.name)) {
        if shop.stopped() {
            return Ok(());
        }
        let name = &item.name;
        let skip = |text: String| {
            shop.note(Level::Info, format!("跳过 {name}：{text}"));
            shop.count(ListCounts { skipped: 1, ..ListCounts::default() });
        };
        let Some(wear) = item.wear else {
            shop.note(Level::Info, format!("跳过 {name}：悠悠没给磨损"));
            shop.count(ListCounts { no_wear: 1, ..ListCounts::default() });
            continue;
        };
        match price(shop, &mut known, &item.template, wear).await? {
            Err(error) => skip(format!("没查到价（{error}）")),
            Ok(None) => skip("市场上没有参考价".to_owned()),
            Ok(Some(price)) if rules.too_high(price) => skip(format!("{} 超过最高价", yuan(price))),
            Ok(Some(price)) => {
                shop.note(Level::Info, format!("要上架 {name}（磨损 {wear:.4}）{}", yuan(price)));
                selling.push((item.asset_id.clone(), price));
            }
        }
    }
    if selling.is_empty() {
        shop.note(Level::Info, "没有新的可上架物品".to_owned());
    } else if rules.dry_run {
        shop.note(Level::Warn, format!("只试算，没有真的上架 {} 件", selling.len()));
    } else {
        if shop.stopped() {
            return Ok(());
        }
        let tally = shop.sell(&selling).await?;
        shop.count(ListCounts { listed: tally.done, failed: tally.failed, ..ListCounts::default() });
        shop.note(level(tally), format!("上架成功 {} 件，失败 {} 件", tally.done, tally.failed));
    }
    if rules.keep_price {
        return Ok(());
    }
    let mut changes = Vec::new();
    // 名字里没有竖线的不是皮肤(存储组件之类)
    for item in shop.on_sale().await?.iter().filter(|item| item.name.contains('|') && rules.allows(&item.name)) {
        if shop.stopped() {
            return Ok(());
        }
        let Some(wear) = item.wear.filter(|_| !item.id.is_empty()) else { continue };
        match price(shop, &mut known, &item.template, wear).await? {
            Err(error) => shop.note(Level::Warn, format!("{} 没查到价：{error}", item.name)),
            Ok(Some(price)) if !rules.too_high(price) && item.price != Some(price) => {
                let now = item.price.map_or("未知".to_owned(), yuan);
                shop.note(Level::Info, format!("要改价 {}：{now} 改成 {}", item.name, yuan(price)));
                changes.push((item.id.clone(), price));
            }
            Ok(_) => {}
        }
    }
    if changes.is_empty() {
        shop.note(Level::Info, "在售的不用改价".to_owned());
    } else if rules.dry_run {
        shop.note(Level::Warn, format!("只试算，没有真的改价 {} 件", changes.len()));
    } else if !shop.stopped() {
        let tally = shop.reprice(&changes).await?;
        shop.count(ListCounts { repriced: tally.done, ..ListCounts::default() });
        shop.note(level(tally), format!("改价成功 {} 件，失败 {} 件", tally.done, tally.failed));
    }
    Ok(())
}

fn level(tally: Tally) -> Level {
    if tally.done > 0 { Level::Success } else { Level::Warn }
}

/// 外层的错误是登录失效,这一轮到此为止;里层的只影响这一件。
async fn price(
    shop: &impl Shop,
    known: &mut Known,
    template: &str,
    wear: f64,
) -> Result<Result<Option<i64>, UuError>, UuError> {
    for range in ranges(wear) {
        if let Some(price) = known.get(template, range) {
            return Ok(Ok(Some(price)));
        }
        let prices = match shop.market_prices(template, range).await {
            Ok(prices) => prices,
            Err(UuError::LoginExpired) => return Err(UuError::LoginExpired),
            Err(error) => return Ok(Err(error)),
        };
        if let Some(price) = price_of(&prices) {
            known.put(template, range, price);
            return Ok(Ok(Some(price)));
        }
    }
    Ok(Ok(None))
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use serde_json::json;

    use super::*;

    #[derive(Default)]
    struct Fake {
        stock: Vec<Stock>,
        on_sale: Vec<OnSale>,
        sold: RefCell<Vec<(String, i64)>>,
        changed: RefCell<Vec<(String, i64)>>,
        counts: RefCell<ListCounts>,
        /// 查几次价之后关掉开关
        stop_after: Option<u32>,
        asked: Cell<u32>,
    }

    impl Shop for Fake {
        async fn stock(&self) -> Result<Vec<Stock>, UuError> {
            Ok(self.stock.clone())
        }
        async fn market_prices(&self, template: &str, _: (f64, f64)) -> Result<Vec<i64>, UuError> {
            self.asked.set(self.asked.get() + 1);
            match template {
                "none" => Ok(vec![]),
                "limited" => Err(UuError::Failed("限流".into())),
                "expired" => Err(UuError::LoginExpired),
                price => Ok(vec![price.parse().unwrap()]),
            }
        }
        async fn sell(&self, items: &[(String, i64)]) -> Result<Tally, UuError> {
            self.sold.borrow_mut().extend_from_slice(items);
            Ok(Tally { done: items.len() as u32, failed: 0 })
        }
        async fn on_sale(&self) -> Result<Vec<OnSale>, UuError> {
            Ok(self.on_sale.clone())
        }
        async fn reprice(&self, items: &[(String, i64)]) -> Result<Tally, UuError> {
            self.changed.borrow_mut().extend_from_slice(items);
            Ok(Tally { done: 1, failed: 1 })
        }
        fn stopped(&self) -> bool {
            self.stop_after.is_some_and(|count| self.asked.get() >= count)
        }
        fn note(&self, _: Level, _: String) {}
        fn count(&self, counts: ListCounts) {
            *self.counts.borrow_mut() += counts;
        }
    }

    fn shop() -> Fake {
        let stock = |id: &str, template: &str, name: &str, wear| Stock {
            asset_id: id.into(),
            template: template.into(),
            name: name.into(),
            wear,
        };
        let sale = |id: &str, template: &str, name: &str, price| OnSale {
            id: id.into(),
            template: template.into(),
            name: name.into(),
            wear: Some(0.2),
            price: Some(price),
        };
        Fake {
            stock: vec![
                stock("1", "1500", "AK-47 | 红线", Some(0.2)),
                stock("2", "none", "AK-47 | 冷门", Some(0.95)),
                stock("3", "limited", "AWP | 限流", Some(0.2)),
                stock("4", "1500", "AWP | 没磨损", None),
                stock("5", "90000", "AWP | 龙狙", Some(0.2)),
            ],
            on_sale: vec![
                sale("a", "1500", "AK-47 | 红线", 1600),
                sale("b", "1500", "AK-47 | 红线", 1500),
                sale("c", "7", "存储组件", 1),
            ],
            ..Fake::default()
        }
    }

    #[tokio::test]
    async fn sells_and_follows_the_market() {
        let shop = shop();
        pass(&shop, &Rules::of(&json!({"maxPrice": 800, "whitelist": [], "blacklist": null}))).await.unwrap();
        assert_eq!(*shop.sold.borrow(), [("1".to_owned(), 1500)]);
        assert_eq!(*shop.changed.borrow(), [("a".to_owned(), 1500)]);
        let counts = ListCounts { listed: 1, repriced: 1, skipped: 3, no_wear: 1, failed: 0 };
        assert_eq!(*shop.counts.borrow(), counts);
    }

    #[tokio::test]
    async fn rules_are_followed() {
        for config in [json!({"dryRun": true}), json!({"whitelist": ["M4"]}), json!({"blacklist": ["|"]})] {
            let shop = shop();
            pass(&shop, &Rules::of(&config)).await.unwrap();
            assert!(shop.sold.borrow().is_empty() && shop.changed.borrow().is_empty(), "{config}");
        }
        let shop = shop();
        pass(&shop, &Rules::of(&json!({"reprice": false, "blacklist": ["龙狙"]}))).await.unwrap();
        assert!(shop.sold.borrow().len() == 1 && shop.changed.borrow().is_empty());
    }

    #[tokio::test]
    async fn nothing_is_sold_after_stopping() {
        let stopped = Fake { stop_after: Some(1), ..shop() };
        pass(&stopped, &Rules::default()).await.unwrap();
        assert!(stopped.sold.borrow().is_empty());
        let mut expired = shop();
        expired.stock[1].template = "expired".into();
        assert_eq!(pass(&expired, &Rules::default()).await, Err(UuError::LoginExpired));
        assert!(expired.sold.borrow().is_empty());
    }
}
