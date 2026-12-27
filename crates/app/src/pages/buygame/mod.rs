//! 买游戏:选账号、按 subid 加游戏,用钱包余额买给账号自己;可以先试运行。右边是最近一次的逐账号结果。
//! 真实购买要先按各账号的区域查价、点确认;付款后没等到结果的账号核实之前不会再买。

use cpui::{Align, IconName, TableColumn, Ui};
use steam::checkout::{Package, Paid};
use store::{UnsurePayment, account_key};

use super::{Cx, icon_button};
use crate::core::Status;
use crate::core::buygame::{GameEvent, Progress, Region, State};
use crate::log::Level;
use crate::money;

/// 左边导航的宽度,含分隔线
const SIDEBAR: f32 = 209.0;
const THREADS: [(usize, &str); 10] =
    [(1, "1"), (2, "2"), (3, "3"), (4, "4"), (5, "5"), (6, "6"), (7, "7"), (8, "8"), (9, "9"), (10, "10")];
const CONFIRM: &str = "buy-games";
/// 确认框里一行最多列几个账号
const LISTED: usize = 6;
/// 表格最多显示几行,再多就滚动
const GAMES_SHOWN: usize = 7;
const ROWS_SHOWN: usize = 11;

/// 一个在线账号。
#[derive(Debug, Clone, PartialEq)]
struct Seat {
    key: String,
    name: String,
    currency: Option<i64>,
    balance: Option<f64>,
}

impl Seat {
    fn label(&self) -> String {
        match self.balance {
            Some(balance) => format!("{} · 余额 {}", self.name, money::format(balance, self.currency)),
            None => format!("{} · 余额未知", self.name),
        }
    }
}

struct Game {
    id: u32,
    /// `None` 是还在查
    found: Option<Result<Package, String>>,
}

impl Game {
    fn ready(&self) -> bool {
        matches!(self.found, Some(Ok(_)))
    }
}

struct Line {
    key: String,
    name: String,
    currency: Option<i64>,
    progress: Progress,
}

/// 最近一次购买。
struct Task {
    dry_run: bool,
    threads: usize,
    lines: Vec<Line>,
}

impl Task {
    fn count(&self, wanted: impl Fn(&State) -> bool) -> usize {
        self.lines.iter().filter(|line| wanted(&line.progress.state)).count()
    }

    fn done(&self) -> usize {
        self.count(|state| !matches!(state, State::Queued | State::Running))
    }

    fn running(&self) -> bool {
        self.done() < self.lines.len()
    }

    /// 成功、失败、待核实各几个。
    fn tally(&self) -> [usize; 3] {
        [
            self.count(|state| matches!(state, State::Bought | State::Verified)),
            self.count(|state| matches!(state, State::Failed(_))),
            self.count(|state| matches!(state, State::Unsure(_))),
        ]
    }

    fn summary(&self) -> String {
        let [good, bad, unsure] = self.tally();
        let kind = if self.dry_run { "试运行" } else { "真实购买" };
        let state = if self.running() { "进行中" } else { "已完成" };
        let mut text = format!(
            "{kind} · {state} · {} 线程 · {}/{} · 成功 {good} 失败 {bad}",
            self.threads,
            self.done(),
            self.lines.len()
        );
        if unsure > 0 {
            text.push_str(&format!(" 待核实 {unsure}"));
        }
        text
    }
}

/// 付款发出去了、没等到结果的一笔。
#[derive(Debug, Clone, PartialEq)]
struct Hold {
    key: String,
    name: String,
    transaction: String,
    reason: String,
    checking: bool,
}

/// 点了购买、等查完价和确认的。
struct Plan {
    run: u64,
    ids: Vec<u32>,
    games: Vec<String>,
    /// 没核实上次结果、这次不买的
    held: Vec<String>,
    /// 查好价之后能买的:账号名、同意的总价
    accounts: Vec<(String, Option<i64>)>,
    text: String,
}

pub struct BuyGamePage {
    /// 选中账号的键,按选的先后;价格按第一个的区域查
    selected: Vec<String>,
    typed: String,
    games: Vec<Game>,
    /// 价格是按哪个账号查的
    priced_for: String,
    threads: usize,
    dry_run: bool,
    /// 查价查到第几次了
    run: u64,
    plan: Option<Plan>,
    /// 价查好了,下一帧打开确认框
    ask: bool,
    problem: String,
    task: Option<Task>,
    holds: Vec<Hold>,
}

