//! 市场:求购、出售、我的在售、成交记录四个标签页。
//! 花钱和动物品的操作(挂求购、撤销、上架、下架)都要先点确认。

mod book;
mod buy;
mod chart;
mod deals;
mod listings;
mod pending;
mod quotes;
mod sell;

use cpui::{IconName, Ui};

use super::Cx;
use super::inventory::fetch_icons;
use crate::core::inventory::Icons;
use crate::core::market::MarketEvent;
use crate::core::{Event, Status};
use crate::money;
use buy::BuyTab;
use deals::DealsTab;
use listings::ListingsTab;
use quotes::Quotes;
use sell::SellTab;

/// 价格最高填多少分
const PRICE_MAX: i64 = i32::MAX as i64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Buy,
    Sell,
    Listings,
    Deals,
}

const TABS: [(Tab, &str); 4] =
    [(Tab::Buy, "求购"), (Tab::Sell, "出售"), (Tab::Listings, "我的在售"), (Tab::Deals, "成交记录")];

/// 一个在线、能用市场的账号。
#[derive(Debug, Clone, PartialEq)]
struct Seat {
    key: String,
    name: String,
    /// 不知道是 0
    currency: i64,
    /// 分
    balance: Option<i64>,
}

impl Seat {
    fn label(&self) -> String {
        match self.balance {
            Some(cents) => format!("{}（{}）", self.name, price(cents, self.currency)),
            None => format!("{}（余额未知）", self.name),
        }
    }
}

fn seats(cx: &Cx<'_>) -> Vec<Seat> {
    let online = cx.data.rows.iter().filter(|row| *cx.status(&row.key) == Status::Online);
    online
        .map(|row| Seat {
            key: row.key.clone(),
            name: row.name.clone(),
            currency: row.currency.unwrap_or(0),
            balance: row.balance.map(|balance| (balance * 100.0).round() as i64),
        })
        .collect()
}

fn price(cents: i64, currency: i64) -> String {
    money::format(cents as f64 / 100.0, Some(currency))
}

fn maybe_price(cents: Option<i64>, currency: i64) -> String {
    cents.map_or_else(|| "—".to_owned(), |cents| price(cents, currency))
}

/// 输入框里的「12.3」→ 1230 分;不是正数或太大是 `None`。
fn parse_price(text: &str) -> Option<i64> {
    let text = text.trim().replace(['。', '，', ','], ".");
    let value: f64 = text.parse().ok()?;
    let cents = (value * 100.0).round();
    (cents >= 1.0 && cents <= PRICE_MAX as f64).then_some(cents as i64)
}

/// 填进输入框的样子。
fn plain(cents: i64) -> String {
    format!("{:.2}", cents as f64 / 100.0)
}

/// 秒 → 「2026-12-27 09:05」。
fn minute(time: i64) -> String {
    use chrono::{DateTime, Local};
    match DateTime::from_timestamp(time, 0).filter(|_| time > 0) {
        Some(time) => time.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string(),
        None => "—".to_owned(),
    }
}

/// 行高 40 的表格放下这么多行要多高:表头和行一样高,再加边框。
pub fn table_height(rows: usize) -> f32 {
    40.0 * (rows + 1) as f32 + 4.0
}

/// 表格里物品前面的小图。
fn thumb(ui: &mut Ui<'_>, icons: &Icons, url: &str) {
    ui.row().w(40).h(30).items_center().justify_center().children(|ui| match icons.get(url) {
        Some(Some(bitmap)) => {
            ui.image(bitmap).size(30.0, 30.0);
        }
        _ => {
            let color = ui.theme().border_strong;
            ui.icon(IconName::Package).text_color(color);
        }
    });
}

/// 一块卡片:标题、右边的内容、下面的内容。
fn panel<S>(
    ui: &mut Ui<'_>,
    title: impl std::fmt::Display,
    state: &mut S,
    side: impl FnOnce(&mut Ui<'_>, &mut S),
    body: impl FnOnce(&mut Ui<'_>, &mut S),
) {
    ui.card().p(16).gap(12).children(|ui| {
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.heading(title);
            ui.spacer();
            side(ui, state);
        });
        body(ui, state);
    });
}

/// 画各个标签页时共用的东西。
struct Tools<'t> {
    seats: Vec<Seat>,
    quotes: &'t mut Quotes,
    icons: &'t mut Icons,
    range: &'t mut chart::Range,
}

impl Tools<'_> {
    fn seat(&self, key: &str) -> Option<&Seat> {
        self.seats.iter().find(|seat| seat.key == key)
    }

    fn icons<'i>(&mut self, cx: &mut Cx<'_>, urls: impl Iterator<Item = &'i str>) {
        fetch_icons(self.icons, cx, urls);
    }
}

#[derive(Default)]
pub struct MarketPage {
    tab: Tab,
    buy: BuyTab,
    sell: SellTab,
    listings: ListingsTab,
    deals: DealsTab,
    quotes: Quotes,
    icons: Icons,
    range: chart::Range,
}

