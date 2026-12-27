//! 求购:选几个同币种的账号,搜一件商品看行情,挂求购单;右边是这些账号挂着的求购单。

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use cpui::{Align, Place, TableColumn, Ui};
use steam::market::{BuyOrder, Product, Quote};

use super::book::{Book, Side};
use super::{Seat, Tools, chart, maybe_price, panel, parse_price, plain, price, table_height};
use crate::core::market::{Bid, MarketEvent, Topic};
use crate::log::Level;
use crate::pages::{Cx, icon_button};
use cpui::IconName;

/// 停下打字多久开始搜
const SEARCH_WAIT: Duration = Duration::from_millis(250);
const THREADS: [(usize, &str); 8] = [(1, "1"), (2, "2"), (3, "3"), (4, "4"), (5, "5"), (6, "6"), (7, "7"), (8, "8")];
/// 确认框里最多列几个账号
const LISTED: usize = 8;

pub struct BuyTab {
    /// 选中账号的键,按选的先后
    selected: Vec<String>,
    search: Search,
    book: [bool; 2],
    price: String,
    quantity: String,
    /// 各账号按余额挂满
    fill: bool,
    threads: usize,
    /// 点了挂单、等确认的,和说明
    bid: Option<(Bid, String)>,
    /// 还在挂的账号
    placing: HashSet<String>,
    placed: usize,
    failures: Vec<String>,
    /// 读过的账号和它们的求购单
    orders: BTreeMap<String, Vec<BuyOrder>>,
    loading: HashSet<String>,
    order_error: String,
    /// 点了撤销、等确认的:账号键、求购单
    cancel: Option<(String, BuyOrder)>,
    cancelling: HashSet<String>,
}

impl Default for BuyTab {
    fn default() -> Self {
        Self {
            selected: Vec::new(),
            search: Search::default(),
            book: [false; 2],
            price: String::new(),
            quantity: "1".to_owned(),
            fill: false,
            threads: 2,
            bid: None,
            placing: HashSet::new(),
            placed: 0,
            failures: Vec::new(),
            orders: BTreeMap::new(),
            loading: HashSet::new(),
            order_error: String::new(),
            cancel: None,
            cancelling: HashSet::new(),
        }
    }
}

/// 搜商品的输入框和下拉。
#[derive(Default)]
struct Search {
    text: String,
    typed_at: Option<Instant>,
    /// 正在搜的
    asked: String,
    found: Vec<Product>,
    /// `found` 是搜什么得到的
    found_for: String,
    error: String,
    open: bool,
    product: Option<Product>,
}

impl Search {
    fn put(&mut self, text: String, result: Result<Vec<Product>, String>) {
        if text != self.asked {
            return;
        }
        self.found_for = text;
        self.error.clear();
        match result {
            Ok(found) => self.found = found,
            Err(error) => {
                self.found.clear();
                self.error = error;
            }
        }
    }

    fn pick(&mut self, product: Product) {
        product.label().clone_into(&mut self.text);
        self.product = Some(product);
        (self.open, self.typed_at) = (false, None);
    }

    fn show(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let hint = "搜商品：输中文或英文名，如 千瓦、红线 久经、Mann Co. Key；也能粘贴商品链接";
        let input = ui.text_input(&mut self.text).placeholder(hint).clearable().w_fill().response();
        if input.changed() {
            self.product = None;
            self.open = !self.text.trim().is_empty();
            self.typed_at = Some(Instant::now());
        }
        let query = self.text.trim().to_owned();
        if let Some(at) = self.typed_at {
            if at.elapsed() < SEARCH_WAIT {
                ui.request_repaint_after(SEARCH_WAIT - at.elapsed());
            } else {
                self.typed_at = None;
                if !query.is_empty() {
                    self.asked.clone_from(&query);
                    cx.core.find_products(query.clone());
                }
            }
        }
        if input.clicked() && self.product.is_none() && !query.is_empty() {
            self.open = true;
        }
        if !self.open {
            return;
        }
        let ready = self.found_for == query;
        if input.submitted()
            && ready
            && let Some(first) = self.found.first()
        {
            return self.pick(first.clone());
        }
        let mut picked = None;
        let width = input.rect().w;
        let theme = ui.theme();
        let menu = ui.overlay_for(&input, Place::Below(input.rect()));
        let menu = menu.w(width).p(4).bg_surface().bordered().rounded_md().shadow_md();
        let (_, menu) = menu.children_with_response(|ui| {
            if !ready || self.found.is_empty() {
                let text = match () {
                    () if !ready => "搜索中…",
                    () if !self.error.is_empty() => &self.error,
                    () => "没有找到",
                };
                ui.row().px(8).py(6).children(|ui| {
                    ui.text(text).text_sm().muted();
                });
                return;
            }
            ui.scroll().w_fill().max_h(280).children(|ui| {
                for (at, product) in self.found.iter().enumerate() {
                    let row = ui.key(at, |ui| {
                        let row = ui.row().w_fill().px(8).py(5).gap(8).rounded_sm().items_center();
                        let (_, row) = row.hover(|style| style.bg(theme.muted)).children_with_response(|ui| {
                            ui.text(product.label());
                            ui.text(product.note()).text_sm().muted().truncate().w_fill();
                        });
                        row
                    });
                    if row.clicked() {
                        picked = Some(product.clone());
                    }
                }
            });
        });
        if let Some(product) = picked {
            self.pick(product);
        } else if !input.focused() && !menu.hovered() {
            self.open = false;
        }
    }
}