impl Default for BuyGamePage {
    fn default() -> Self {
        Self {
            selected: Vec::new(),
            typed: String::new(),
            games: Vec::new(),
            priced_for: String::new(),
            threads: 3,
            dry_run: false,
            run: 0,
            plan: None,
            ask: false,
            problem: String::new(),
            task: None,
            holds: Vec::new(),
        }
    }
}

fn seats(cx: &Cx<'_>) -> Vec<Seat> {
    let online = cx.data.rows.iter().filter(|row| *cx.status(&row.key) == Status::Online);
    online
        .map(|row| Seat { key: row.key.clone(), name: row.name.clone(), currency: row.currency, balance: row.balance })
        .collect()
}

/// 「123, 456 789」→ [123, 456, 789];逗号、空白都能分隔,不是正整数的丢掉。
fn parse_subids(text: &str) -> Vec<u32> {
    let parts = text.split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | '、'));
    parts.filter_map(|part| part.parse().ok()).filter(|id| *id > 0).collect()
}

/// 分 → 「$12.30」;不知道钱包币种时用商店给的代码。
fn price(cents: i64, currency: Option<i64>, iso: &str) -> String {
    match currency {
        Some(_) => money::format(cents as f64 / 100.0, currency),
        None => format!("{:.2} {iso}", cents as f64 / 100.0).trim_end().to_owned(),
    }
}

fn price_of(package: &Package, currency: Option<i64>) -> String {
    if package.price == 0 {
        return "免费 / 无价格".to_owned();
    }
    // 商店按别的币种卖时不能套钱包的符号
    let currency = currency.filter(|id| money::iso(*id) == package.currency);
    let text = price(package.price, currency, &package.currency);
    if package.discount > 0 { format!("{text} (-{}%)", package.discount) } else { text }
}

fn some_names(names: &[String]) -> String {
    let shown = names.iter().take(LISTED).map(String::as_str).collect::<Vec<_>>().join("、");
    if names.len() > LISTED { format!("{shown} 等 {} 个账号", names.len()) } else { shown }
}

/// 确认框里的话。
fn spell(plan: &Plan, prices: &[(Region, Result<i64, String>)]) -> String {
    let mut lines = vec![format!(
        "用 {} 个账号，每个账号买 {} 款游戏：{}。",
        plan.accounts.len(),
        plan.games.len(),
        plan.games.join("、")
    )];
    for (region, result) in prices {
        let names = some_names(&region.names);
        lines.push(match result {
            Ok(total) => format!("· 每个账号 {}：{names}", price(*total, Some(region.currency), "")),
            Err(error) => format!("· 不买：{names}（{error}）"),
        });
    }
    if !plan.held.is_empty() {
        lines.push(format!("· 不买：{}（上次付款的结果还没核实）", some_names(&plan.held)));
    }
    lines.push("用钱包余额真实扣款，不能撤销。最终价比上面高就不付款；有的地区会另外加税。".to_owned());
    lines.join("\n")
}

impl BuyGamePage {
    /// 读出上次关软件前没核实的付款。
    pub fn restore(&mut self, cx: &mut Cx<'_>) {
        let payments = match cx.core.unsure_payments() {
            Ok(payments) => payments,
            Err(error) => {
                cx.log.push(Level::Error, format!("买游戏：读不出待核实的付款：{error}"));
                return;
            }
        };
        for UnsurePayment { name, transaction, reason } in payments {
            let text = format!("{name}：交易 {transaction} 的付款结果还没核实（{reason}），先到「买游戏」核实");
            cx.log.push(Level::Warn, text);
            self.holds.push(Hold { key: account_key(&name), name, transaction, reason, checking: false });
        }
    }

    pub fn handle(&mut self, event: GameEvent, cx: &mut Cx<'_>) {
        match event {
            GameEvent::Found(viewer, id, result) => {
                if viewer == self.priced_for
                    && let Some(game) = self.games.iter_mut().find(|game| game.id == id)
                {
                    game.found = Some(result);
                }
            }
            GameEvent::Priced(run, prices) => self.priced(run, &prices),
            GameEvent::Progress(key, progress) => self.progress(&key, progress, cx),
            GameEvent::Checked(transaction, result) => self.checked(&transaction, result, cx),
        }
    }

