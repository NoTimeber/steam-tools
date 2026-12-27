//! 内购任务:左边商品目录,右边购物车和最近的任务,布局照网页版。
//! 提交任务和激活代币会花钱,都要先点确认。

mod cart;
mod catalog;
mod major;
mod tasks;

use cpui::{Container, IconName, Ui};
use steam::gc::Game;
use store::UnsurePayment;

use super::Cx;
use crate::core::purchase::{Catalog, PurchaseEvent, Rates};
use crate::core::{Gc, Status};
use crate::log::Level;
use crate::money;
use cart::CartPanel;
use catalog::CatalogPanel;
use major::MajorSheet;
use tasks::TaskList;

const ROW: f32 = 40.0;

/// 一个在线账号。
#[derive(Debug, Clone, PartialEq)]
struct Seat {
    key: String,
    name: String,
    /// 钱包币种的 ISO 代码;不知道是空的
    currency: &'static str,
    /// 最小单位
    balance: Option<i64>,
    gc: Gc,
}

impl Seat {
    fn balance_text(&self) -> String {
        self.balance.map_or_else(|| "未知".to_owned(), |cents| money::cents(cents, self.currency))
    }
}

fn seats(cx: &Cx<'_>) -> Vec<Seat> {
    let online = cx.data.rows.iter().filter(|row| *cx.status(&row.key) == Status::Online);
    online
        .map(|row| Seat {
            key: row.key.clone(),
            name: row.name.clone(),
            currency: row.currency.map_or("", money::iso),
            balance: row.balance.map(|balance| (balance * 100.0).round() as i64),
            gc: cx.gc(&row.key),
        })
        .collect()
}

/// 选中账号里最多的币种,一样多时取前面的;没选时是美元。
fn common_currency(picked: &[Seat]) -> &'static str {
    let count = |iso| picked.iter().filter(|seat| seat.currency == iso).count();
    let known = picked.iter().map(|seat| seat.currency).filter(|iso| !iso.is_empty());
    known.fold(("USD", 0), |best, iso| if count(iso) > best.1 { (iso, count(iso)) } else { best }).0
}

/// 列表里的一行。
fn line<'u, 'a>(ui: &'u mut Ui<'a>) -> Container<'u, 'a> {
    ui.row().w_fill().h(ROW).px(8).gap(8).items_center()
}

/// 列表的表头:标题和宽度,0 是占满剩下的。
fn head(ui: &mut Ui<'_>, columns: &[(&str, f32)]) {
    line(ui).children(|ui| {
        for (title, width) in columns {
            let text = ui.text(title).text_sm().muted();
            if *width > 0.0 {
                text.w(*width)
            } else {
                text.w_fill()
            };
        }
    });
    ui.separator();
}

/// 列表多高:行不多时刚好放下,多了就滚动。
fn list_height(rows: usize, most: f32) -> f32 {
    (rows as f32 * ROW).min(most)
}

/// 一个游戏的目录、上次的错误。
#[derive(Default)]
struct Shelf {
    catalog: Option<Catalog>,
    loading: bool,
    error: String,
}

pub struct PurchasePage {
    game: Game,
    started: bool,
    /// 选中账号的键
    selected: Vec<String>,
    shelves: [Shelf; 2],
    rates: Rates,
    loading_rates: bool,
    catalog: CatalogPanel,
    cart: CartPanel,
    tasks: TaskList,
    /// 可能已经扣款、还没核实的订单
    unsure: Vec<UnsurePayment>,
    major: MajorSheet,
}

impl Default for PurchasePage {
    fn default() -> Self {
        Self {
            game: Game::Cs2,
            started: false,
            selected: Vec::new(),
            shelves: Default::default(),
            rates: Rates::default(),
            loading_rates: false,
            catalog: CatalogPanel::default(),
            cart: CartPanel::default(),
            tasks: TaskList::default(),
            unsure: Vec::new(),
            major: MajorSheet::default(),
        }
    }
}

fn at(game: Game) -> usize {
    match game {
        Game::Cs2 => 0,
        Game::Tf2 => 1,
    }
}

