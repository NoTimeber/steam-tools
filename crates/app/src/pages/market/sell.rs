//! 出售:从库存里勾选,定价,上架前重查一遍最新价格,再一件件上架。

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use chrono::Utc;
use cpui::{Align, Color, IconName, TableColumn, Ui};
use steam::inventory::Item;
use steam::market::{CS2, Quote, Sale, TF2, fees};
use tokio_util::sync::CancellationToken;

use super::book::{Book, Side};
use super::pending::{self, Check, Pending, Stack};
use super::quotes::freshness;
use super::{Seat, Tools, chart, panel, price, table_height, thumb};
use crate::core::market::{MarketEvent, Outcome, SellStatus, Topic};
use crate::log::Level;
use crate::pages::{Cx, icon_button};

const PAGE: usize = 30;
const GAMES: [(u32, &str); 2] = [(CS2, "CS2"), (TF2, "TF2")];
/// 一件上架大约几秒
const SECONDS_EACH: f64 = 1.5;

/// 正在上架或上架完的一种。
struct Sent {
    name: String,
    title: String,
    buyer: i64,
    /// 每件的结果;还没轮到是 `None`
    sales: Vec<(Sale, Option<Outcome>)>,
}

impl Sent {
    fn count(&self, status: SellStatus) -> u32 {
        let of = |outcome: &Option<Outcome>| outcome.as_ref().is_some_and(|outcome| outcome.status == status);
        self.sales.iter().filter(|(_, outcome)| of(outcome)).map(|(sale, _)| sale.amount).sum()
    }

    /// 没卖出去的:失败的和没轮到的
    fn left(&self) -> u32 {
        let done = self.count(SellStatus::Listed) + self.count(SellStatus::Waiting);
        self.sales.iter().map(|(sale, _)| sale.amount).sum::<u32>() - done
    }
}

/// 上架前重查价格。
struct Recheck {
    /// 定价时看到的
    before: HashMap<String, Quote>,
    waiting: HashSet<Topic>,
    total: usize,
}

#[derive(Default)]
pub struct SellTab {
    /// 账号键
    account: String,
    app: u32,
    loading: bool,
    error: String,
    stacks: Option<Vec<Stack>>,
    pieces: u32,
    search: String,
    all: bool,
    page: usize,
    pending: Vec<Pending>,
    recheck: Option<Recheck>,
    checks: Vec<Check>,
    /// 点了上架、等确认的那一份和说明
    asking: String,
    selling: Option<CancellationToken>,
    sent: Vec<Sent>,
    sell_error: String,
}

/// 点了待上架里的什么。
enum Act {
    Refresh(usize),
    Remove(usize),
}

impl SellTab {
    fn busy(&self) -> bool {
        self.selling.is_some() || self.recheck.is_some()
    }

    pub fn handle(&mut self, event: MarketEvent, cx: &mut Cx<'_>) {
        match event {
            MarketEvent::Stock(key, app, result) if key == self.account && app == self.app => {
                self.loading = false;
                match result {
                    Ok(items) => self.put(&items),
                    Err(error) => {
                        cx.log.push(Level::Error, format!("库存没读到：{error}"));
                        self.error = error;
                    }
                }
            }
            MarketEvent::Sent(asset_id, outcome) => {
                let Some((title, slot)) = self.sent.iter_mut().find_map(|sent| {
                    let slot = sent.sales.iter_mut().find(|(sale, _)| sale.asset_id == asset_id)?;
                    Some((&sent.title, &mut slot.1))
                }) else {
                    return;
                };
                let level = match outcome.status {
                    SellStatus::Listed => Level::Success,
                    SellStatus::Waiting => Level::Info,
                    SellStatus::Failed => Level::Error,
                };
                cx.log.push(level, format!("「{title}」{asset_id}：{}", outcome.note));
                *slot = Some(outcome);
            }
            MarketEvent::SellDone(result) => self.sold(result, cx),
            _ => {}
        }
    }