    fn priced(&mut self, run: u64, prices: &[(Region, Result<i64, String>)]) {
        let Some(mut plan) = self.plan.take_if(|plan| plan.run == run) else { return };
        for (region, result) in prices {
            if let Ok(total) = result {
                plan.accounts.extend(region.names.iter().map(|name| (name.clone(), Some(*total))));
            }
        }
        if plan.accounts.is_empty() {
            let reasons = prices.iter().filter_map(|(region, result)| {
                Some(format!("{}：{}", some_names(&region.names), result.as_ref().err()?))
            });
            self.problem = reasons.collect::<Vec<_>>().join("\n");
            return;
        }
        plan.text = spell(&plan, prices);
        self.plan = Some(plan);
        self.ask = true;
    }

    fn progress(&mut self, key: &str, progress: Progress, cx: &mut Cx<'_>) {
        let Some(task) = &mut self.task else { return };
        let Some(line) = task.lines.iter_mut().find(|line| line.key == key) else { return };
        let name = line.name.clone();
        match &progress.state {
            State::Failed(reason) => cx.log.push(Level::Error, format!("{name}：没买成：{reason}")),
            State::Bought => cx.log.push(Level::Success, format!("{name}：买好了，交易号 {}", progress.transaction)),
            State::Unsure(reason) => {
                let transaction = progress.transaction.clone();
                let text = format!("{name}：付款已提交，没等到结果（{reason}），交易号 {transaction}，先别重复购买");
                cx.log.push(Level::Warn, text);
                let (key, reason) = (key.to_owned(), reason.clone());
                self.holds.push(Hold { key, name, transaction, reason, checking: false });
            }
            State::Queued | State::Running | State::Verified => {}
        }
        line.progress = progress;
        if task.running() {
            return;
        }
        let [good, bad, unsure] = task.tally();
        let mut text = if task.dry_run {
            format!("试运行完成：{good} 个账号验证通过，{bad} 个失败")
        } else {
            format!("购买完成：成功 {good}，失败 {bad}")
        };
        if unsure > 0 {
            text.push_str(&format!("，待核实 {unsure}"));
        }
        cx.log.push(if bad + unsure > 0 { Level::Warn } else { Level::Success }, text);
    }

    fn checked(&mut self, transaction: &str, result: Result<Paid, String>, cx: &mut Cx<'_>) {
        let Some(at) = self.holds.iter().position(|hold| hold.transaction == transaction) else { return };
        let hold = &mut self.holds[at];
        hold.checking = false;
        let state = match result {
            Ok(Paid::Done) => State::Bought,
            Ok(Paid::Failed(reason)) => State::Failed(reason),
            Ok(Paid::Unsure(reason)) | Err(reason) => {
                hold.reason = reason;
                return;
            }
        };
        let (level, text) = match &state {
            State::Failed(reason) => (Level::Error, format!("没买成：{reason}")),
            _ => (Level::Success, "买好了".to_owned()),
        };
        cx.log.push(level, format!("{}：核实了交易 {transaction}：{text}", hold.name));
        self.holds.remove(at);
        let lines = self.task.iter_mut().flat_map(|task| &mut task.lines);
        for line in lines.filter(|line| line.progress.transaction == transaction) {
            line.progress.state = state.clone();
        }
    }

    /// 换了第一个账号,区域可能不同,重新查价。
    fn reprice(&mut self, cx: &mut Cx<'_>, viewer: Option<&Seat>) {
        let key = viewer.map_or("", |seat| &seat.key);
        if key == self.priced_for {
            return;
        }
        key.clone_into(&mut self.priced_for);
        self.games.iter_mut().for_each(|game| game.found = None);
        if !self.games.is_empty() {
            let ids = self.games.iter().map(|game| game.id).collect();
            cx.core.find_games(viewer.map(|seat| seat.name.clone()), ids);
        }
    }

    fn add(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, viewer: Option<&Seat>) {
        let mut fresh = Vec::new();
        for id in parse_subids(&self.typed) {
            // 上次没查到的,再加一次就重新查
            match self.games.iter_mut().find(|game| game.id == id) {
                Some(game) if matches!(game.found, Some(Err(_))) => game.found = None,
                Some(_) => continue,
                None => self.games.push(Game { id, found: None }),
            }
            fresh.push(id);
        }
        if fresh.is_empty() {
            if !self.typed.trim().is_empty() {
                ui.toast("请输入有效的 subid（已添加的会跳过）").warning();
            }
            return;
        }
        self.typed.clear();
        cx.core.find_games(viewer.map(|seat| seat.name.clone()), fresh);
    }

