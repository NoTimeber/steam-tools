//! CS2 Major 代币:各在线账号的余额、激活买来的代币、查贴纸价格。用代币兑换贴纸还没有。

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Local};
use cpui::{Side, Sort, TableColumn, Ui};
use steam::gc::Game;
use steam::shop::major::{NAME, StickerPrice, Tokens};

use super::{ROW, Seat, head, line, list_height};
use crate::core::Gc;
use crate::core::purchase::PurchaseEvent;
use crate::log::Level;
use crate::pages::Cx;

pub const SHEET: &str = "major";
const CONFIRM: &str = "activate-tokens";

/// 要激活的一份代币。
struct Activation {
    key: String,
    name: String,
    item: u64,
    amount: u32,
}

#[derive(Default)]
pub struct MajorSheet {
    tokens: HashMap<String, Tokens>,
    /// 正在读取、激活或查价格的账号
    busy: HashSet<String>,
    error: String,
    prices: Vec<StickerPrice>,
    priced_at: Option<DateTime<Local>>,
    loading_prices: bool,
    search: String,
    sort: Option<Sort>,
    pending: Option<Activation>,
}

impl MajorSheet {
    pub fn handle(&mut self, event: PurchaseEvent, cx: &mut Cx<'_>) {
        let name = |key: &str| {
            cx.data.rows.iter().find(|row| row.key == key).map_or_else(|| key.to_owned(), |row| row.name.clone())
        };
        let mut problem = None;
        match event {
            PurchaseEvent::Tokens(key, tokens) => {
                self.tokens.insert(key, tokens);
            }
            PurchaseEvent::TokensRead(key, result) => {
                self.busy.remove(&key);
                problem = result.err().map(|error| (Level::Error, format!("{}：代币没读到：{error}", name(&key))));
            }
            PurchaseEvent::Activated(key, amount, result) => {
                self.busy.remove(&key);
                let name = name(&key);
                match result {
                    Ok(true) => cx.log.push(Level::Success, format!("{name}：已激活 {amount} 枚代币")),
                    Ok(false) => {
                        let text = "激活请求已发出，但没等到 GC 确认。请先到游戏里核对，不要直接重复激活";
                        problem = Some((Level::Warn, format!("{name}：{text}")));
                    }
                    Err(error) => problem = Some((Level::Error, format!("{name}：代币没激活：{error}"))),
                }
            }
            PurchaseEvent::Stickers(key, result) => {
                self.busy.remove(&key);
                self.loading_prices = false;
                match result {
                    Ok((prices, missing)) => {
                        cx.log.push(Level::Success, format!("已查到 {} 种贴纸的代币价格", prices.len()));
                        (self.prices, self.priced_at) = (prices, Some(Local::now()));
                        if !missing.is_empty() {
                            problem = Some((Level::Warn, format!("贴纸价格没查全：{missing}")));
                        }
                    }
                    Err(error) => {
                        problem = Some((Level::Error, format!("{}：贴纸价格没查到：{error}", name(&key))));
                    }
                }
            }
            _ => {}
        }
        if let Some((level, text)) = problem {
            self.error.clone_from(&text);
            cx.log.push(level, text);
        }
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, seats: &[Seat]) {
        let width = 760.0_f32.min(ui.window_size().0 - 60.0);
        ui.sheet(SHEET).title(format_args!("Major 代币 {NAME}")).side(Side::Right).size(width).children(|ui| {
            if !self.error.is_empty() && ui.alert(&self.error).danger().closable().closed() {
                self.error.clear();
            }
            ui.column().w_fill().children(|ui| self.accounts(ui, cx, seats));
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                let at = self.priced_at.map(|at| at.format(" %Y-%m-%d %H:%M:%S").to_string());
                ui.text(format_args!("贴纸价格{}", at.unwrap_or_default())).text_sm().muted();
                ui.spacer();
                ui.text_input(&mut self.search).placeholder("搜索贴纸名称 / 编号").clearable().w(260);
            });
            self.stickers(ui);
        });
        let Some(Activation { key, name, item, amount }) = &self.pending else { return };
        let text = format!("给 {name} 激活 {amount} 枚代币？激活后不能退款。");
        let dialog = ui.alert_dialog(CONFIRM, "激活代币").description(text);
        if dialog.confirm("激活").cancel("取消").danger().confirmed() {
            if self.busy.insert(key.clone()) {
                self.error.clear();
                cx.core.activate_tokens(name.clone(), *item);
            }
            self.pending = None;
        }
    }

    fn accounts(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, seats: &[Seat]) {
        head(ui, &[("账号", 150.0), ("代币余额", 80.0), ("未激活", 0.0), ("操作", 170.0)]);
        if seats.is_empty() {
            ui.row().p(8).children(|ui| drop(ui.text("没有在线账号").muted()));
            return;
        }
        ui.list(seats.len()).row_height(ROW).h(list_height(seats.len(), 220.0)).show(|ui, at| {
            let seat = &seats[at];
            let busy = self.busy.contains(&seat.key);
            // 换了游戏或重新登录之后,旧的数不能当真
            let connected = seat.gc == Gc::On(Game::Cs2);
            let tokens = self.tokens.get(&seat.key).filter(|_| connected);
            line(ui).children(|ui| {
                ui.text(&seat.name).w(150).truncate();
                match tokens.and_then(|tokens| tokens.balance) {
                    Some(balance) => ui.text(balance).w(80),
                    None => ui.text("未读取").muted().w(80),
                };
                ui.row().w_fill().gap(4).items_center().overflow_hidden().children(|ui| {
                    let Some(tokens) = tokens.filter(|tokens| !tokens.unused.is_empty()) else {
                        ui.text("—").muted();
                        return;
                    };
                    for (item, amount) in &tokens.unused {
                        let clicked = ui.key(item, |ui| {
                            ui.button(format!("激活 {amount} 枚")).small().outline().disabled(busy).clicked()
                        });
                        if clicked {
                            let (key, name) = (seat.key.clone(), seat.name.clone());
                            self.pending = Some(Activation { key, name, item: *item, amount: *amount });
                            ui.open_dialog(CONFIRM);
                        }
                    }
                });
                ui.row().w(170).gap(4).children(|ui| {
                    let tip = "进 CS2 连上 GC，读代币余额";
                    if ui.button("读取").small().outline().loading(busy).tooltip(tip).clicked() && !busy {
                        self.error.clear();
                        self.busy.insert(seat.key.clone());
                        cx.core.load_tokens(seat.name.clone());
                    }
                    let ready = connected && !busy && !self.loading_prices;
                    if ui.button("查贴纸价格").small().outline().disabled(!ready).clicked() {
                        self.error.clear();
                        self.busy.insert(seat.key.clone());
                        self.loading_prices = true;
                        cx.core.load_sticker_prices(seat.name.clone());
                    }
                });
            });
        });
    }

    fn stickers(&mut self, ui: &mut Ui<'_>) {
        let needle = self.search.trim().to_lowercase();
        let hit =
            |one: &&StickerPrice| one.name.to_lowercase().contains(&needle) || one.id.to_string().contains(&needle);
        let mut found: Vec<&StickerPrice> = self.prices.iter().filter(hit).collect();
        if found.is_empty() {
            let text = match () {
                () if self.loading_prices => "正在查贴纸价格…",
                () if self.prices.is_empty() => "选一个连着 CS2 的账号，点「查贴纸价格」",
                () => "没有匹配的贴纸",
            };
            ui.text(text).muted();
            return;
        }
        if let Some(sort) = self.sort {
            found.sort_by(|a, b| match sort.column {
                2 => sort.order(a.price.cmp(&b.price)),
                _ => Ordering::Equal,
            });
        }
        let columns = [
            TableColumn::new("贴纸").w_fill(),
            TableColumn::new("编号").w(80),
            TableColumn::new("现价(枚)").w(100).sortable(),
            TableColumn::new("原价(枚)").w(100),
        ];
        ui.table(&columns, found.len()).row_height(36).h_fill().sort(&mut self.sort).show(|line, at| {
            let one = found[at];
            line.text(&one.name).truncate();
            line.text(one.id).muted();
            line.text(one.price);
            if one.regular > one.price {
                line.text(one.regular).muted();
            } else {
                line.text("—").muted();
            }
        });
    }
}

#[cfg(test)]
impl super::PurchasePage {
    pub fn put_major_sample(&mut self, key: &str) {
        let tokens = Tokens { balance: Some(350), unused: [(5, 300), (6, 100)].into() };
        self.major.tokens.insert(key.to_owned(), tokens);
        let price = |id: u32| StickerPrice {
            id,
            name: format!("印花 | 队伍 {id}（全息）"),
            price: 20 + id * 7 % 50,
            regular: if id % 3 == 0 { 100 } else { 20 },
        };
        self.major.prices = (1..80).map(price).collect();
        self.major.priced_at = Some(Local::now());
    }

    pub fn activating(&self) -> bool {
        self.major.pending.is_some()
    }
}