    fn put(&mut self, items: &[Item]) {
        let stacks = pending::stacks(items, Utc::now().timestamp());
        self.pieces = stacks.iter().map(|stack| stack.total).sum();
        pending::rebind(&mut self.pending, &stacks);
        self.stacks = Some(stacks);
    }

    /// 上架结束:没卖出去的留在待上架里,方便改价再试。
    fn sold(&mut self, result: Result<(), String>, cx: &mut Cx<'_>) {
        self.selling = None;
        self.sell_error = result.err().unwrap_or_default();
        self.pending.retain_mut(|one| {
            let Some(sent) = self.sent.iter().find(|sent| sent.name == one.stack.name) else { return true };
            let left = sent.left();
            one.quantity = left.to_string();
            left > 0
        });
        cx.log.push(Level::Info, format!("上架结束：{}", self.summary()));
        // 库存变了
        if let Some(row) = cx.data.rows.iter().find(|row| row.key == self.account) {
            let name = row.name.clone();
            self.load(cx, &name);
        }
    }

    fn summary(&self) -> String {
        let count = |status| self.sent.iter().map(|sent| sent.count(status)).sum::<u32>();
        let mut parts = vec![format!("已上架 {} 件", count(SellStatus::Listed))];
        for (status, label) in [(SellStatus::Waiting, "待确认"), (SellStatus::Failed, "失败")] {
            if count(status) > 0 {
                parts.push(format!("{label} {} 件", count(status)));
            }
        }
        parts.join("，")
    }

    fn load(&mut self, cx: &mut Cx<'_>, name: &str) {
        (self.loading, self.error) = (true, String::new());
        cx.core.load_stock(name.to_owned(), self.app);
    }

    /// 换账号或游戏:待上架的都不算数了。
    fn turn(&mut self, account: String, app: u32) {
        *self = Self { account, app, all: self.all, ..Self::default() };
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, tools: &mut Tools<'_>) {
        // 正在上架时账号掉线也不清空,等它报结果
        if tools.seat(&self.account).is_none() && self.selling.is_none() {
            let account = tools.seats.first().map(|seat| seat.key.clone()).unwrap_or_default();
            self.turn(account, if self.app == 0 { CS2 } else { self.app });
        }
        let Some(seat) = tools.seat(&self.account).cloned() else {
            ui.text("正在上架的账号断线了，等它回来…").muted();
            return;
        };
        if self.stacks.is_none() && !self.loading && self.error.is_empty() {
            self.load(cx, &seat.name);
        }
        self.watch_recheck(ui, tools, &seat);
        self.inventory(ui, cx, tools, &seat);
        self.waiting(ui, cx, tools, &seat);
        self.results(ui, seat.currency);
        self.confirm(ui, cx, &seat);
        self.changed(ui, cx, &seat);
        if !self.pending.is_empty() {
            // 「x 秒前」会走
            ui.request_repaint_after(Duration::from_secs(10));
        }
    }