/// 按余额挂满时每个账号几件;余额不知道是 `None`。
fn affordable(seat: &Seat, cents: i64) -> Option<u32> {
    Some((seat.balance? / cents).max(0).try_into().unwrap_or(u32::MAX))
}

/// 确认框里的话。
fn spell(bid: &Bid, seats: &[&Seat], fill: bool, threads: usize) -> String {
    let currency = seats.first().map_or(0, |seat| seat.currency);
    let (count, each) = (bid.accounts.len(), price(bid.price, currency));
    let item = bid.product.label();
    let tail = "求购单只在卖家成交时才从钱包扣款。";
    if !fill {
        let quantity = bid.accounts.first().map_or(0, |(_, quantity)| *quantity);
        let total = price(bid.price * i64::from(quantity), currency);
        return format!(
            "用 {count} 个账号求购「{item}」，同时挂 {threads} 个。\n每件 {each} × {quantity} 件，单账号总出价 {total}。\n{tail}"
        );
    }
    let mut lines: Vec<String> =
        bid.accounts.iter().take(LISTED).map(|(name, quantity)| format!("· {name}：{quantity} 件")).collect();
    if count > LISTED {
        lines.push(format!("· …等 {count} 个账号"));
    }
    let total: u64 = bid.accounts.iter().map(|(_, quantity)| u64::from(*quantity)).sum();
    format!(
        "用 {count} 个账号各按余额挂满求购「{item}」，同时挂 {threads} 个。\n每件 {each}，合计约 {total} 件：\n{}\n{tail}",
        lines.join("\n")
    )
}

impl BuyTab {
    pub fn handle(&mut self, event: MarketEvent, cx: &mut Cx<'_>) {
        let name = |key: &str| {
            cx.data.rows.iter().find(|row| row.key == key).map_or_else(|| key.to_owned(), |row| row.name.clone())
        };
        match event {
            MarketEvent::Found(text, result) => self.search.put(text, result),
            MarketEvent::Orders(key, result) => {
                self.loading.remove(&key);
                match result {
                    Ok(orders) => {
                        self.orders.insert(key, orders);
                    }
                    Err(error) => {
                        let text = format!("{}：求购单没读到：{error}", name(&key));
                        self.order_error.clone_from(&text);
                        cx.log.push(Level::Error, text);
                    }
                }
            }
            MarketEvent::Placed(key, result) => {
                let name = name(&key);
                match result {
                    Ok(()) => {
                        self.placed += 1;
                        cx.log.push(Level::Success, format!("{name}：求购单已挂上"));
                    }
                    Err(error) => {
                        cx.log.push(Level::Error, format!("{name}：求购没挂上：{error}"));
                        self.failures.push(format!("{name}：{error}"));
                    }
                }
                self.placing.remove(&key);
                self.load(cx, vec![(key, name)]);
            }
            MarketEvent::Cancelled(key, id, result) => {
                self.cancelling.remove(&id);
                match result {
                    Ok(()) => {
                        if let Some(orders) = self.orders.get_mut(&key) {
                            orders.retain(|order| order.id != id);
                        }
                        cx.log.push(Level::Success, format!("{}：求购单已撤销", name(&key)));
                    }
                    Err(error) => {
                        let text = format!("{}：求购单没撤掉：{error}", name(&key));
                        self.order_error.clone_from(&text);
                        cx.log.push(Level::Error, text);
                    }
                }
            }
            _ => {}
        }
    }