    fn start(&mut self, cx: &mut Cx<'_>, picked: &[Seat]) {
        self.problem.clear();
        let ready: Vec<&Game> = self.games.iter().filter(|game| game.ready()).collect();
        let ids: Vec<u32> = ready.iter().map(|game| game.id).collect();
        if self.dry_run {
            let accounts = picked.iter().map(|seat| (seat.name.clone(), None)).collect();
            return self.run(cx, accounts, ids);
        }
        let games = ready.iter().filter_map(|game| Some(game.found.as_ref()?.as_ref().ok()?.name.clone())).collect();
        let is_held = |seat: &&Seat| self.holds.iter().any(|hold| hold.key == seat.key);
        let (held, free): (Vec<&Seat>, Vec<&Seat>) = picked.iter().partition(is_held);
        if free.is_empty() {
            "选中的账号上次付款的结果都还没核实，先在右边核实".clone_into(&mut self.problem);
            return;
        }
        self.run += 1;
        cx.core.price_games(self.run, free.iter().map(|seat| seat.name.clone()).collect(), ids.clone());
        let held = held.iter().map(|seat| seat.name.clone()).collect();
        self.plan = Some(Plan { run: self.run, ids, games, held, accounts: Vec::new(), text: String::new() });
    }

    fn run(&mut self, cx: &mut Cx<'_>, accounts: Vec<(String, Option<i64>)>, ids: Vec<u32>) {
        let dry_run = accounts.iter().all(|(_, approved)| approved.is_none());
        let line = |(name, _): &(String, Option<i64>)| {
            let key = account_key(name);
            let currency = cx.data.rows.iter().find(|row| row.key == key).and_then(|row| row.currency);
            Line { key, name: name.clone(), currency, progress: Progress::new(State::Queued) }
        };
        self.task = Some(Task { dry_run, threads: self.threads, lines: accounts.iter().map(line).collect() });
        let kind = if dry_run { "试运行" } else { "购买" };
        let text = format!("开始{kind}：{} 个账号 × {} 款游戏（{} 线程）", accounts.len(), ids.len(), self.threads);
        cx.log.push(Level::Info, text);
        cx.core.buy_games(accounts, ids, self.threads);
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let seats = seats(cx);
        self.selected.retain(|key| seats.iter().any(|seat| seat.key == *key));
        ui.scroll().fill().px(24).pt(24).pb(56).gap(14).children(|ui| {
            ui.column().w_fill().gap(4).children(|ui| {
                ui.title("买游戏");
                ui.row().gap(16).children(|ui| {
                    let counts = [
                        ("在线账户", seats.len()),
                        ("已选账户", self.selected.len()),
                        ("游戏", self.games.len()),
                        ("待核实", self.holds.len()),
                    ];
                    for (label, count) in counts {
                        ui.text(format_args!("{label}：{count}")).text_sm().muted();
                    }
                });
            });
            // 和网页版一样,窗口够宽才分左右两栏
            if ui.window_size().0 >= 1280.0 {
                // 两栏一样宽,不被里面的内容撑开
                let half = (ui.window_size().0 - SIDEBAR - 2.0 * 24.0 - 16.0) / 2.0;
                ui.row().w_fill().gap(16).items_start().children(|ui| {
                    ui.column().w(half).children(|ui| self.form(ui, cx, &seats));
                    ui.column().w(half).children(|ui| self.results(ui, cx));
                });
            } else {
                self.form(ui, cx, &seats);
                self.results(ui, cx);
            }
        });
        self.confirm(ui, cx);
    }

