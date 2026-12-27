//! 商品目录:按分类分组、能收起,搜索,看各币种的价格,加入购物车。

use std::collections::HashSet;

use chrono::{DateTime, Local};
use cpui::Ui;
use steam::gc::Game;
use steam::shop::items::Item;

use super::{ROW, Seat, Shelf, arrow, common_currency, head, line, list_height};
use crate::core::purchase::{Catalog, Rates};
use crate::money;

/// 名称下面还有一行类型
const ITEM_ROW: f32 = 48.0;
const PRICES: &str = "purchase-prices";

pub struct View<'v> {
    pub game: Game,
    pub shelf: &'v Shelf,
    pub rates: &'v Rates,
    pub picked: &'v [Seat],
    /// `None` 是占满
    pub height: Option<f32>,
}

pub enum Click {
    Add(u32),
    /// 要看各币种的价格
    Prices,
}

#[derive(Default)]
pub struct CatalogPanel {
    pub search: String,
    collapsed: HashSet<String>,
    /// 正在看哪件的价格,和当时的币种
    priced: Option<(u32, &'static str)>,
}

enum Row<'c> {
    Group(&'c str, usize),
    Item(&'c Item),
}

/// 目录已经按分类排好,连着的同类归一组。
fn rows<'c>(catalog: &'c Catalog, search: &str, collapsed: &HashSet<String>) -> Vec<Row<'c>> {
    let needle = search.trim().to_lowercase();
    let hit = |item: &&Item| {
        let texts = [item.name.to_lowercase(), item.category.to_lowercase(), item.def_index.to_string()];
        texts.iter().any(|text| text.contains(&needle))
    };
    let items: Vec<&Item> = catalog.items.iter().filter(hit).collect();
    let mut rows = Vec::new();
    for group in items.chunk_by(|a, b| a.category == b.category) {
        let category = group[0].category.as_str();
        rows.push(Row::Group(category, group.len()));
        if !collapsed.contains(category) {
            rows.extend(group.iter().map(|item| Row::Item(item)));
        }
    }
    rows
}

/// 各币种的价格,折成人民币从低到高,折不了的排最后。
fn compared(item: &Item, rates: &Rates) -> Vec<(String, i64, Option<i64>, Option<i64>)> {
    let convert = |(iso, cents): (&String, &i64)| {
        (iso.clone(), *cents, rates.convert(*cents, iso, "USD"), rates.convert(*cents, iso, "CNY"))
    };
    let mut prices: Vec<_> = item.prices.0.iter().map(convert).collect();
    prices.sort_by_key(|(_, _, _, cny)| cny.unwrap_or(i64::MAX));
    prices
}