    /// 从 Steam 读这些账号(键、名字)的求购单。
    fn load(&mut self, cx: &mut Cx<'_>, accounts: Vec<(String, String)>) {
        let wanted = accounts.into_iter().filter(|(key, _)| self.loading.insert(key.clone()));
        let names: Vec<String> = wanted.map(|(_, name)| name).collect();
        if !names.is_empty() {
            cx.core.load_orders(names);
        }
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, tools: &mut Tools<'_>) {
        self.selected.retain(|key| tools.seat(key).is_some());
        let picked: Vec<Seat> = self.selected.iter().filter_map(|key| tools.seat(key)).cloned().collect();
        let currency = picked.first().map(|seat| seat.currency);
        let count = self.orders.values().map(Vec::len).sum::<usize>();
        ui.row().gap(16).children(|ui| {
            let currency = currency.map_or("未选", |id| crate::money::iso(id));
            for text in
                [format!("已选账户：{}", picked.len()), format!("币种：{currency}"), format!("我的求购：{count}")]
            {
                ui.text(text).text_sm().muted();
            }
        });
        // 和网页版一样,窗口够宽才分左右两栏
        if ui.window_size().0 >= 1280.0 {
            ui.row().w_fill().gap(14).items_start().children(|ui| {
                ui.column().w_fill().children(|ui| self.form(ui, cx, tools, &picked));
                ui.column().w_fill().children(|ui| self.order_list(ui, cx, tools, &picked));
            });
        } else {
            self.form(ui, cx, tools, &picked);
            self.order_list(ui, cx, tools, &picked);
        }
        self.dialogs(ui, cx, tools);
    }

