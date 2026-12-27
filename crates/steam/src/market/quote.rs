//! 行情:盘口、概览价和价格走势。

use chrono::NaiveDateTime;
use serde_json::Value;
use tokio::time::sleep;

use super::names::{Names, listing_url};
use super::{Market, MarketError, count, failed, is_true, number, text};

/// 盘口最多要几档;再往后 Steam 会合并成一大档
const LEVELS_MAX: usize = 30;

/// 盘口的一档。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Level {
    pub price: i64,
    pub quantity: i64,
    /// 到这一档为止共有多少
    pub total: i64,
}

/// 一种商品现在的行情。没拿到的部分留空,原因在 `issues`。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Quote {
    /// 盘口拿到了
    pub has_book: bool,
    /// 没有人求购是 `None`
    pub highest_buy: Option<i64>,
    pub lowest_sell: Option<i64>,
    /// 从低到高
    pub sells: Vec<Level>,
    /// 从高到低
    pub buys: Vec<Level>,
    pub sell_total: Option<i64>,
    pub buy_total: Option<i64>,
    /// 带币种符号的文字
    pub lowest_text: String,
    pub median_text: String,
    pub volume: String,
    pub issues: Vec<String>,
}

/// 价格走势的一个点:一小时或一天。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    /// 开始时间(秒)
    pub time: i64,
    /// 成交中位价
    pub price: i64,
    pub volume: i64,
}

/// 主单位的小数 → 分。
fn cents(value: &Value) -> Option<i64> {
    let value = value.as_f64().or_else(|| value.as_str()?.parse().ok())?;
    Some((value * 100.0).round() as i64).filter(|cents| *cents > 0)
}

/// Steam 给的是 [[价格, 累计数量, 文字], ...]
fn levels(graph: &Value) -> Vec<Level> {
    let mut levels = Vec::new();
    let mut before = 0;
    for row in graph.as_array().into_iter().flatten() {
        let (Some(price), Some(total)) = (cents(&row[0]), number(&row[1])) else { continue };
        if total > before {
            levels.push(Level { price, quantity: total - before, total });
            before = total;
        }
        if levels.len() >= LEVELS_MAX {
            break;
        }
    }
    levels
}

fn digits(text: &str) -> Option<i64> {
    text.chars().filter(char::is_ascii_digit).collect::<String>().parse().ok()
}

/// 总数:有的回应直接给,有的要从一段 HTML 里取第一个高亮的数字。
fn total(count: &Value, summary: &Value, levels: &[Level]) -> Option<i64> {
    let highlighted = || {
        let (_, rest) = summary.as_str()?.split_once("market_commodity_orders_header_promote\">")?;
        digits(rest.split('<').next()?)
    };
    digits(&text(count)).or_else(highlighted).or_else(|| levels.last().map(|level| level.total))
}

fn points(prices: &Value) -> Vec<Point> {
    let rows = prices.as_array().into_iter().flatten();
    let mut points: Vec<Point> = rows
        .filter_map(|row| {
            // Nov 18 2026 01: +0
            let hour = row[0].as_str()?.split(':').next()?;
            let time = NaiveDateTime::parse_from_str(&format!("{hour}:00"), "%b %d %Y %H:%M").ok()?;
            Some(Point { time: time.and_utc().timestamp(), price: cents(&row[1])?, volume: digits(&text(&row[2]))? })
        })
        .collect();
    points.sort_by_key(|point| point.time);
    points
}

/// 价格按哪种钱包币种、哪个地区给。
#[derive(Debug, Clone, Copy)]
pub struct Region<'a> {
    pub currency: i64,
    pub country: &'a str,
}