    fn form(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, seats: &[Seat]) {
        ui.card().p(16).gap(10).children(|ui| {
            ui.heading("购买配置");
            ui.text("购买账户（可多选；价格按第一个选的账号所在区域解析）").text_sm().muted();
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                let options: Vec<(String, String)> =
                    seats.iter().map(|seat| (seat.key.clone(), seat.label())).collect();
                let hint = if seats.is_empty() {
                    "暂无在线账户，先在账户页登录"
                } else {
                    "请选择在线账户"
                };
                let accounts = ui.multi_combobox(&mut self.selected, &options).placeholder(hint);
                accounts.disabled(seats.is_empty()).w_fill();
                if ui.button("全选").small().ghost().disabled(seats.is_empty()).clicked() {
                    self.selected = seats.iter().map(|seat| seat.key.clone()).collect();
                }
                if ui.button("清空选择").small().ghost().disabled(self.selected.is_empty()).clicked() {
                    self.selected.clear();
                }
            });
            let picked: Vec<Seat> =
                self.selected.iter().filter_map(|key| seats.iter().find(|seat| seat.key == *key)).cloned().collect();
            let viewer = picked.first();
            self.reprice(cx, viewer);

            ui.text("游戏 subid（packageid）").text_sm().muted();
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                let hint = "输入 subid 回车添加，可逗号分隔多个";
                let entered = ui.text_input(&mut self.typed).placeholder(hint).w_fill().response().submitted();
                if ui.button("添加").outline().clicked() || entered {
                    self.add(ui, cx, viewer);
                }
            });
            ui.text("subid（包 ID）可在 SteamDB / 商店页查到。").text_sm().muted();
            self.game_list(ui, viewer.and_then(|seat| seat.currency));
            self.actions(ui, cx, &picked);
        });
    }

    fn game_list(&mut self, ui: &mut Ui<'_>, currency: Option<i64>) {
        if self.games.is_empty() {
            ui.row().w_fill().py(20).justify_center().children(|ui| {
                ui.text("还没有添加游戏，输入 subid 添加").text_sm().muted();
            });
            return;
        }
        let columns = [
            TableColumn::new("游戏").w_fill(),
            TableColumn::new("subid").w(90),
            TableColumn::new("价格").w(170),
            TableColumn::new("").w(36),
        ];
        let danger = ui.theme().danger;
        let mut removed = None;
        let height = super::market::table_height(self.games.len().min(GAMES_SHOWN));
        ui.table(&columns, self.games.len()).row_height(40).h(height).show(|line, at| {
            let game = &self.games[at];
            match &game.found {
                Some(Ok(package)) => line.text(&package.name).truncate().tooltip(&package.name),
                _ => line.text(format_args!("subid {}", game.id)).truncate(),
            };
            line.text(game.id).muted();
            match &game.found {
                None => line.text("解析中…").muted(),
                Some(Ok(package)) => line.text(price_of(package, currency)).truncate(),
                Some(Err(error)) => line.text(error).text_color(danger).truncate().tooltip(error),
            };
            line.cell(|ui| {
                if icon_button(ui, IconName::Close, "移除", true) {
                    removed = Some(game.id);
                }
            });
        });
        if let Some(id) = removed {
            self.games.retain(|game| game.id != id);
        }
    }

    fn actions(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, picked: &[Seat]) {
        let pricing = self.plan.as_ref().is_some_and(|plan| plan.accounts.is_empty());
        let busy = pricing || self.task.as_ref().is_some_and(Task::running);
        let ready = !picked.is_empty() && self.games.iter().any(Game::ready);
        ui.row().w_fill().gap(12).items_center().children(|ui| {
            ui.spacer();
            ui.text("线程").text_sm().muted();
            ui.select(&mut self.threads, &THREADS).small().w(64).tooltip("同时购买的并发线程数（默认 3）");
            ui.checkbox(&mut self.dry_run, "试运行（只验证到最终价，不扣款）");
            let label = if self.dry_run { "试运行" } else { "购买" };
            if ui.button(label).primary().loading(busy).disabled(!ready).clicked() && !busy {
                self.start(cx, picked);
            }
        });
        if !self.problem.is_empty() && ui.alert(&self.problem).title("没有开始购买").danger().closable().closed()
        {
            self.problem.clear();
        }
    }

    fn results(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        ui.card().p(16).gap(10).children(|ui| {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.heading("购买结果");
                ui.spacer();
                let summary = self.task.as_ref().map_or_else(|| "未开始".to_owned(), Task::summary);
                ui.text(summary).text_sm().muted();
            });
            self.hold_list(ui, cx);
            let Some(task) = &self.task else {
                ui.row().w_fill().py(20).justify_center().children(|ui| {
                    ui.text("选择账户与游戏后点击「购买」").text_sm().muted();
                });
                return;
            };
            if task.dry_run {
                ui.alert("这是试运行结果：只验证到最终价，没有扣款。");
            }
            let columns = [
                TableColumn::new("#").w(24),
                TableColumn::new("账号").w(96),
                TableColumn::new("状态").w(66),
                TableColumn::new("花费").w(72).align(Align::End),
                TableColumn::new("详情").w_fill(),
            ];
            let height = super::market::table_height(task.lines.len().min(ROWS_SHOWN));
            ui.table(&columns, task.lines.len()).row_height(40).h(height).show(|row, at| {
                let line = &task.lines[at];
                let progress = &line.progress;
                row.text(at + 1).muted();
                row.text(&line.name).truncate();
                row.cell(|ui| {
                    match progress.state {
                        State::Queued => ui.badge("排队"),
                        State::Running => ui.badge("购买中").primary(),
                        State::Verified => ui.badge("验证通过").success(),
                        State::Bought => ui.badge("成功").success(),
                        State::Failed(_) => ui.badge("失败").danger(),
                        State::Unsure(_) => ui.badge("待核实").warning(),
                    };
                });
                // 没买成的没花钱
                let spent = progress.total.filter(|_| !matches!(progress.state, State::Failed(_)));
                row.text(spent.map_or("-".to_owned(), |total| price(total, line.currency, "")));
                let detail = match &progress.state {
                    State::Failed(reason) => reason.clone(),
                    State::Unsure(_) => format!("可能已扣款 · 交易号 {}", progress.transaction),
                    State::Verified => format!("已验证 · 交易号 {}", progress.transaction),
                    State::Bought => format!("交易号 {}", progress.transaction),
                    State::Queued | State::Running => String::new(),
                };
                row.text(&detail).truncate().tooltip(&detail);
            });
        });
    }

    /// 没等到结果的付款:核实之前这些账号不再买。
    fn hold_list(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        if self.holds.is_empty() {
            return;
        }
        let note = "付款已经提交，但没等到 Steam 的结果，可能已经扣款。核实之前这些账号不会再买。\
                    可以再查一次，或者到账户页看「消费记录」，看清楚后点「我已核实」。";
        ui.alert(note).title("先别重复购买").warning();
        let mut verified = None;
        for (at, hold) in self.holds.iter_mut().enumerate() {
            ui.key(at, |ui| {
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    let text = format!("{} · 交易号 {} · {}", hold.name, hold.transaction, hold.reason);
                    ui.text(&text).text_sm().truncate().w_fill().tooltip(&text);
                    if ui.button("再查一次").small().outline().loading(hold.checking).clicked() && !hold.checking {
                        hold.checking = true;
                        cx.core.check_purchase(hold.name.clone(), hold.transaction.clone());
                    }
                    if ui.button("我已核实").small().ghost().clicked() {
                        verified = Some(at);
                    }
                });
            });
        }
        if let Some(at) = verified {
            match cx.core.forget_payment(&self.holds[at].transaction) {
                Ok(()) => drop(self.holds.remove(at)),
                Err(error) => cx.failed(ui, format!("没存上：{error}")),
            }
        }
    }

    fn confirm(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        if std::mem::take(&mut self.ask) {
            ui.open_dialog(CONFIRM);
        }
        let Some(plan) = self.plan.as_ref().filter(|plan| !plan.accounts.is_empty()) else { return };
        let dialog = ui.alert_dialog(CONFIRM, "确认真实购买").description(&plan.text);
        if dialog.confirm("确认购买").cancel("取消").danger().confirmed()
            && let Some(plan) = self.plan.take()
        {
            self.run(cx, plan.accounts, plan.ids);
        }
    }
}