    fn inventory(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, tools: &mut Tools<'_>, seat: &Seat) {
        let side = |ui: &mut Ui<'_>, this: &mut Self| {
            let Some(stacks) = &this.stacks else { return };
            let sellable: u32 = stacks.iter().map(|stack| stack.sellable).sum();
            let iso = crate::money::iso(seat.currency);
            let text = format!("{} 种 · 共 {} 件，可出售 {sellable} 件 · 币种 {iso}", stacks.len(), this.pieces);
            ui.text(text).text_sm().muted();
        };
        panel(ui, "库存", self, side, |ui, this| {
            this.toolbar(ui, cx, tools, seat);
            if !this.error.is_empty() {
                ui.alert(format_args!("库存没读到：{}", this.error)).danger();
            }
            let Some(stacks) = &this.stacks else {
                if this.loading {
                    ui.row().h(60).gap(10).items_center().children(|ui| {
                        ui.spinner();
                        ui.text("正在读取库存…").muted();
                    });
                }
                return;
            };
            let word = this.search.trim().to_lowercase();
            let shown: Vec<&Stack> = stacks
                .iter()
                .filter(|stack| this.all || stack.sellable > 0)
                .filter(|stack| [&stack.title, &stack.name].iter().any(|text| text.to_lowercase().contains(&word)))
                .collect();
            if shown.is_empty() {
                let text = match () {
                    () if stacks.is_empty() => "这个账号没有这个游戏的物品",
                    () if word.is_empty() => "没有可出售的物品，关掉「只看可出售」看全部",
                    () => "没有符合条件的物品",
                };
                ui.text(text).muted();
                return;
            }
            let pages = shown.len().div_ceil(PAGE);
            this.page = this.page.min(pages - 1);
            let rows = &shown[this.page * PAGE..shown.len().min((this.page + 1) * PAGE)];
            tools.icons(cx, rows.iter().map(|stack| stack.icon.as_str()));
            let busy = this.selling.is_some() || this.recheck.is_some();
            let toggled = stock_table(ui, tools, rows, &this.pending, busy).map(|at| rows[at].clone());
            if pages > 1 {
                ui.pagination(&mut this.page, pages);
            }
            if let Some(stack) = toggled {
                let before = this.pending.len();
                this.pending.retain(|one| one.stack.name != stack.name);
                if this.pending.len() == before {
                    this.pending.push(Pending::new(stack));
                }
            }
        });
    }

    fn toolbar(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, tools: &Tools<'_>, seat: &Seat) {
        let options: Vec<(String, String)> = tools.seats.iter().map(|seat| (seat.key.clone(), seat.label())).collect();
        ui.flow().w_fill().gap(8).items_center().children(|ui| {
            let busy = self.busy();
            let (mut key, mut app) = (self.account.clone(), self.app);
            ui.combobox(&mut key, &options).w(230).disabled(busy);
            ui.select(&mut app, &GAMES).w(84).disabled(busy);
            if (&key, app) != (&self.account, self.app) {
                self.turn(key, app);
                return;
            }
            let refresh = ui.button("刷新库存").outline().loading(self.loading).disabled(busy);
            if refresh.clicked() && !self.loading {
                self.load(cx, &seat.name);
            }
            ui.text_input(&mut self.search).placeholder("搜物品：中文或英文名").clearable().w(200);
            let mut only = !self.all;
            if ui.switch(&mut only, "只看可出售").changed() {
                self.all = !only;
            }
        });
    }

    fn waiting(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, tools: &mut Tools<'_>, seat: &Seat) {
        let topic = |one: &Pending| Topic { currency: seat.currency, app: one.stack.app, name: one.stack.name.clone() };
        for one in &self.pending {
            tools.quotes.want(cx, &seat.name, &topic(one));
        }
        tools.icons(cx, self.pending.iter().map(|one| one.stack.icon.as_str()));
        let sums = pending::totals(&self.pending);
        let title = format!("待上架（{} 种，{} 件）", self.pending.len(), sums.pieces);
        let mut refresh_all = false;
        let side = |ui: &mut Ui<'_>, this: &mut Self| {
            let ready = !this.pending.is_empty() && !this.busy();
            refresh_all = ui.button("全部刷新").small().ghost().disabled(!ready).clicked();
            if ui.button("清空").small().ghost().disabled(!ready).clicked() {
                this.pending.clear();
            }
        };
        panel(ui, title, self, side, |ui, this| {
            if this.pending.is_empty() {
                let text = "在上面的库存里勾选要卖的物品；同名的是一行，填数量和单件价（买家付和到手填一个，另一个按 Steam 手续费自动算）";
                ui.text(text).text_sm().muted();
                return;
            }
            let busy = this.busy();
            let mut act = None;
            for (at, one) in this.pending.iter_mut().enumerate() {
                let topic = topic(one);
                let name = one.stack.name.clone();
                let done = ui.key(name, |ui| row(ui, cx, tools, (seat, &topic), one, busy));
                act = done.map(|remove| if remove { Act::Remove(at) } else { Act::Refresh(at) }).or(act);
            }
            match act {
                Some(Act::Refresh(at)) => tools.quotes.refresh(cx, &seat.name, vec![topic(&this.pending[at])]),
                Some(Act::Remove(at)) => {
                    this.pending.remove(at);
                }
                None => {}
            }
            this.submit(ui, cx, tools, seat);
        });
        if refresh_all {
            tools.quotes.refresh(cx, &seat.name, self.pending.iter().map(topic).collect());
        }
    }

    /// 合计和上架按钮。
    fn submit(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, tools: &mut Tools<'_>, seat: &Seat) {
        let sums = pending::totals(&self.pending);
        let problem = pending::problem(&self.pending);
        let warning = ui.theme().warning;
        ui.flow().w_fill().gap(14).items_center().children(|ui| {
            ui.text(format_args!("已定价 {} / {} 种", sums.priced, self.pending.len())).text_sm();
            ui.text(format_args!("共 {} 件", sums.pieces)).text_sm();
            ui.text(format_args!("买家共付 {}", price(sums.buyer, seat.currency))).text_sm().font_semibold();
            ui.text(format_args!("到手共 {}", price(sums.receive, seat.currency))).text_sm().font_semibold();
        });
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            if let Some(recheck) = &self.recheck {
                let done = recheck.total - recheck.waiting.len();
                ui.text(format_args!("上架前核对最新价格 {done}/{}…", recheck.total)).text_sm().muted();
            } else if self.selling.is_some() {
                let all = self.sent.iter().map(|sent| sent.sales.len()).sum::<usize>();
                let done =
                    self.sent.iter().flat_map(|sent| &sent.sales).filter(|(_, outcome)| outcome.is_some()).count();
                let text = format!("正在上架 {done}/{all}，自动确认还要再等一会…");
                ui.text(text).text_sm().muted();
            } else if let Some(problem) = &problem {
                ui.text(problem).text_sm().text_color(warning);
            }
            ui.spacer();
            if let Some(stop) = &self.selling {
                let stopping = stop.is_cancelled();
                if ui.button(if stopping { "正在停止" } else { "停止" }).disabled(stopping).outline().clicked() {
                    stop.cancel();
                }
            } else if self.recheck.is_some() && ui.button("取消").outline().clicked() {
                self.recheck = None;
            }
            let label = format!("上架（{} 件）", sums.pieces);
            let button = ui.button(label).primary().loading(self.busy()).disabled(problem.is_some());
            if button.clicked() && !self.busy() {
                self.start_recheck(cx, tools, seat);
            }
        });
    }

    /// 先把每种的最新价格重查一遍。
    fn start_recheck(&mut self, cx: &mut Cx<'_>, tools: &mut Tools<'_>, seat: &Seat) {
        let topics: Vec<Topic> = self.pending.iter().map(|one| self.topic(one, seat)).collect();
        let before = topics.iter().filter_map(|topic| {
            let quote = tools.quotes.quote(topic)?.value.as_ref()?;
            quote.has_book.then(|| (topic.name.clone(), Quote::clone(quote)))
        });
        self.recheck =
            Some(Recheck { before: before.collect(), waiting: topics.iter().cloned().collect(), total: topics.len() });
        self.checks.clear();
        tools.quotes.refresh(cx, &seat.name, topics);
    }

    #[expect(clippy::unused_self)]
    fn topic(&self, one: &Pending, seat: &Seat) -> Topic {
        Topic { currency: seat.currency, app: one.stack.app, name: one.stack.name.clone() }
    }

    /// 都查完了就比较:没变直接问要不要上架,变了先给看。
    fn watch_recheck(&mut self, ui: &mut Ui<'_>, tools: &Tools<'_>, seat: &Seat) {
        let Some(recheck) = &mut self.recheck else { return };
        recheck.waiting.retain(|topic| tools.quotes.quote(topic).is_none_or(|entry| entry.loading));
        if !recheck.waiting.is_empty() {
            return;
        }
        let Some(recheck) = self.recheck.take() else { return };
        let after = |one: &Pending| {
            let entry = tools.quotes.quote(&self.topic(one, seat));
            let entry = entry.ok_or_else(|| "没拿到最新价格".to_owned())?;
            if !entry.error.is_empty() {
                return Err(entry.error.clone());
            }
            let quote = entry.value.clone().ok_or_else(|| "没拿到最新价格".to_owned())?;
            if quote.has_book { Ok(quote) } else { Err(quote.issues.join("；")) }
        };
        let checks = self.pending.iter().map(|one| {
            let after = after(one);
            let after = after.as_deref().map_err(Clone::clone);
            pending::check(one, recheck.before.get(&one.stack.name), after, seat.currency)
        });
        self.checks = checks.filter(|check| !check.error.is_empty() || !check.reasons.is_empty()).collect();
        self.ask(ui, seat);
    }

    fn ask(&mut self, ui: &mut Ui<'_>, seat: &Seat) {
        let sums = pending::totals(&self.pending);
        let count = self.pending.iter().map(|one| one.sales().len()).sum::<usize>();
        let checked = if self.checks.is_empty() { "\n价格刚核对过，没有变化。" } else { "" };
        self.asking = format!(
            "用 {} 上架 {} 种物品，共 {} 件：买家共付 {}，扣手续费后到手共 {}。\n\
             导入了 maFile 的账号会自动做手机确认；没导入的要在 Steam 手机 App 里逐个确认，否则不会出现在市场上。\n\
             一件件上架，大约要 {:.0} 秒，自动确认还要再等一会。{checked}",
            seat.name,
            self.pending.len(),
            sums.pieces,
            price(sums.buyer, seat.currency),
            price(sums.receive, seat.currency),
            (count as f64 * SECONDS_EACH).ceil(),
        );
        ui.open_dialog(if self.checks.is_empty() { "sell-confirm" } else { "sell-changed" });
    }

    fn confirm(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, seat: &Seat) {
        if self.asking.is_empty() {
            return;
        }
        let dialog = ui.alert_dialog("sell-confirm", "确定上架？").description(&self.asking);
        if dialog.confirm("上架").cancel("取消").confirmed() {
            self.start(cx, seat);
        }
    }

    fn start(&mut self, cx: &mut Cx<'_>, seat: &Seat) {
        // 确认框开着的时候库存可能刷新过
        if self.busy() || pending::problem(&self.pending).is_some() {
            return;
        }
        let sent = self.pending.iter().map(|one| Sent {
            name: one.stack.name.clone(),
            title: one.stack.title.clone(),
            buyer: one.buyer_pays().unwrap_or(0),
            sales: one.sales().into_iter().map(|sale| (sale, None)).collect(),
        });
        self.sent = sent.collect();
        self.sell_error.clear();
        self.asking.clear();
        let sales: Vec<Sale> = self.sent.iter().flat_map(|sent| &sent.sales).map(|(sale, _)| sale.clone()).collect();
        cx.log.push(Level::Info, format!("{}：开始上架，{} 次提交", seat.name, sales.len()));
        let stop = CancellationToken::new();
        self.selling = Some(stop.clone());
        cx.core.sell(seat.name.clone(), sales, stop);
    }

    /// 价格变了,先看一下再决定。
    fn changed(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, seat: &Seat) {
        if self.checks.is_empty() {
            return;
        }
        let mut change = None;
        let mut go = false;
        let checks = &self.checks;
        let changed = checks.iter().any(|check| check.error.is_empty());
        let title = if changed { "价格变了，先看一下再上架" } else { "没能核对最新价格" };
        let sums = pending::totals(&self.pending);
        ui.dialog("sell-changed").title(title).children(|ui| {
            let danger = ui.theme().danger;
            ui.scroll().w_fill().max_h(340).gap(10).children(|ui| {
                for check in checks {
                    ui.column().w_fill().p(10).gap(3).bg_muted().rounded_md().children(|ui| {
                        ui.text(&check.title).font_semibold();
                        if !check.error.is_empty() {
                            ui.text(format_args!("没能核对最新价格：{}", check.error)).text_sm().muted();
                            return;
                        }
                        ui.text(check.reasons.join("，")).text_sm();
                        for line in &check.lines {
                            ui.text(line).text_sm().muted();
                        }
                        if !check.warning.is_empty() {
                            ui.text(&check.warning).text_sm().text_color(danger);
                        }
                        if let Some(cents) = check.suggestion {
                            let label = format!("改为新最低在售 −0.01（{}）", price(cents, seat.currency));
                            let clicked = ui.key(&check.name, |ui| ui.button(label).small().outline().clicked());
                            if clicked {
                                change = Some((check.name.clone(), cents));
                            }
                        }
                    });
                }
            });
            ui.text(format_args!(
                "用 {} 上架，共 {} 件：买家共付 {}，到手共 {}。",
                seat.name,
                sums.pieces,
                price(sums.buyer, seat.currency),
                price(sums.receive, seat.currency)
            ))
            .text_sm();
            ui.row().w_fill().gap(8).children(|ui| {
                ui.spacer();
                if ui.button("返回修改").outline().clicked() {
                    ui.close_dialog("sell-changed");
                }
                if ui.button("按原价继续上架").primary().clicked() {
                    ui.close_dialog("sell-changed");
                    go = true;
                }
            });
        });
        if let Some((name, cents)) = change {
            if let Some(one) = self.pending.iter_mut().find(|one| one.stack.name == name) {
                one.set_buyer(cents);
            }
            self.checks.retain(|check| check.name != name);
            if self.checks.is_empty() {
                // 都改好了,回去再点一次上架,会重新核对
                ui.close_dialog("sell-changed");
            }
        }
        if go {
            self.start(cx, seat);
        }
    }

    fn results(&mut self, ui: &mut Ui<'_>, currency: i64) {
        if self.sent.is_empty() {
            return;
        }
        let done = self.selling.is_none();
        let mut close = false;
        let side = |ui: &mut Ui<'_>, this: &mut Self| {
            ui.text(this.summary()).text_sm();
            close = done && ui.button("收起").small().ghost().clicked();
        };
        panel(ui, "上架结果", self, side, |ui, this| {
            if !this.sell_error.is_empty() {
                let text = format!("{}。没上架的件数留在待上架里，可以再试。", this.sell_error);
                ui.alert(text).title("中途停了，后面的没有提交").danger();
            }
            if done && this.sent.iter().any(|sent| sent.count(SellStatus::Waiting) > 0) {
                let text = "有物品还要确认，确认前不会出现在市场上；可以在「我的在售」里看「待确认」的。";
                ui.alert(text).warning();
            }
            for sent in &this.sent {
                let all: u32 = sent.sales.iter().map(|(sale, _)| sale.amount).sum();
                let [listed, waiting, failed] =
                    [SellStatus::Listed, SellStatus::Waiting, SellStatus::Failed].map(|status| sent.count(status));
                let title = format!("{} ×{all}：已上架 {listed}，待确认 {waiting}，失败 {failed}", sent.title);
                ui.key(&sent.name, |ui| {
                    ui.collapsible(title).default_open(done && failed > 0).children(|ui| {
                        for (sale, outcome) in &sent.sales {
                            ui.row().w_fill().gap(10).items_center().children(|ui| {
                                let amount =
                                    if sale.amount > 1 { format!(" ×{}", sale.amount) } else { String::new() };
                                ui.text(format_args!("{}{amount}", sale.asset_id)).text_sm().muted();
                                ui.text(price(sent.buyer, currency)).text_sm();
                                match outcome {
                                    Some(outcome) => {
                                        match outcome.status {
                                            SellStatus::Listed => ui.badge("已上架").success(),
                                            SellStatus::Waiting => ui.badge("待确认").warning(),
                                            SellStatus::Failed => ui.badge("失败").danger(),
                                        };
                                        ui.text(&outcome.note).text_sm().muted().w_fill();
                                    }
                                    None => {
                                        ui.badge(if done { "没提交" } else { "排队中" });
                                    }
                                }
                            });
                        }
                    });
                });
            }
        });
        if close {
            self.sent.clear();
        }
    }

    #[cfg(test)]
    pub fn state(&self) -> (usize, bool) {
        (self.checks.len(), self.selling.is_some())
    }

    #[cfg(test)]
    pub fn put_sample(&mut self, account: &str, items: &[Item]) {
        self.turn(account.to_owned(), CS2);
        self.put(items);
        for (at, cents) in [(0, 266), (1, 1500)] {
            let mut one = Pending::new(self.stacks.as_ref().unwrap()[at].clone());
            one.set_buyer(cents);
            one.open = at == 0;
            self.pending.push(one);
        }
    }
}