impl Market {
    /// 盘口和概览价。哪一步没拿到都不算失败,写进 `issues`。
    pub async fn quote(&self, app: u32, name: &str, region: Region<'_>) -> Quote {
        let mut quote = Quote::default();
        let referer = listing_url(app, name);
        let currency = region.currency.to_string();
        let (app_id, country) = (app.to_string(), if region.country.is_empty() { "US" } else { region.country });
        let name_id = self.name_id(app, name).await;
        if name_id.is_empty() {
            quote.issues.push("盘口：找不到这件的编号，查不了最高求购和最低在售".to_owned());
        } else {
            let query = [
                ("country", country),
                ("language", "english"),
                ("currency", &currency),
                ("item_nameid", &name_id),
                ("two_factor", "0"),
            ];
            match self.quote_json("/market/itemordershistogram", &query, &referer).await {
                Ok(json) => {
                    let price = |value: &Value| number(value).filter(|price| *price > 0);
                    quote.has_book = true;
                    quote.highest_buy = price(&json["highest_buy_order"]);
                    quote.lowest_sell = price(&json["lowest_sell_order"]);
                    quote.sells = levels(&json["sell_order_graph"]);
                    quote.buys = levels(&json["buy_order_graph"]);
                    quote.sell_total = total(&json["sell_order_count"], &json["sell_order_summary"], &quote.sells);
                    quote.buy_total = total(&json["buy_order_count"], &json["buy_order_summary"], &quote.buys);
                }
                Err(error) => quote.issues.push(format!("盘口：{error}")),
            }
        }
        let query = [("country", country), ("currency", &currency), ("appid", &app_id), ("market_hash_name", name)];
        match self.quote_json("/market/priceoverview/", &query, &referer).await {
            Ok(json) => {
                quote.lowest_text = text(&json["lowest_price"]);
                quote.median_text = text(&json["median_price"]);
                quote.volume = text(&json["volume"]);
            }
            Err(error) => quote.issues.push(format!("概览价：{error}")),
        }
        quote
    }

    /// 429 等一会再试一次。
    async fn quote_json(&self, path: &str, query: &[(&str, &str)], referer: &str) -> Result<Value, MarketError> {
        let mut result = self.get(path, query, referer).await?.json();
        if result == Err(MarketError::RateLimited) {
            sleep(self.quote_retry).await;
            result = self.get(path, query, referer).await?.json();
        }
        let json = result?;
        match &json["success"] {
            Value::Bool(true) => Ok(json),
            code if number(code) == Some(1) => Ok(json),
            code => Err(failed(format!("Steam 没给（success={code}）"))),
        }
    }

    /// 词库里有就用;没有就试着从商品页里找,没改版的游戏页面里还有。
    async fn name_id(&self, app: u32, name: &str) -> String {
        let known = Names::load().name_id(app, name).to_owned();
        if !known.is_empty() {
            return known;
        }
        let url = listing_url(app, name);
        let path = url.strip_prefix(super::COMMUNITY).unwrap_or_default();
        // 改版后的页面会跳去别处,里面也没有编号
        let Ok(page) = self.get(path, &[], &url).await else { return String::new() };
        let after = page.text.split_once("Market_LoadOrderSpread(").map_or("", |(_, rest)| rest.trim_start());
        after.chars().take_while(char::is_ascii_digit).collect()
    }