#[cfg(test)]
impl BuyGamePage {
    /// 编的账号、游戏和一次购买的结果。
    pub fn put_sample(&mut self, accounts: &[&str]) {
        self.selected = accounts.iter().map(|key| (*key).to_owned()).collect();
        self.priced_for = self.selected.first().cloned().unwrap_or_default();
        let game = |id, name: &str, price, discount| {
            let (name, currency) = (name.to_owned(), "USD".to_owned());
            Game { id, found: Some(Ok(Package { id, name, app: 1, price, currency, discount, available: true })) }
        };
        self.games = vec![
            game(54029, "优先状态升级", 1499, 0),
            game(469, "橙盒", 399, 80),
            Game { id: 303386, found: Some(Err("没有这个 subid，或者当前区域看不到".into())) },
            Game { id: 7, found: None },
        ];
    }

    pub fn put_results(&mut self, dry_run: bool) {
        let states = [
            State::Bought,
            State::Failed("余额不足：要 $18.98，钱包里有 $12.50".into()),
            State::Unsure("超时".into()),
            State::Verified,
            State::Queued,
        ];
        let line = |(at, state): (usize, State)| Line {
            key: format!("demo_user0{}", at + 1),
            name: format!("demo_user0{}", at + 1),
            currency: Some(1),
            progress: Progress { state, total: Some(1898), transaction: format!("900{at}") },
        };
        self.task = Some(Task { dry_run, threads: 3, lines: states.into_iter().enumerate().map(line).collect() });
    }