/// 返回点了哪一行的勾选。
fn stock_table(ui: &mut Ui<'_>, tools: &Tools<'_>, rows: &[&Stack], pending: &[Pending], busy: bool) -> Option<usize> {
    let columns = [
        TableColumn::new("").w(24),
        TableColumn::new("").w(40),
        TableColumn::new("物品").w_fill(),
        TableColumn::new("外观").w(80),
        TableColumn::new("稀有度").w(84),
        TableColumn::new("总数").w(48).align(Align::End),
        TableColumn::new("可出售").w(56).align(Align::End),
        TableColumn::new("说明").w(210),
    ];
    let (now, foreground) = (Utc::now().timestamp(), ui.theme().foreground);
    let mut toggled = None;
    // 太长就在表格里滚,下面的待上架不会被推得太远
    let height = table_height(rows.len().min(9));
    ui.table(&columns, rows.len()).row_height(40).h(height).show(|line, at| {
        let stack = rows[at];
        line.cell(|ui| {
            let mut on = pending.iter().any(|one| one.stack.name == stack.name);
            let tick = ui.checkbox(&mut on, "").aria_label(&stack.title);
            if tick.disabled(busy || stack.sellable == 0).changed() {
                toggled = Some(at);
            }
        });
        line.cell(|ui| thumb(ui, tools.icons, &stack.icon));
        line.text(&stack.title).truncate();
        line.text(&stack.exterior).muted().truncate();
        let color = stack.rarity_rgb.map_or(foreground, Color::hex);
        line.text(&stack.rarity).truncate().text_color(color);
        line.text(stack.total);
        line.text(stack.sellable);
        line.text(stack.note(now)).muted().truncate();
    });
    toggled
}