    /// 从早到晚:最近一个月按小时,更早按天。
    pub async fn price_history(&self, app: u32, name: &str, region: Region<'_>) -> Result<Vec<Point>, MarketError> {
        let country = if region.country.is_empty() { "US" } else { region.country };
        let (currency, app_id) = (region.currency.to_string(), app.to_string());
        let query = [("country", country), ("currency", &currency), ("appid", &app_id), ("market_hash_name", name)];
        let json = self.get("/market/pricehistory/", &query, &listing_url(app, name)).await?.json()?;
        // 没登录时回一个空数组
        if json.is_array() {
            return Err(MarketError::NeedLogin);
        }
        if !is_true(&json["success"]) || count(&json["success"]) > 1 {
            return Err(failed(format!("Steam 没给价格走势（success={}）", json["success"])));
        }
        Ok(points(&json["prices"]))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::CS2;
    use super::super::tests::{ok, steam};
    use super::*;

    const CHINA: Region<'static> = Region { currency: 23, country: "CN" };

    #[test]
    fn graphs_become_levels() {
        let graph = json!([[2.68, 3, "3 件"], [2.7, 5, ""], ["bad", 6, ""], [2.75, 15, ""], [2.8, 15, ""]]);
        let level = |price, quantity, total| Level { price, quantity, total };
        assert_eq!(levels(&graph), [level(268, 3, 3), level(270, 2, 5), level(275, 10, 15)]);
        // 0.29 * 100 = 28.999…
        assert_eq!(levels(&json!([[0.29, 1, ""]])), [level(29, 1, 1)]);
        let long: Vec<Value> = (1..=50).map(|at| json!([at, at, ""])).collect();
        assert_eq!(levels(&json!(long)).len(), LEVELS_MAX);
        assert!(levels(&Value::Null).is_empty());
    }

    #[test]
    fn history_is_sorted_and_skips_bad_rows() {
        let prices = json!([
            ["Nov 18 2026 01: +0", 2.345, "1,234"],
            ["Nov 17 2026 13: +0", 0.29, "5"],
            ["bad date", 1, "1"],
            ["Nov 16 2026 01: +0", 0, "3"]
        ]);
        let point = |time, price, volume| Point { time, price, volume };
        assert_eq!(points(&prices), [point(1_794_920_400, 29, 5), point(1_794_963_600, 235, 1234)]);
    }

    #[tokio::test]
    async fn quote_has_both_sides() {
        let book = json!({
            "success": 1, "highest_buy_order": "261", "lowest_sell_order": "268",
            "sell_order_graph": [[2.68, 3, ""], [2.7, 5, ""]], "buy_order_graph": [[2.61, 10, ""], [2.5, 40, ""]],
            "sell_order_count": "1,234",
            "buy_order_summary": "<span class=\"market_commodity_orders_header_promote\">5,678</span> 个求购",
        });
        let overview = json!({"success": true, "lowest_price": "¥ 2.68", "median_price": "¥ 2.70", "volume": "100"});
        let (market, task) = steam(vec![(429, String::new()), ok(book), ok(overview)]).await;
        let quote = market.quote(CS2, "Kilowatt Case", CHINA).await;
        assert_eq!((quote.highest_buy, quote.lowest_sell), (Some(261), Some(268)), "429 后又试了一次");
        assert_eq!((quote.sell_total, quote.buy_total), (Some(1234), Some(5678)));
        assert_eq!(quote.buys[1], Level { price: 250, quantity: 30, total: 40 });
        assert_eq!((quote.median_text.as_str(), quote.volume.as_str()), ("¥ 2.70", "100"));
        assert!(quote.has_book && quote.issues.is_empty());
        let seen = task.await.unwrap();
        assert!(seen[1].contains("currency=23&item_nameid=176413986"));
        assert!(seen[2].starts_with(
            "GET /market/priceoverview/?country=CN&currency=23&appid=730&market_hash_name=Kilowatt+Case "
        ));
    }

    #[tokio::test]
    async fn missing_parts_are_explained() {
        let nobody = json!({"success": 1, "highest_buy_order": null, "lowest_sell_order": "150"});
        let (market, _task) = steam(vec![ok(nobody), (429, String::new()), (429, String::new())]).await;
        let quote = market.quote(CS2, "Kilowatt Case", CHINA).await;
        assert_eq!((quote.has_book, quote.highest_buy, quote.lowest_sell), (true, None, Some(150)));
        assert_eq!(quote.issues.len(), 1);
        assert!(quote.issues[0].starts_with("概览价：Steam 限流"));

        // 词库里没有:去商品页找编号
        let page = "<script>Market_LoadOrderSpread( 176096390 );</script>".to_owned();
        let (market, task) = steam(vec![(200, page), ok(json!({"success": 16})), ok(json!({"success": false}))]).await;
        let quote = market.quote(570, "Dota | item", CHINA).await;
        assert_eq!(quote.issues, ["盘口：Steam 没给（success=16）", "概览价：Steam 没给（success=false）"]);
        assert!(task.await.unwrap()[1].contains("item_nameid=176096390"));

        let (market, _task) = steam(vec![(302, "/market/listings/730/G1".into()), ok(json!({"success": true}))]).await;
        assert!(market.quote(CS2, "没有的", CHINA).await.issues[0].contains("找不到这件的编号"));
    }

    #[tokio::test]
    async fn history_needs_a_login() {
        let (market, _task) = steam(vec![(400, "[]".into())]).await;
        assert_eq!(market.price_history(CS2, "X", CHINA).await, Err(MarketError::NeedLogin));
        let prices = json!({"success": true, "prices": [["Nov 18 2026 01: +0", 2.345, "7"]]});
        let (market, _task) = steam(vec![ok(prices)]).await;
        assert_eq!(market.price_history(CS2, "X", CHINA).await.unwrap()[0].volume, 7);
    }
}