impl MarketPage {
    pub fn handle(&mut self, event: Event, cx: &mut Cx<'_>) {
        let event = match event {
            Event::Market(event) => event,
            Event::Icon(url, bitmap) => {
                if let Some(icon) = self.icons.get_mut(&url) {
                    *icon = bitmap;
                }
                return;
            }
            _ => return,
        };
        match event {
            MarketEvent::Quote(topic, result) => self.quotes.put_quote(topic, result),
            MarketEvent::Prices(topic, result) => self.quotes.put_prices(topic, result),
            event @ (MarketEvent::Found(..)
            | MarketEvent::Orders(..)
            | MarketEvent::Placed(..)
            | MarketEvent::Cancelled(..)) => self.buy.handle(event, cx),
            event @ (MarketEvent::Stock(..) | MarketEvent::Sent(..) | MarketEvent::SellDone(..)) => {
                self.sell.handle(event, cx);
            }
            event @ (MarketEvent::Listings(..) | MarketEvent::Removed(..)) => self.listings.handle(event, cx),
            MarketEvent::Deals(key, start, result) => self.deals.put(&key, start, result, cx),
        }
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let Self { tab, buy, sell, listings, deals, quotes, icons, range } = self;
        let mut tools = Tools { seats: seats(cx), quotes, icons, range };
        ui.column().fill().px(24).pt(24).gap(12).children(|ui| {
            ui.row().w_fill().gap(12).items_center().children(|ui| {
                ui.title("市场");
                ui.spacer();
                ui.text(format_args!("在线账户：{}", tools.seats.len())).text_sm().muted();
            });
            ui.tabs(tab, &TABS).line();
            if tools.seats.is_empty() {
                let text = "先到「账户管理」登录账号，再回来。";
                ui.empty("没有在线的账号").icon(IconName::User).description(text).children(|_| {});
                return;
            }
            ui.key(*tab as usize, |ui| {
                // 下面留出运行日志按钮的位置
                ui.scroll().fill().pb(56).gap(14).children(|ui| match tab {
                    Tab::Buy => buy.show(ui, cx, &mut tools),
                    Tab::Sell => sell.show(ui, cx, &mut tools),
                    Tab::Listings => listings.show(ui, cx, &mut tools),
                    Tab::Deals => deals.show(ui, cx, &mut tools),
                });
            });
        });
    }
}

#[cfg(test)]
impl MarketPage {
    /// 求购里选了哪件商品
    pub fn product(&self) -> Option<&str> {
        self.buy.product()
    }

    /// 出售:没核对过的有几种,正在上架吗
    pub fn selling(&self) -> (usize, bool) {
        self.sell.state()
    }

    /// 编的行情、库存、在售和成交记录,打开第 `tab` 个标签页。
    pub fn put_sample(&mut self, account: &str, tab: usize) {
        use steam::market::{Product, Quote};

        self.tab = TABS[tab].0;
        let now = chrono::Utc::now().timestamp();
        let mut items = Vec::new();
        for i in 0..36 {
            items.push(pending::tests::item(i, ["Kilowatt Case", "AK", "M4"][i as usize % 3], 1, i % 9 != 8, None));
        }
        items.push(pending::tests::item(90, "AK", 1, true, Some(now + 90_000)));
        let levels = |from: i64, step: i64| {
            let mut total = 0;
            let level = |at: i64| {
                let quantity = 3 + at * 7 % 40;
                total += quantity;
                steam::market::Level { price: from + at * step, quantity, total }
            };
            (0..12).map(level).collect::<Vec<_>>()
        };
        for name in ["Kilowatt Case", "AK", "M4"] {
            let topic = crate::core::market::Topic { currency: 1, app: 730, name: name.into() };
            let quote = Quote {
                has_book: true,
                highest_buy: Some(261),
                lowest_sell: Some(268),
                sells: levels(268, 2),
                buys: levels(261, -3),
                sell_total: Some(8123),
                buy_total: Some(15002),
                median_text: "$2.66".into(),
                volume: "12,345".into(),
                ..Quote::default()
            };
            self.quotes.put_quote(topic.clone(), Ok(quote));
            let point = |at: i64| steam::market::Point {
                time: now - (400 - at) * 3600,
                price: 250 + (at * 37 % 23) + at / 20,
                volume: 20 + at * 31 % 90,
            };
            self.quotes.put_prices(topic, Ok((0..400).map(point).collect()));
        }
        let product = Product { app: 730, name: "Kilowatt Case".into(), zh: "千瓦武器箱".into() };
        self.buy.put_sample(account, product, 262);
        self.sell.put_sample(account, &items);
        self.listings.put_sample(account);
        self.deals.put_sample(account);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_prices_become_cents() {
        for (text, cents) in [("0.29", 29), (" 12.3 ", 1230), ("1。5", 150), ("2", 200), ("0.01", 1)] {
            assert_eq!(parse_price(text), Some(cents), "{text}");
        }
        for text in ["", "0", "0.001", "-1", "abc", "1e99", "nan", "1.2.3"] {
            assert_eq!(parse_price(text), None, "{text}");
        }
        assert_eq!(plain(5), "0.05");
    }
}