    fn form(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, tools: &mut Tools<'_>, picked: &[Seat]) {
        panel(
            ui,
            "挂求购单",
            self,
            |_, _| {},
            |ui, this| {
                this.accounts(ui, tools, picked);
                // 没选账号也能看行情,用第一个在线的
                let viewer = picked.first().or(tools.seats.first()).cloned();
                let mut again = false;
                ui.text("商品").text_sm().muted();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.column().w_fill().children(|ui| this.search.show(ui, cx));
                    again = ui.button("查行情").outline().disabled(this.search.product.is_none()).clicked();
                });
                if let (Some(product), Some(seat)) = (this.search.product.clone(), viewer) {
                    let topic = Topic { currency: seat.currency, app: product.app, name: product.name.clone() };
                    tools.quotes.want(cx, &seat.name, &topic);
                    if again {
                        tools.quotes.refresh(cx, &seat.name, vec![topic.clone()]);
                    }
                    this.market(ui, cx, tools, (&product, &seat, &topic));
                }
                this.amounts(ui, picked);
            },
        );
    }

    fn accounts(&mut self, ui: &mut Ui<'_>, tools: &Tools<'_>, picked: &[Seat]) {
        let options: Vec<(String, String)> = tools.seats.iter().map(|seat| (seat.key.clone(), seat.label())).collect();
        // 一张求购单只能按一种币种填价
        let currency = picked.first().map(|seat| seat.currency);
        let locked: Vec<String> = tools
            .seats
            .iter()
            .filter(|seat| currency.is_some_and(|currency| seat.currency != currency) || seat.currency == 0)
            .map(|seat| seat.key.clone())
            .collect();
        ui.text("求购账户（可多选，限同一币种）").text_sm().muted();
        ui.row().w_fill().gap(6).items_center().children(|ui| {
            ui.multi_combobox(&mut self.selected, &options).disabled_options(&locked).placeholder("选账号").w_fill();
            if ui.button("全选").small().ghost().clicked() {
                let mut usable = tools.seats.iter().filter(|seat| seat.currency != 0).peekable();
                let target = currency.or(usable.peek().map(|seat| seat.currency));
                self.selected =
                    usable.filter(|seat| Some(seat.currency) == target).map(|seat| seat.key.clone()).collect();
            }
            if ui.button("清空选择").small().ghost().disabled(self.selected.is_empty()).clicked() {
                self.selected.clear();
            }
        });
    }

    /// 行情:几个价、盘口、走势。
    fn market(
        &mut self,
        ui: &mut Ui<'_>,
        cx: &mut Cx<'_>,
        tools: &mut Tools<'_>,
        (product, seat, topic): (&Product, &Seat, &Topic),
    ) {
        let Some(entry) = tools.quotes.quote(topic) else { return };
        let (loading, error, quote) = (entry.loading, entry.error.clone(), entry.value.clone());
        ui.column().w_fill().p(12).gap(10).bg_muted().rounded_md().children(|ui| {
            ui.flow().w_fill().gap(8).items_center().children(|ui| {
                ui.text(product.label()).font_semibold();
                ui.text(product.note()).text_sm().muted();
                if loading {
                    ui.spinner();
                }
            });
            if !error.is_empty() {
                ui.alert(format_args!("行情没查到：{error}")).danger();
            }
            if let Some(quote) = quote {
                let mine = parse_price(&self.price);
                self.prices(ui, &quote, topic.currency);
                if quote.has_book {
                    let book = Book { quote: &quote, currency: topic.currency, side: Side::Buy, mine };
                    if let Some(cents) = book.show(ui, &mut self.book) {
                        self.price = plain(cents);
                    }
                }
                chart::show(ui, cx, tools.quotes, tools.range, (&seat.name, topic), mine);
                let warning = ui.theme().warning;
                for issue in &quote.issues {
                    ui.text(issue).text_sm().text_color(warning);
                }
                if let Some(best) = quote.highest_buy {
                    let label = format!("比最高求购高一档 {}", price(best + 1, topic.currency));
                    if ui.button(label).small().outline().icon(IconName::ArrowUp).clicked() {
                        self.price = plain(best + 1);
                    }
                }
            }
        });
    }

    fn prices(&self, ui: &mut Ui<'_>, quote: &Quote, currency: i64) {
        ui.flow().w_fill().gap(6).children(|ui| {
            ui.badge(format_args!("最高求购 {}", maybe_price(quote.highest_buy, currency))).success();
            let lowest = match quote.lowest_sell {
                Some(cents) => price(cents, currency),
                None if quote.lowest_text.is_empty() => "—".to_owned(),
                None => quote.lowest_text.clone(),
            };
            ui.badge(format_args!("最低在售 {lowest}")).warning();
            if !quote.median_text.is_empty() {
                ui.badge(format_args!("成交均价 {}", quote.median_text));
            }
            if !quote.volume.is_empty() {
                ui.badge(format_args!("24h 销量 {}", quote.volume));
            }
        });
    }

    /// 单价、数量、合计和挂单按钮。
    fn amounts(&mut self, ui: &mut Ui<'_>, picked: &[Seat]) {
        let currency = picked.first().map_or(0, |seat| seat.currency);
        let cents = parse_price(&self.price);
        let counts: Vec<(&Seat, Option<u32>)> =
            cents.map_or_else(Vec::new, |cents| picked.iter().map(|seat| (seat, affordable(seat, cents))).collect());
        let filled: u64 = counts.iter().filter_map(|(_, count)| *count).map(u64::from).sum();
        ui.row().w_fill().gap(12).children(|ui| {
            ui.column().w_fill().gap(4).children(|ui| {
                ui.text("每件求购价").text_sm().muted();
                ui.text_input(&mut self.price).placeholder("0.00").w_fill();
            });
            ui.column().w_fill().gap(4).children(|ui| {
                ui.text("求购数量").text_sm().muted();
                if self.fill {
                    ui.text_input(&mut filled.to_string()).disabled(true).w_fill();
                } else {
                    ui.text_input(&mut self.quantity).placeholder("1").w_fill();
                }
            });
        });
        let tip = "不看上面的数量，每个账号各自按「余额 ÷ 单价」取整挂满";
        ui.checkbox(&mut self.fill, "各账号按余额挂满（每个账号单独取最大数量）").tooltip(tip);
        if self.fill && !counts.is_empty() {
            ui.column().w_fill().p(12).gap(4).bg_muted().rounded_md().children(|ui| {
                ui.text(format_args!("各账号按余额挂满，合计约 {filled} 件")).text_sm().muted();
                for (seat, count) in &counts {
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.text(&seat.name).text_sm().truncate().w_fill();
                        let balance = seat.balance.map(|cents| price(cents, currency));
                        ui.text(balance.as_deref().unwrap_or("余额未知")).text_sm().muted();
                        let count = count.map_or("跳过".to_owned(), |count| format!("{count} 件"));
                        ui.text(count).text_sm().text_align(Align::End).w(70);
                    });
                }
            });
        }
        let quantity = self.quantity.trim().parse::<u32>().ok().filter(|quantity| *quantity > 0);
        let total = match (cents, quantity) {
            _ if self.fill => format!("约 {filled} 件"),
            (Some(cents), Some(quantity)) => price(cents.saturating_mul(quantity.into()), currency),
            _ => "—".to_owned(),
        };
        ui.row().w_fill().items_center().children(|ui| {
            ui.text(if self.fill { "各账号合计求购" } else { "单账号总出价" }).muted();
            ui.spacer();
            ui.text(total).font_semibold();
        });
        let bid = self.search.product.clone().zip(cents).and_then(|(product, price)| {
            let accounts: Vec<(String, u32)> = if self.fill {
                let counts = counts.iter().filter_map(|(seat, count)| Some((seat.name.clone(), (*count)?)));
                counts.filter(|(_, count)| *count > 0).collect()
            } else {
                let quantity = quantity?;
                picked.iter().map(|seat| (seat.name.clone(), quantity)).collect()
            };
            (!accounts.is_empty()).then_some(Bid { product, price, accounts })
        });
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.spacer();
            ui.text("线程").text_sm().muted();
            ui.select(&mut self.threads, &THREADS).small().w(64).tooltip("同时挂几个账号，太多可能触发 Steam 风控");
            let busy = !self.placing.is_empty();
            let button = ui.button("挂求购单").primary().loading(busy).disabled(bid.is_none());
            if button.clicked()
                && !busy
                && let Some(bid) = bid
            {
                let text = spell(&bid, &picked.iter().collect::<Vec<_>>(), self.fill, self.threads);
                self.bid = Some((bid, text));
                ui.open_dialog("place-orders");
            }
        });
        if !self.failures.is_empty() {
            let title = format!("成功 {} 张，失败 {} 张", self.placed, self.failures.len());
            if ui.alert(self.failures.join("\n")).title(title).warning().closable().closed() {
                self.failures.clear();
            }
        }
    }

    fn order_list(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, tools: &Tools<'_>, picked: &[Seat]) {
        let refresh = |ui: &mut Ui<'_>, this: &mut Self| {
            let button = ui.button("刷新").small().outline().loading(!this.loading.is_empty());
            if button.disabled(picked.is_empty()).tooltip("从 Steam 读选中账号的求购单").clicked() {
                this.order_error.clear();
                this.orders.clear();
                this.load(cx, picked.iter().map(|seat| (seat.key.clone(), seat.name.clone())).collect());
            }
        };
        panel(ui, "我的求购单", self, refresh, |ui, this| {
            if !this.order_error.is_empty() && ui.alert(&this.order_error).danger().closable().closed() {
                this.order_error.clear();
            }
            let rows: Vec<(&str, &BuyOrder)> = this
                .orders
                .iter()
                .flat_map(|(key, orders)| orders.iter().map(move |one| (key.as_str(), one)))
                .collect();
            if rows.is_empty() {
                let text = match () {
                    () if !this.loading.is_empty() => "正在读取…",
                    () if picked.is_empty() => "先选账号，再点刷新",
                    () if this.orders.is_empty() => "点刷新，从 Steam 读选中账号的求购单",
                    () => "没有挂着的求购单",
                };
                ui.text(text).text_sm().muted();
                return;
            }
            let columns = [
                TableColumn::new("账号").w(110),
                TableColumn::new("物品").w_fill(),
                TableColumn::new("单价").w(84).align(Align::End),
                TableColumn::new("数量").w(64).align(Align::End),
                TableColumn::new("").w(36),
            ];
            let mut cancel = None;
            let height = table_height(rows.len().min(12));
            ui.table(&columns, rows.len()).row_height(40).h(height).show(|line, at| {
                let (key, order) = rows[at];
                let seat = tools.seat(key);
                line.text(seat.map_or(key, |seat| &seat.name)).truncate();
                line.text(&order.goods.name).truncate();
                line.text(price(order.price, seat.map_or(0, |seat| seat.currency)));
                if order.remaining == order.quantity {
                    line.text(order.quantity);
                } else {
                    line.text(format_args!("{}/{}", order.remaining, order.quantity));
                }
                line.cell(|ui| {
                    let ready = seat.is_some() && !this.cancelling.contains(&order.id);
                    if icon_button(ui, IconName::Trash, "撤销", ready) {
                        cancel = Some((key.to_owned(), order.clone()));
                    }
                });
            });
            if cancel.is_some() {
                this.cancel = cancel;
                ui.open_dialog("cancel-order");
            }
        });
    }

    fn dialogs(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, tools: &Tools<'_>) {
        if let Some((bid, text)) = &self.bid {
            let dialog = ui.alert_dialog("place-orders", "确认挂求购单？").description(text);
            if dialog.confirm("挂单").cancel("取消").confirmed() {
                let keys = bid.accounts.iter().filter_map(|(name, _)| tools.seats.iter().find(|one| one.name == *name));
                self.placing = keys.map(|seat| seat.key.clone()).collect();
                (self.placed, self.failures) = (0, Vec::new());
                cx.log
                    .push(Level::Info, format!("开始用 {} 个账号求购「{}」", bid.accounts.len(), bid.product.label()));
                cx.core.place_orders(bid.clone(), self.threads);
                self.bid = None;
            }
        }
        if let Some((key, order)) = &self.cancel {
            let Some(seat) = tools.seat(key) else { return };
            let text = format!(
                "{} 求购「{}」，单价 {}，还剩 {} 件。",
                seat.name,
                order.goods.name,
                price(order.price, seat.currency),
                order.remaining
            );
            let dialog = ui.alert_dialog("cancel-order", "撤销这张求购单？").description(text);
            if dialog.confirm("撤销").cancel("取消").danger().confirmed() {
                self.cancelling.insert(order.id.clone());
                cx.core.cancel_order(seat.name.clone(), order.id.clone());
                self.cancel = None;
            }
        }
    }

    #[cfg(test)]
    pub fn product(&self) -> Option<&str> {
        self.search.product.as_ref().map(|product| product.name.as_str())
    }

    #[cfg(test)]
    pub fn put_sample(&mut self, account: &str, product: Product, cents: i64) {
        self.selected = vec![account.to_owned()];
        let mut order = BuyOrder { id: "1".into(), price: 255, quantity: 5, remaining: 3, ..BuyOrder::default() };
        order.goods.name = product.label().to_owned();
        self.orders.insert(account.to_owned(), vec![order]);
        self.search.pick(product);
        self.price = plain(cents);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seat(name: &str, balance: Option<i64>) -> Seat {
        Seat { key: name.into(), name: name.into(), currency: 23, balance }
    }

    #[test]
    fn filling_the_balance() {
        assert_eq!(affordable(&seat("a", Some(1000)), 333), Some(3));
        assert_eq!(affordable(&seat("a", Some(332)), 333), Some(0));
        assert_eq!(affordable(&seat("a", None), 333), None);
    }

    #[test]
    fn confirmation_says_the_whole_cost() {
        let product = Product { app: 730, name: "Case".into(), zh: "箱子".into() };
        let bid = |accounts: &[(&str, u32)]| Bid {
            product: product.clone(),
            price: 150,
            accounts: accounts.iter().map(|(name, quantity)| ((*name).to_owned(), *quantity)).collect(),
        };
        let one = seat("a", Some(1000));
        let text = spell(&bid(&[("a", 4), ("b", 4)]), &[&one], false, 2);
        assert!(
            text.contains("用 2 个账号求购「箱子」") && text.contains("¥1.50 × 4 件，单账号总出价 ¥6.00"),
            "{text}"
        );
        let text = spell(&bid(&[("a", 6), ("b", 1)]), &[&one], true, 2);
        assert!(text.contains("合计约 7 件") && text.contains("· a：6 件\n· b：1 件"), "{text}");
    }

    #[test]
    fn late_results_do_not_replace_newer_ones() {
        let mut search = Search { asked: "新".into(), ..Search::default() };
        search.put("旧".into(), Ok(vec![Product::default()]));
        assert!(search.found.is_empty() && search.found_for.is_empty());
        search.put("新".into(), Err("网络不通".into()));
        assert_eq!((search.found_for.as_str(), search.error.as_str()), ("新", "网络不通"));
    }
}