/// 待上架的一种:名字和数量一行,参考价和定价一行,展开是盘口和走势。
/// 返回 `Some(true)` 是移除,`Some(false)` 是刷新盘口。
fn row(
    ui: &mut Ui<'_>,
    cx: &mut Cx<'_>,
    tools: &mut Tools<'_>,
    (seat, topic): (&Seat, &Topic),
    one: &mut Pending,
    busy: bool,
) -> Option<bool> {
    let mut act = None;
    let currency = seat.currency;
    let entry = tools.quotes.quote(topic);
    let quote = entry.and_then(|entry| entry.value.clone());
    let (loading, error) = entry.map_or((false, String::new()), |entry| (entry.loading, entry.error.clone()));
    let age = entry.and_then(|entry| entry.at).map(|at| freshness(at.elapsed()));
    let lowest = quote.as_ref().and_then(|quote| quote.lowest_sell);
    let warning = ui.theme().warning;
    ui.column().w_fill().p(10).gap(8).bordered().rounded_md().children(|ui| {
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            let (icon, label) = if one.open {
                (IconName::ChevronDown, "收起盘口")
            } else {
                (IconName::ChevronRight, "盘口和走势")
            };
            if icon_button(ui, icon, label, true) {
                one.open = !one.open;
            }
            thumb(ui, tools.icons, &one.stack.icon);
            ui.text(&one.stack.title).font_semibold().truncate().w_fill();
            ui.text("数量").text_sm().muted();
            ui.text_input(&mut one.quantity).small().disabled(busy).w(56);
            let all = ui.button(format_args!("全部（{}）", one.stack.sellable)).small().ghost();
            if all.disabled(busy).clicked() {
                one.quantity = one.stack.sellable.to_string();
            }
            let sum = one.cents.zip(one.count()).map(|(cents, count)| cents * i64::from(count));
            ui.text(format_args!("小计到手 {}", super::maybe_price(sum, currency))).text_sm();
            if icon_button(ui, IconName::Close, "移除", !busy) {
                act = Some(true);
            }
        });
        ui.row().w_fill().gap(14).items_center().children(|ui| {
            ui.column().w_fill().gap(2).children(|ui| {
                if let Some(quote) = &quote {
                    for (label, cents) in [("最低在售", quote.lowest_sell), ("最高求购", quote.highest_buy)] {
                        ui.row().gap(6).children(|ui| {
                            ui.text(label).text_sm().muted();
                            ui.text(cents.map_or("无".to_owned(), |cents| price(cents, currency))).text_sm();
                            if let Some(get) = cents.and_then(fees::receive_from) {
                                ui.text(format_args!("到手 {}", price(get, currency))).text_sm().muted();
                            }
                        });
                    }
                }
                ui.row().gap(6).items_center().children(|ui| {
                    if loading {
                        ui.text("查询中…").text_sm().muted();
                    } else if !error.is_empty() {
                        let text =
                            if quote.is_some() { "刷新失败，显示的是旧价格" } else { "参考价没查到" };
                        ui.text(text).text_sm().text_color(warning).tooltip(&error);
                    } else if let Some((text, stale)) = &age {
                        let text = ui.text(format_args!("{text}{}", if *stale { " · 可能过时" } else { "" })).text_sm();
                        if *stale {
                            text.text_color(warning)
                        } else {
                            text.muted()
                        };
                    }
                    if ui.button("刷新盘口").small().link().disabled(loading || busy).clicked() {
                        act = Some(false);
                    }
                });
            });
            let actual = one.buyer_pays().filter(|actual| super::parse_price(&one.buyer) != Some(*actual));
            ui.column().gap(3).children(|ui| {
                ui.text("单件买家付").text_sm().muted();
                if ui.text_input(&mut one.buyer).placeholder("0.00").disabled(busy).w(96).changed() {
                    one.typed_buyer();
                }
                if let Some(actual) = actual {
                    let tip = "这个买家价按 Steam 的规则凑不出整数的到手价，买家实际付的会少 1 分";
                    ui.text(format_args!("实际付 {}", price(actual, currency))).text_sm().muted().tooltip(tip);
                }
            });
            ui.column().gap(3).children(|ui| {
                ui.text("单件到手").text_sm().muted();
                if ui.text_input(&mut one.receive).placeholder("0.00").disabled(busy).w(96).changed() {
                    one.typed_receive();
                }
            });
            ui.column().gap(4).children(|ui| {
                for (label, less) in [("= 最低在售", 0), ("最低在售 −0.01", 1)] {
                    let button = ui.button(label).small().outline().w(116).disabled(lowest.is_none() || busy);
                    if button.clicked()
                        && let Some(lowest) = lowest
                    {
                        one.set_buyer(lowest - less);
                    }
                }
            });
        });
        if !one.open {
            return;
        }
        let mine = one.buyer_pays();
        if let Some(quote) = &quote {
            if quote.has_book {
                let book = Book { quote, currency, side: Side::Sell, mine };
                if let Some(cents) = book.show(ui, &mut one.book).filter(|_| !busy) {
                    one.set_buyer(cents);
                }
            }
            for issue in &quote.issues {
                ui.text(issue).text_sm().text_color(warning);
            }
        } else {
            ui.text("参考价还没查到，查到后显示盘口").text_sm().muted();
        }
        let label = if one.chart { "收起走势" } else { "走势" };
        if ui.button(label).small().outline().clicked() {
            one.chart = !one.chart;
        }
        if one.chart {
            chart::show(ui, cx, tools.quotes, tools.range, (&seat.name, topic), mine);
        }
    });
    act
}