impl PurchasePage {
    /// 读出上次关软件前没核实的订单。
    pub fn restore(&mut self, cx: &mut Cx<'_>) {
        self.load_unsure(cx);
        for UnsurePayment { name, reason, .. } in &self.unsure {
            cx.log.push(Level::Warn, format!("{name}：内购订单可能已经扣款（{reason}），先到「内购任务」核实"));
        }
    }

    fn load_unsure(&mut self, cx: &mut Cx<'_>) {
        match cx.core.unsure_orders() {
            Ok(orders) => self.unsure = orders,
            Err(error) => cx.log.push(Level::Error, format!("内购：读不出待核实的订单：{error}")),
        }
    }

    fn unsure_list(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        if self.unsure.is_empty() {
            return;
        }
        let note = "下面的订单可能已经扣款。核实之前这些账号不能再内购。\
                    先看余额、库存或账户页的「消费记录」，看清楚后点「我已核实」。";
        ui.alert(note).title("先别重复购买").warning();
        let mut verified = None;
        for order in &self.unsure {
            ui.key(&order.transaction, |ui| {
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    let text = format!("{} · {}", order.name, order.reason);
                    ui.text(&text).text_sm().truncate().w_fill().tooltip(&text);
                    if ui.button("我已核实").small().outline().clicked() {
                        verified = Some(order.transaction.clone());
                    }
                });
            });
        }
        if let Some(id) = verified {
            match cx.core.forget_order(&id) {
                Ok(()) => self.unsure.retain(|order| order.transaction != id),
                Err(error) => cx.failed(ui, format!("没存上：{error}")),
            }
        }
    }

    pub fn handle(&mut self, event: PurchaseEvent, cx: &mut Cx<'_>) {
        match event {
            PurchaseEvent::Task(task) => {
                self.tasks.put(task);
                self.load_unsure(cx);
            }
            PurchaseEvent::Catalog(game, result) => {
                let shelf = &mut self.shelves[at(game)];
                // 任务里查到的也会送来,那时没有在刷新
                let asked = std::mem::take(&mut shelf.loading);
                match result {
                    Ok(catalog) => {
                        if asked {
                            let count = catalog.items.len();
                            cx.log.push(Level::Success, format!("{} 商品目录已刷新：{count} 件", game.label()));
                        }
                        (shelf.catalog, shelf.error) = (Some(catalog), String::new());
                    }
                    Err(error) => {
                        shelf.error = format!("商品目录没刷新成：{error}");
                        cx.log.push(Level::Error, format!("{} {}", game.label(), shelf.error));
                    }
                }
            }
            PurchaseEvent::Rates(result) => {
                self.loading_rates = false;
                match result {
                    Ok(rates) => {
                        self.rates = rates;
                        cx.log.push(Level::Success, "内购汇率已刷新");
                    }
                    Err(error) => cx.log.push(Level::Error, error),
                }
            }
            event => self.major.handle(event, cx),
        }
    }

    fn load_rates(&mut self, cx: &mut Cx<'_>) {
        if !self.loading_rates {
            self.loading_rates = true;
            cx.core.refresh_rates();
        }
    }

    /// 从 GC 重新查目录:先找已经连着这个游戏的账号,再找没连 GC 的。
    fn load_catalog(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, seats: &[Seat]) {
        let game = self.game;
        let rank = |seat: &&Seat| match seat.gc {
            Gc::On(on) if on == game => 0,
            Gc::Connecting(on) if on == game => 1,
            Gc::Off => 2,
            _ => 3,
        };
        let Some(seat) = seats.iter().min_by_key(rank) else {
            return cx.failed(ui, "没有在线账号，登录后才能从 GC 查商品目录");
        };
        let shelf = &mut self.shelves[at(game)];
        (shelf.loading, shelf.error) = (true, String::new());
        cx.log.push(Level::Info, format!("{}：正在查 {} 商品目录", seat.name, game.label()));
        cx.core.refresh_catalog(seat.name.clone(), game);
        if !self.rates.is_fresh() {
            self.load_rates(cx);
        }
    }

    fn start(&mut self, cx: &Cx<'_>) {
        if !self.started {
            self.started = true;
            self.rates = cx.core.saved_rates();
            for game in [Game::Cs2, Game::Tf2] {
                self.shelves[at(game)].catalog = cx.core.saved_catalog(game);
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        self.start(cx);
        let seats = seats(cx);
        self.selected.retain(|key| seats.iter().any(|seat| seat.key == *key));
        let empty = Catalog::default();
        self.cart.settle(self.game, &seats, self.shelves[at(self.game)].catalog.as_ref().unwrap_or(&empty));
        let picked: Vec<Seat> = seats.iter().filter(|seat| self.selected.contains(&seat.key)).cloned().collect();

        ui.column().fill().px(24).pt(24).gap(12).children(|ui| {
            self.header(ui, cx, &seats, &picked);
            // 和网页版一样,窗口够宽才分左右两栏
            if ui.window_size().0 >= 1280.0 {
                ui.row().fill().gap(16).pb(24).children(|ui| {
                    ui.column()
                        .w(cpui::Sizing::Grow(1.25))
                        .h_fill()
                        .gap(10)
                        .children(|ui| self.goods(ui, cx, &picked, None));
                    // 右下角留出运行日志按钮的位置
                    ui.scroll().fill().gap(12).pb(40).children(|ui| self.side(ui, cx, &seats, &picked));
                });
            } else {
                ui.scroll().fill().gap(12).pb(56).children(|ui| {
                    self.goods(ui, cx, &picked, Some(460.0));
                    self.side(ui, cx, &seats, &picked);
                });
            }
        });
        self.catalog.price_dialog(ui, self.shelves[at(self.game)].catalog.as_ref(), &self.rates, self.loading_rates);
        if self.cart.confirm(ui, cx, self.game)
            && let Some(task) = self.cart.submitted.take()
        {
            self.tasks.put(task);
        }
        self.major.show(ui, cx, &seats);
    }

    fn header(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, seats: &[Seat], picked: &[Seat]) {
        let items = self.shelves[at(self.game)].catalog.as_ref().map_or(0, |catalog| catalog.items.len());
        // 窄窗口放不下一行,按钮换到下面
        let wide = ui.window_size().0 >= 1150.0;
        let frame = if wide { ui.row() } else { ui.flow() };
        frame.w_fill().gap(12).items_center().children(|ui| {
            ui.column().gap(4).children(|ui| {
                ui.title("内购任务");
                ui.row().gap(14).children(|ui| {
                    for text in [
                        format!("当前游戏：{}", self.game.label()),
                        format!("在线账户：{}", seats.len()),
                        format!("已选账户：{}", picked.len()),
                        format!("商品数：{items}"),
                        format!("任务数：{}", self.tasks.count(self.game)),
                    ] {
                        ui.text(text).text_sm().muted();
                    }
                });
            });
            if wide {
                ui.spacer();
            }
            ui.row().gap(8).items_center().children(|ui| {
                let changed = ui.segmented(&mut self.game).small().aria_label("游戏").children(|group| {
                    group.item(Game::Cs2, "CS2");
                    group.item(Game::Tf2, "TF2");
                });
                if changed {
                    self.selected.clear();
                    self.catalog.search.clear();
                }
                if self.game == Game::Cs2 && ui.button("Major 代币").outline().clicked() {
                    ui.open_dialog(major::SHEET);
                }
                if ui.button("刷新账户").outline().tooltip("重新读在线账号和余额").clicked() {
                    cx.reload();
                    cx.log.push(Level::Success, format!("内购在线账户已刷新：{} 个", seats.len()));
                }
                let loading = self.shelves[at(self.game)].loading;
                let button = ui.button("刷新商品").outline().loading(loading);
                if button.tooltip("用一个在线账号进游戏，从 GC 查最新目录").clicked() && !loading {
                    self.load_catalog(ui, cx, seats);
                }
                if ui.button("刷新汇率").outline().loading(self.loading_rates).clicked() {
                    self.load_rates(cx);
                }
            });
        });
    }

    fn goods(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, picked: &[Seat], height: Option<f32>) {
        let shelf = &self.shelves[at(self.game)];
        let view = catalog::View { game: self.game, shelf, rates: &self.rates, picked, height };
        match self.catalog.show(ui, &view) {
            Some(catalog::Click::Add(def_index)) => {
                if let Some(item) = shelf.catalog.as_ref().and_then(|catalog| catalog.find(def_index)) {
                    self.cart.add(cx, self.game, picked, item);
                }
            }
            Some(catalog::Click::Prices) if !self.rates.is_fresh() => self.load_rates(cx),
            _ => {}
        }
    }

    fn side(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, seats: &[Seat], picked: &[Seat]) {
        ui.card().p(16).gap(10).children(|ui| {
            self.cart.show(ui, cx, self.game, (seats, picked), &mut self.selected);
        });
        ui.card().p(16).gap(10).children(|ui| {
            ui.heading("最近任务");
            self.unsure_list(ui, cx);
            ui.column().w_fill().children(|ui| self.tasks.show(ui, self.game));
        });
    }
}

/// 展开、收起的小箭头。
fn arrow(ui: &mut Ui<'_>, open: bool) {
    let color = ui.theme().muted_foreground;
    ui.icon(if open { IconName::ChevronDown } else { IconName::ChevronRight }).text_color(color);
}

#[cfg(test)]
impl PurchasePage {
    /// 编的目录、汇率、购物车和任务。
    pub fn put_sample(&mut self, catalog: Catalog, account: &str) {
        use crate::core::purchase::{Cart, Goods, Stage, Task, TaskAccount};

        self.started = true;
        self.rates = Rates {
            rates: [("USD", 1.0), ("CNY", 7.1), ("EUR", 0.9)].map(|(iso, rate)| (iso.to_owned(), rate)).into(),
            fetched_at: chrono::Utc::now().timestamp(),
        };
        self.selected = vec![account.to_owned()];
        let goods: Vec<Goods> = catalog
            .items
            .iter()
            .filter(|item| item.prices.get("USD").is_some_and(|price| price < 200))
            .take(2)
            .map(|item| Goods {
                def_index: item.def_index,
                name: item.name.clone(),
                quantity: 2,
                price: item.prices.get("USD").unwrap_or(0),
            })
            .collect();
        self.cart.put(Game::Cs2, account, goods.clone());
        let account = |stage, error: &str| TaskAccount {
            cart: Cart { name: "demo_user01".into(), currency: "USD".into(), goods: goods.clone() },
            stage,
            spent: if stage == Stage::Completed { 398 } else { 0 },
            error: error.into(),
        };
        let accounts = vec![
            account(Stage::Completed, ""),
            account(
                Stage::Failed,
                "已成交 20/50 件（1 笔，¥20.00）后第 2 笔失败：等成交回应超时。这一笔可能已经扣款，先核对余额和库存，不要直接重买",
            ),
        ];
        self.tasks.put(Task {
            id: u64::MAX,
            game: Game::Cs2,
            created_at: chrono::Local::now(),
            stage: Stage::Partial,
            accounts,
        });
        self.shelves[0].catalog = Some(catalog);
    }

    pub fn unsure_count(&self) -> usize {
        self.unsure.len()
    }

    pub fn in_cart(&self) -> u32 {
        self.cart.units(self.game)
    }

    pub fn asking(&self) -> bool {
        self.cart.asking()
    }

    pub fn newest_error(&self) -> &str {
        self.tasks.newest_error()
    }

    pub fn task_count(&self) -> usize {
        self.tasks.count(self.game)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn seat(name: &str, currency: &'static str, balance: Option<i64>) -> Seat {
        Seat { key: name.into(), name: name.into(), currency, balance, gc: Gc::Off }
    }

    #[test]
    fn most_common_currency_wins() {
        let picked = |list: &[&'static str]| list.iter().map(|iso| seat("a", iso, None)).collect::<Vec<_>>();
        assert_eq!(common_currency(&[]), "USD");
        assert_eq!(common_currency(&picked(&["CNY", "EUR", "EUR"])), "EUR");
        assert_eq!(common_currency(&picked(&["CNY", "EUR"])), "CNY");
        assert_eq!(common_currency(&picked(&["", "", "RUB"])), "RUB");
    }
}