    pub fn put_hold(&mut self, key: &str) {
        let (key, name) = (key.to_owned(), key.to_owned());
        self.holds.push(Hold { key, name, transaction: "9002".into(), reason: "超时".into(), checking: false });
    }

    /// 假装点了购买,并且价查好了。
    pub fn put_price(&mut self, names: &[&str], total: i64) {
        let names = names.iter().map(|name| (*name).to_owned()).collect();
        self.run += 1;
        let games = vec!["优先状态升级".to_owned()];
        self.plan = Some(Plan {
            run: self.run,
            ids: vec![54029],
            games,
            held: Vec::new(),
            accounts: vec![],
            text: String::new(),
        });
        self.priced(self.run, &[(Region { country: "US".into(), currency: 1, names }, Ok(total))]);
    }

    /// 在买的账号数、待核实的笔数
    pub fn state(&self) -> (usize, usize) {
        (self.task.as_ref().map_or(0, |task| task.lines.len()), self.holds.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subids_are_split() {
        assert_eq!(parse_subids(" 10, 20，30\n40 abc -5 0 1.5"), [10, 20, 30, 40]);
        assert!(parse_subids("").is_empty());
    }

    #[test]
    fn prices_use_the_wallet_symbol_only_when_it_fits() {
        let package = Package { price: 499, currency: "USD".into(), discount: 20, ..Package::default() };
        assert_eq!(price_of(&package, Some(1)), "$4.99 (-20%)");
        assert_eq!(price_of(&package, Some(23)), "4.99 USD (-20%)");
        assert_eq!(price_of(&package, None), "4.99 USD (-20%)");
        assert_eq!(price_of(&Package::default(), Some(1)), "免费 / 无价格");
    }

    #[test]
    fn the_question_names_every_price() {
        let region = |country: &str, currency, names: &[&str]| Region {
            country: country.into(),
            currency,
            names: names.iter().map(|name| (*name).to_owned()).collect(),
        };
        let prices = [
            (region("US", 1, &["a", "c"]), Ok(1499)),
            (region("CN", 23, &["b"]), Ok(10300)),
            (region("AR", 1, &["d"]), Err("没有价格".to_owned())),
        ];
        let plan = Some(Plan {
            run: 1,
            ids: vec![54029],
            games: vec!["优先状态升级".into()],
            held: vec!["e".into()],
            accounts: Vec::new(),
            text: String::new(),
        });
        let mut page = BuyGamePage { plan, ..BuyGamePage::default() };
        page.priced(2, &prices);
        assert!(!page.ask, "不是这一次查的");
        page.priced(1, &prices);
        let plan = page.plan.as_ref().unwrap();
        let accounts = [("a".into(), Some(1499)), ("c".into(), Some(1499)), ("b".into(), Some(10300))];
        assert_eq!((page.ask, &plan.accounts[..]), (true, &accounts[..]));
        for part in ["用 3 个账号", "$14.99：a、c", "¥103.00：b", "不买：d（没有价格）", "不买：e"]
        {
            assert!(plan.text.contains(part), "{part}: {}", plan.text);
        }
    }

    #[test]
    fn nothing_is_asked_when_nobody_can_buy() {
        let mut page = BuyGamePage::default();
        let (games, held) = (Vec::new(), Vec::new());
        page.plan = Some(Plan { run: 1, ids: vec![1], games, held, accounts: Vec::new(), text: String::new() });
        let region = Region { country: "US".into(), currency: 1, names: vec!["a".into()] };
        page.priced(1, &[(region, Err("被限流了".into()))]);
        assert!(page.plan.is_none() && !page.ask);
        assert_eq!(page.problem, "a：被限流了");
    }
}