impl CatalogPanel {
    pub fn show(&mut self, ui: &mut Ui<'_>, view: &View<'_>) -> Option<Click> {
        let currency = common_currency(view.picked);
        ui.row().w_fill().gap(12).items_center().children(|ui| {
            ui.heading("商品列表");
            ui.spacer();
            ui.text_input(&mut self.search).placeholder("搜索商品名称 / 类型 / 编号").clearable().w(280);
        });
        let fetched = view.shelf.catalog.as_ref().filter(|catalog| catalog.fetched_at > 0);
        let fetched = fetched.and_then(|catalog| DateTime::from_timestamp(catalog.fetched_at, 0));
        let rate = match view.rates.rates.get(currency) {
            Some(rate) => format!("汇率参考：1 USD = {rate:.4} {currency}"),
            None if view.rates.rates.is_empty() => "汇率：还没有".to_owned(),
            None => format!("汇率参考：{} 个币种", view.rates.rates.len()),
        };
        ui.flow().w_fill().gap(12).children(|ui| {
            for text in [
                format!("游戏：{}", view.game.label()),
                format!("已选账号：{}", view.picked.len()),
                format!("当前币种：{currency}"),
                "价格源：GC 商品目录".to_owned(),
            ] {
                ui.text(text).text_sm().muted();
            }
            ui.text(rate).text_sm().muted().tooltip(format_args!("来源 {}，以 USD 为基准", steam::rates::SOURCE));
            let fetched = fetched.map(|time| time.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S").to_string());
            ui.text(format_args!("更新时间：{}", fetched.as_deref().unwrap_or("—"))).text_sm().muted();
        });
        if !view.shelf.error.is_empty() {
            ui.alert(&view.shelf.error).danger();
        }

        let rows = view.shelf.catalog.as_ref().map(|catalog| rows(catalog, &self.search, &self.collapsed));
        let rows = rows.unwrap_or_default();
        if rows.is_empty() {
            let text = match &view.shelf.catalog {
                _ if view.shelf.loading => "正在查商品目录…",
                Some(_) => "没有匹配当前搜索条件的商品",
                None => "当前没有本地商品缓存，请点「刷新商品」后再使用",
            };
            ui.row().w_fill().p(16).children(|ui| {
                ui.text(text).muted();
            });
            return None;
        }
        let mut click = None;
        let theme = ui.theme();
        let frame = ui.column().w_fill();
        let frame = match view.height {
            Some(height) => frame.h(height),
            None => frame.h_fill(),
        };
        frame.children(|ui| {
            head(ui, &[("商品", 0.0), ("价格", 130.0), ("操作", 200.0)]);
            ui.list(rows.len()).row_height(ITEM_ROW).h_fill().show(|ui, at| match &rows[at] {
                Row::Group(category, count) => {
                    let open = !self.collapsed.contains(*category);
                    let (_, row) = line(ui).h(ITEM_ROW).bg_muted().children_with_response(|ui| {
                        arrow(ui, open);
                        ui.text(category).font_semibold();
                        ui.badge(format_args!("{count} 项"));
                    });
                    if row.clicked() {
                        if open {
                            self.collapsed.insert((*category).to_owned());
                        } else {
                            self.collapsed.remove(*category);
                        }
                    }
                }
                Row::Item(item) => {
                    line(ui).h(ITEM_ROW).children(|ui| {
                        ui.column().w_fill().children(|ui| {
                            ui.text(&item.name).font_semibold().truncate().tooltip(&item.name);
                            ui.text(&item.category).text_size(11).muted();
                        });
                        ui.row().w(130).gap(4).items_center().children(|ui| match item.prices.get(currency) {
                            Some(price) => {
                                ui.text(money::cents(price, currency)).font_semibold();
                                ui.text(currency).text_sm().muted();
                            }
                            None => {
                                ui.text("没有这个币种").text_sm().text_color(theme.muted_foreground);
                            }
                        });
                        ui.row().w(200).gap(4).items_center().children(|ui| {
                            let label = format!("查看价格({})", item.prices.0.len());
                            if ui.button(label).small().ghost().clicked() {
                                self.priced = Some((item.def_index, currency));
                                click = Some(Click::Prices);
                                ui.open_dialog(PRICES);
                            }
                            let button = ui.button("加入购物车").small().disabled(view.picked.is_empty());
                            if button.clicked() {
                                click = Some(Click::Add(item.def_index));
                            }
                        });
                    });
                }
            });
        });
        click
    }

    pub fn price_dialog(&self, ui: &mut Ui<'_>, catalog: Option<&Catalog>, rates: &Rates, loading: bool) {
        let Some((def_index, current)) = self.priced else { return };
        let Some(item) = catalog.and_then(|catalog| catalog.find(def_index)) else { return };
        ui.dialog(PRICES).title(format_args!("{} 价格列表", item.name)).children(|ui| {
            if loading {
                ui.text("正在查汇率…").text_sm().muted();
            }
            let prices = compared(item, rates);
            ui.column().w_fill().children(|ui| {
                head(ui, &[("币种", 0.0), ("原价", 110.0), ("折算美元", 90.0), ("折算人民币", 90.0)]);
                let theme = ui.theme();
                ui.list(prices.len()).row_height(ROW).h(list_height(prices.len(), 440.0)).show(|ui, at| {
                    let (iso, cents, usd, cny) = &prices[at];
                    let converted = |cents: &Option<i64>, iso: &str| {
                        cents.map_or_else(|| "无法折算".to_owned(), |cents| money::cents(cents, iso))
                    };
                    let row = line(ui).when(iso == current, |row| row.bg(theme.muted));
                    row.children(|ui| {
                        ui.row().w_fill().gap(6).items_center().children(|ui| {
                            ui.text(iso).font_semibold();
                            if iso == current {
                                ui.badge("当前账号币种").success();
                            }
                        });
                        ui.text(money::cents(*cents, iso)).w(110).truncate();
                        ui.text(converted(usd, "USD")).w(90).truncate();
                        ui.text(converted(cny, "CNY")).w(90).truncate();
                    });
                });
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use steam::shop::sheet::Prices;

    use super::*;

    fn item(def_index: u32, name: &str, category: &str) -> Item {
        let prices = Prices([("USD".to_owned(), 100), ("CNY".to_owned(), 650), ("XXX".to_owned(), 1)].into());
        Item { def_index, name: name.into(), category: category.into(), prices }
    }

    #[test]
    fn items_are_grouped_and_searched() {
        let items = vec![item(1, "Name Tag", "工具"), item(2, "扩展", "工具"), item(30, "钥匙", "钥匙")];
        let catalog = Catalog { items, fetched_at: 0 };
        let show = |search: &str, collapsed: &[&str]| -> Vec<String> {
            let collapsed = collapsed.iter().map(|one| (*one).to_owned()).collect();
            let text = |row: Row<'_>| match row {
                Row::Group(name, count) => format!("{name}×{count}"),
                Row::Item(item) => item.def_index.to_string(),
            };
            rows(&catalog, search, &collapsed).into_iter().map(text).collect()
        };
        assert_eq!(show("", &["工具"]), ["工具×2", "钥匙×1", "30"]);
        assert_eq!(show(" name ", &[]), ["工具×1", "1"]);
        assert_eq!(show("30", &[]), ["钥匙×1", "30"]);
        assert!(show("没有", &[]).is_empty());
    }

    #[test]
    fn prices_are_compared_in_yuan() {
        let rates = Rates { rates: [("USD".to_owned(), 1.0), ("CNY".to_owned(), 7.0)].into(), fetched_at: 0 };
        let rows = compared(&item(1, "a", "b"), &rates);
        let isos: Vec<&str> = rows.iter().map(|row| row.0.as_str()).collect();
        assert_eq!(isos, ["CNY", "USD", "XXX"], "便宜的在前,折不了的最后");
        assert_eq!((rows[0].2, rows[1].3, rows[2].3), (Some(93), Some(700), None));
    }
}
