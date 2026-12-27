//! 账户管理:名单、分组、登录、验证码、手机确认、代理设置。

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use chrono::{Local, TimeZone};
use cpui::{Align, CursorIcon, FileDialog, IconName, Sort, TableColumn, Ui};
use steam::confirm::Confirmation;
use steam::gc::Game;
use store::proxies::Binding;
use store::{ExportRow, NewAccount, account_key, accounts_to_csv, mafile, parse_accounts_csv, parse_accounts_text};

use super::{Cx, footer, natural, read_text, stat, to_ids, to_rows};
use crate::core::{Event, Gc, Row, Status, guard_code};
use crate::log::Level;
use crate::money;

const ALL: &str = "*";
const STATES: [(StateFilter, &str); 4] = [
    (StateFilter::All, "全部状态"),
    (StateFilter::Online, "在线"),
    (StateFilter::Offline, "不在线"),
    (StateFilter::Failed, "登录失败"),
];
const COLUMN_NAME: usize = 1;
const COLUMN_STATUS: usize = 2;
const GC_FILTERS: [(Option<bool>, &str); 3] =
    [(None, "全部 GC"), (Some(true), "GC 已连接"), (Some(false), "GC 未连接")];
/// GC 列(窗口太窄时没有)插在这里,余额在它后面第二列
const COLUMN_GC: usize = 3;
/// 窗口至少这么宽才有 GC 列;更窄时在“更多”菜单里
const ROOMY: f32 = 960.0;
const WIDE: f32 = 1160.0;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum StateFilter {
    #[default]
    All,
    Online,
    Offline,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Route {
    #[default]
    Pool,
    Direct,
    Bind,
}

/// 表格和菜单里点的操作,画完再做。
enum Act {
    LogIn(Vec<String>),
    LogOut(Vec<String>),
    EnterCode(String),
    Confirm(String),
    Gc(String, Option<Game>),
    Group(Vec<String>, String),
    Proxy(Vec<String>),
    Remove(Vec<String>),
    Copy(String, &'static str),
}

/// 手机确认窗口。
#[derive(Default)]
struct Confirming {
    name: String,
    loading: bool,
    busy: bool,
    list: Vec<Confirmation>,
    picked: BTreeSet<String>,
    error: String,
}

#[derive(Default)]
struct ProxyForm {
    names: Vec<String>,
    route: Route,
    proxies: BTreeSet<String>,
    groups: BTreeSet<String>,
    /// 几个账号平分选的代理,每个账号绑一个
    spread: bool,
}

pub struct AccountsPage {
    search: String,
    group: String,
    state: StateFilter,
    /// 只看 GC 连着的 / 没连的
    gc: Option<bool>,
    /// 上次画的时候有没有 GC 列
    gc_column: bool,
    sort: Option<Sort>,
    picked: BTreeSet<String>,
    import_text: String,
    import_error: String,
    new_group: String,
    renaming: Option<(String, String)>,
    code_for: String,
    code: String,
    removing: Vec<String>,
    old_home: Option<PathBuf>,
    confirming: Confirming,
    proxy_form: ProxyForm,
}

impl Default for AccountsPage {
    fn default() -> Self {
        Self {
            search: String::new(),
            group: ALL.to_owned(),
            state: StateFilter::All,
            gc: None,
            gc_column: true,
            sort: None,
            picked: BTreeSet::new(),
            import_text: String::new(),
            import_error: String::new(),
            new_group: String::new(),
            renaming: None,
            code_for: String::new(),
            code: String::new(),
            removing: Vec::new(),
            old_home: None,
            confirming: Confirming::default(),
            proxy_form: ProxyForm::default(),
        }
    }
}

/// 排序用:在线的在前。
fn rank(status: &Status) -> u8 {
    match status {
        Status::Online => 0,
        Status::Reconnecting => 1,
        Status::Connecting | Status::Queued => 2,
        Status::NeedCode => 3,
        Status::Failed(_) => 4,
        Status::Offline => 5,
    }
}

fn matches(row: &Row, status: &Status, search: &str, group: &str, state: StateFilter) -> bool {
    let found = search.is_empty() || row.key.contains(search) || row.steam_id.contains(search);
    let in_group = group == ALL || row.group_id == group;
    let in_state = match state {
        StateFilter::All => true,
        StateFilter::Online => *status == Status::Online,
        StateFilter::Offline => *status != Status::Online,
        StateFilter::Failed => matches!(status, Status::Failed(_) | Status::NeedCode),
    };
    found && in_group && in_state
}

impl AccountsPage {
    /// 后台送来的手机确认结果。
    pub fn handle(&mut self, event: Event, cx: &mut Cx<'_>) {
        match event {
            Event::Confirmations(key, result) if key == account_key(&self.confirming.name) => {
                self.confirming.loading = false;
                match result {
                    Ok(list) => {
                        self.confirming.error.clear();
                        self.confirming.picked.retain(|id| list.iter().any(|item| item.id == *id));
                        self.confirming.list = list;
                    }
                    Err(error) => self.confirming.error = error,
                }
            }
            Event::Responded(key, result) => {
                let shown = key == account_key(&self.confirming.name);
                if shown {
                    self.confirming.busy = false;
                }
                match result {
                    Ok(text) => {
                        if shown {
                            self.confirming.error.clear();
                        }
                        cx.log.push(Level::Success, text);
                    }
                    Err(error) => {
                        cx.log.push(Level::Error, format!("{key}：{error}"));
                        if shown {
                            self.confirming.error = error;
                        }
                    }
                }
            }
            _ => {}
        }
    }

    #[cfg(test)]
    pub fn picked(&self) -> Vec<&str> {
        self.picked.iter().map(String::as_str).collect()
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        self.picked.retain(|key| cx.data.rows.iter().any(|row| row.key == *key));
        if self.group != ALL && !self.group.is_empty() && !cx.data.groups.iter().any(|group| group.id == self.group) {
            ALL.clone_into(&mut self.group);
        }
        let mut act = None;
        ui.column().fill().p(24).gap(14).children(|ui| {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.title("账户管理");
                ui.spacer();
                self.toolbar(ui, cx);
            });
            if cx.data.rows.is_empty() {
                self.welcome(ui);
                return;
            }
            self.stats(ui, cx);
            self.filters(ui, cx, &mut act);
            self.table(ui, cx, &mut act);
            footer(ui, "点一行选中，Ctrl 或 Shift 加点击多选，Ctrl+A 全选");
        });
        self.files(ui, cx);
        self.dialogs(ui, cx);
        if let Some(act) = act {
            self.act(ui, cx, act);
        }
    }

    fn welcome(&mut self, ui: &mut Ui<'_>) {
        ui.empty("还没有账号")
            .icon(IconName::Users)
            .description("导入「账号----密码」、CSV 或 maFile，也可以把网页版里的账号复制过来。")
            .children(|ui| {
                ui.row().gap(8).children(|ui| {
                    if ui.button("导入账号").icon(IconName::UserPlus).primary().clicked() {
                        ui.open_dialog("import");
                    }
                    if ui.button("从网页版复制").icon(IconName::Copy).outline().clicked() {
                        ui.open_dialog("copy-old");
                    }
                });
            });
    }

    fn toolbar(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        if ui.button("分组").icon(IconName::Folder).outline().clicked() {
            ui.open_dialog("groups");
        }
        if !cx.data.rows.is_empty() && ui.button("导出 CSV").icon(IconName::Download).outline().clicked() {
            let name = format!("steam-accounts-{}.csv", Local::now().format("%Y%m%d-%H%M"));
            ui.show_file_dialog("export", FileDialog::save_file().file_name(name).filter("CSV", &["csv"]));
        }
        let menu = ui.button("导入").icon(IconName::Upload).icon_end(IconName::ChevronDown).primary().response();
        ui.dropdown_menu(&menu).children(|ui| {
            if ui.menu_item("账号----密码").icon(IconName::UserPlus).clicked() {
                ui.open_dialog("import");
            }
            if ui.menu_item("CSV 文件…").icon(IconName::File).clicked() {
                ui.show_file_dialog("csv", FileDialog::open_file().title("选 CSV 文件").filter("CSV", &["csv"]));
            }
            if ui.menu_item("maFile…").icon(IconName::ShieldCheck).clicked() {
                let dialog = FileDialog::open_files().title("选 maFile，可以多选");
                ui.show_file_dialog("mafiles", dialog.filter("maFile", &["maFile", "json"]));
            }
        });
    }

    fn stats(&self, ui: &mut Ui<'_>, cx: &Cx<'_>) {
        let rows = &cx.data.rows;
        let online = rows.iter().filter(|row| *cx.status(&row.key) == Status::Online).count();
        let connected = rows.iter().filter(|row| matches!(cx.gc(&row.key), Gc::On(_))).count();
        let guarded = rows.iter().filter(|row| !row.shared_secret.is_empty()).count();
        let ungrouped = rows.iter().filter(|row| row.group_id.is_empty()).count();
        let mut totals: Vec<(Option<i64>, f64)> = Vec::new();
        for row in rows {
            let Some(balance) = row.balance.filter(|balance| *balance > 0.0) else { continue };
            match totals.iter_mut().find(|(currency, _)| *currency == row.currency) {
                Some((_, total)) => *total += balance,
                None => totals.push((row.currency, balance)),
            }
        }
        ui.flow().w_fill().gap(8).children(|ui| {
            stat(ui, "账号", rows.len());
            stat(ui, "在线", online);
            stat(ui, "GC 已连接", connected);
            stat(ui, "有令牌", guarded);
            stat(ui, "未分组", ungrouped);
            for (currency, total) in totals {
                let iso = currency.map_or("", money::iso);
                stat(ui, &format!("余额 {iso}"), money::format(total, currency));
            }
        });
    }

    fn filters(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>, act: &mut Option<Act>) {
        let mut groups = vec![(ALL.to_owned(), "全部分组".to_owned()), (String::new(), "未分组".to_owned())];
        groups.extend(cx.data.groups.iter().map(|group| (group.id.clone(), group.name.clone())));
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text_input(&mut self.search).placeholder("搜索账号或 SteamID").icon(IconName::Search).clearable().w(200);
            ui.select(&mut self.group, &groups).w(130);
            ui.select(&mut self.state, &STATES).w(110);
            ui.select(&mut self.gc, &GC_FILTERS).w(120);
            ui.spacer();
            if self.picked.is_empty() {
                return;
            }
            let names: Vec<String> =
                cx.data.rows.iter().filter(|row| self.picked.contains(&row.key)).map(|row| row.name.clone()).collect();
            ui.text(format_args!("已选 {}", names.len())).muted();
            if ui.button("登录").icon(IconName::LogIn).small().outline().clicked() {
                *act = Some(Act::LogIn(names.clone()));
            }
            if ui.button("登出").icon(IconName::LogOut).small().outline().clicked() {
                *act = Some(Act::LogOut(names.clone()));
            }
            let menu = ui.button("更多").icon_end(IconName::ChevronDown).small().outline().response();
            ui.dropdown_menu(&menu).children(|ui| account_menu(ui, cx, &names, act));
        });
    }

    fn table(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>, act: &mut Option<Act>) {
        let search = self.search.trim().to_lowercase();
        let mut rows: Vec<&Row> = cx
            .data
            .rows
            .iter()
            .filter(|row| matches(row, cx.status(&row.key), &search, &self.group, self.state))
            .filter(|row| self.gc.is_none_or(|on| on == matches!(cx.gc(&row.key), Gc::On(_))))
            .collect();
        let width = ui.window_size().0;
        let gc_column = width >= ROOMY;
        let balance_at = COLUMN_GC + 1 + usize::from(gc_column);
        if gc_column != self.gc_column {
            // 多一列少一列之后,按余额排的还是按余额排
            self.gc_column = gc_column;
            if let Some(sort) = self.sort.as_mut().filter(|sort| sort.column > COLUMN_GC) {
                sort.column = balance_at;
            }
        }
        if let Some(sort) = self.sort {
            rows.sort_by(|a, b| match sort.column {
                COLUMN_NAME => sort.order(natural(&a.key, &b.key)),
                COLUMN_STATUS => sort.order(rank(cx.status(&a.key)).cmp(&rank(cx.status(&b.key)))),
                // 没有余额的总在最后
                at if at == balance_at => match (a.balance, b.balance) {
                    (Some(x), Some(y)) => sort.order(x.total_cmp(&y)),
                    (x, y) => y.is_some().cmp(&x.is_some()),
                },
                _ => Ordering::Equal,
            });
        }
        if rows.is_empty() {
            ui.empty("没有符合条件的账号").icon(IconName::Search).children(|_| {});
            return;
        }
        let ids: Vec<&str> = rows.iter().map(|row| row.key.as_str()).collect();
        let mut selected = to_rows(&self.picked, &ids);
        // 窗口窄时不显示分组和代理,把地方留给账号名
        let wide = width >= WIDE;
        let mut columns = vec![
            TableColumn::new("#").w(30).align(Align::End),
            TableColumn::new("账号").w_fill().sortable(),
            TableColumn::new("状态").w(78).sortable(),
            TableColumn::new("验证码").w(92),
            TableColumn::new("余额").w(96).align(Align::End).sortable(),
            TableColumn::new("").w(128).align(Align::End),
        ];
        if wide {
            columns.insert(5, TableColumn::new("代理").w(104));
            columns.insert(5, TableColumn::new("分组").w(72));
        }
        if gc_column {
            columns.insert(COLUMN_GC, TableColumn::new("GC").w(66));
        }
        let slots = cx.core.slots();
        let mut codes_shown = false;
        let table = ui.table(&columns, rows.len()).row_height(40).h_fill().selection(&mut selected);
        let changed = table
            .sort(&mut self.sort)
            .show(|line, index| {
                let row = rows[index];
                let status = cx.status(&row.key);
                line.text(index + 1).muted();
                line.text(&row.name).truncate();
                line.cell(|ui| status_badge(ui, status));
                if gc_column {
                    line.cell(|ui| gc_cell(ui, cx, row, act));
                }
                line.cell(|ui| {
                    let Some((code, left)) = guard_code(&row.shared_secret) else {
                        ui.text("—").muted();
                        return;
                    };
                    codes_shown = true;
                    ui.row().gap(4).items_center().children(|ui| {
                        if ui.button(&code).small().ghost().tooltip("点一下复制").clicked() {
                            *act = Some(Act::Copy(code, "验证码已复制"));
                        }
                        let theme = ui.theme();
                        let color = if left <= 5 { theme.danger } else { theme.muted_foreground };
                        ui.text(format_args!("{left}s")).text_sm().text_color(color);
                    });
                });
                match row.balance {
                    Some(balance) => line.text(money::format(balance, row.currency)),
                    None => line.text("—").muted(),
                };
                if !wide {
                    line.cell(|ui| row_buttons(ui, cx, row, status, act));
                    return;
                }
                line.text(cx.group_name(&row.group_id)).muted().truncate();
                let binding = match cx.data.proxies.accounts.get(&row.key) {
                    Some(Binding::Direct) => "直连".to_owned(),
                    Some(Binding::Bind { proxy_ids, group_ids }) => match (&proxy_ids[..], &group_ids[..]) {
                        ([one], []) => {
                            cx.data.proxies.find(one).map(store::proxies::Proxy::address).unwrap_or_default()
                        }
                        _ => format!("绑定 {} 个 / {} 组", proxy_ids.len(), group_ids.len()),
                    },
                    None => match slots.get(&row.key).and_then(|slot| cx.data.proxies.find(&slot.proxy_id)) {
                        Some(proxy) => format!("池 {}", proxy.address()),
                        None => "自动".to_owned(),
                    },
                };
                line.text(binding).muted().truncate();
                line.cell(|ui| row_buttons(ui, cx, row, status, act));
            })
            .response()
            .changed();
        if changed {
            // 被筛掉的选中项也清掉:批量操作只对看得见的生效
            self.picked = to_ids(&selected, &ids);
        } else {
            self.picked.retain(|key| ids.contains(&key.as_str()));
        }
        if codes_shown {
            ui.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn act(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, act: Act) {
        match act {
            Act::LogIn(names) => cx.core.log_in(names),
            Act::LogOut(names) => names.iter().for_each(|name| cx.core.log_out(name)),
            Act::Gc(name, game) => cx.core.connect_gc(&name, game),
            Act::EnterCode(name) => {
                self.code_for = name;
                self.code.clear();
                ui.open_dialog("code");
            }
            Act::Confirm(name) => {
                cx.core.load_confirmations(name.clone());
                self.confirming = Confirming { name, loading: true, ..Confirming::default() };
                ui.open_dialog("confirmations");
            }
            Act::Group(names, group) => {
                if cx.change(ui, |store| store.assign_group(&names, &group)).is_some() {
                    ui.toast(format_args!("已移动 {} 个账号", names.len())).success();
                }
            }
            Act::Proxy(names) => {
                self.proxy_form = ProxyForm::of(cx, names);
                ui.open_dialog("account-proxy");
            }
            Act::Remove(names) => {
                self.removing = names;
                ui.open_dialog("remove-accounts");
            }
            Act::Copy(text, done) => {
                ui.copy_text(&text);
                ui.toast(done).success();
            }
        }
    }

    fn files(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        if let Some(paths) = ui.file_dialog_result("csv").map(<[PathBuf]>::to_vec) {
            for path in &paths {
                let parsed =
                    read_text(path).and_then(|text| parse_accounts_csv(&text).map_err(|error| error.to_string()));
                match parsed {
                    Ok(items) => self.import(ui, cx, &items, "csv"),
                    Err(error) => cx.failed(ui, error),
                }
            }
        }
        if let Some(paths) = ui.file_dialog_result("mafiles").map(<[PathBuf]>::to_vec) {
            import_mafiles(ui, cx, &paths);
        }
        if let Some([path]) = ui.file_dialog_result("export").map(<[PathBuf]>::to_vec).as_deref() {
            let rows: Vec<ExportRow> = cx.data.rows.iter().map(|row| export_row(cx, row)).collect();
            match std::fs::write(path, accounts_to_csv(&rows)) {
                Ok(()) => cx.done(ui, format!("已导出 {} 个账号（不含密码和密钥）", rows.len())),
                Err(error) => cx.failed(ui, format!("导出失败：{error}")),
            }
        }
        if let Some([path]) = ui.file_dialog_result("old-home").map(<[PathBuf]>::to_vec).as_deref() {
            self.old_home = Some(path.clone());
        }
        if let Some(home) = self.old_home.take()
            && let Some(count) = cx.change(ui, |store| store.copy_from_old(&home))
        {
            cx.done(ui, format!("已从网页版复制 {count} 个账号，网页版的文件没有改动"));
        }
    }

    fn import(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, items: &[NewAccount], source: &str) {
        if let Some((added, updated)) = cx.change(ui, |store| store.import_accounts(items, source)) {
            cx.done(ui, format!("导入完成：新增 {added} 个，更新 {updated} 个"));
        }
    }

    fn dialogs(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        self.import_dialog(ui, cx);
        self.copy_dialog(ui);
        self.groups_dialog(ui, cx);
        self.code_dialog(ui, cx);
        self.confirm_dialog(ui, cx);
        self.proxy_dialog(ui, cx);
        let removed = ui
            .alert_dialog("remove-accounts", format_args!("删除 {} 个账号？", self.removing.len()))
            .description("密码、maFile 和登录状态会一起从这个软件里删掉，不能恢复。没有备份的 maFile 请先备份。")
            .confirm("删除")
            .cancel("取消")
            .danger()
            .confirmed();
        if removed {
            let names = std::mem::take(&mut self.removing);
            names.iter().for_each(|name| cx.core.log_out(name));
            if cx.change(ui, |store| store.remove_accounts(&names)).is_some() {
                cx.done(ui, format!("已删除 {} 个账号", names.len()));
            }
        }
    }

    fn import_dialog(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let mut items = None;
        ui.dialog("import").title("导入账号").children(|ui| {
            ui.text("每行一个「账号----密码」，# 开头的行跳过。已经有的账号只更新密码。").muted();
            let input = ui.text_input(&mut self.import_text).multiline(8).max_rows(12).mono();
            input.placeholder("账号----密码").w(460).autofocus();
            if !self.import_error.is_empty() {
                ui.alert(&self.import_error).danger();
            }
            ui.row().w_fill().gap(8).children(|ui| {
                ui.spacer();
                if ui.button("取消").outline().clicked() {
                    ui.close_dialog("import");
                }
                if ui.button("导入").primary().clicked() {
                    match parse_accounts_text(&self.import_text) {
                        Ok(parsed) => {
                            items = Some(parsed);
                            ui.close_dialog("import");
                        }
                        Err(error) => self.import_error = error.to_string(),
                    }
                }
            });
        });
        if let Some(items) = items {
            self.import(ui, cx, &items, "text");
        }
        if !ui.is_dialog_open("import") {
            // 密码不留在内存里
            self.import_text = String::new();
            self.import_error.clear();
        }
    }

    fn copy_dialog(&mut self, ui: &mut Ui<'_>) {
        ui.dialog("copy-old").title("从网页版复制").children(|ui| {
            ui.column().w(440).gap(8).children(|ui| {
                ui.text("会复制账号、分组、maFile、登录状态和代理设置。只读取网页版的文件，不会改动它们。");
                ui.text("请选网页版所在的文件夹，也就是里面有 data 和 secrets 的那个。");
                ui.alert("同一个账号不要在网页版和这里同时登录，Steam 可能会把其中一边顶下线。").warning();
            });
            ui.row().w_fill().gap(8).children(|ui| {
                ui.spacer();
                if ui.button("取消").outline().clicked() {
                    ui.close_dialog("copy-old");
                }
                if ui.button("选文件夹…").primary().clicked() {
                    ui.show_file_dialog("old-home", FileDialog::open_folder().title("选网页版所在的文件夹"));
                    ui.close_dialog("copy-old");
                }
            });
        });
    }

    fn groups_dialog(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        enum Edit {
            Create,
            Rename(String, String),
            Move(String, bool),
            Remove(String),
        }
        let mut edit = None;
        ui.dialog("groups").title("账户分组").children(|ui| {
            ui.row().w(420).gap(8).children(|ui| {
                let input = ui.text_input(&mut self.new_group).placeholder("新分组的名字").w_fill().submitted();
                if (ui.button("添加").icon(IconName::Plus).primary().clicked() || input)
                    && !self.new_group.trim().is_empty()
                {
                    edit = Some(Edit::Create);
                }
            });
            if cx.data.groups.is_empty() {
                ui.text("还没有分组").muted();
                return;
            }
            let last = cx.data.groups.len() - 1;
            ui.scroll().w_fill().max_h(340).gap(4).children(|ui| {
                for (at, group) in cx.data.groups.iter().enumerate() {
                    let count = cx.data.rows.iter().filter(|row| row.group_id == group.id).count();
                    ui.row().w_fill().gap(4).items_center().children(|ui| {
                        if let Some((id, name)) = &mut self.renaming
                            && *id == group.id
                        {
                            let submitted = ui.text_input(name).small().w_fill().autofocus().submitted();
                            if ui.button("保存").small().primary().clicked() || submitted {
                                edit = Some(Edit::Rename(id.clone(), name.clone()));
                            }
                            return;
                        }
                        ui.text(&group.name).truncate();
                        ui.text(format_args!("{count} 个")).text_sm().muted();
                        ui.spacer();
                        if icon_button(ui, IconName::ChevronUp, "上移", at > 0) {
                            edit = Some(Edit::Move(group.id.clone(), true));
                        }
                        if icon_button(ui, IconName::ChevronDown, "下移", at < last) {
                            edit = Some(Edit::Move(group.id.clone(), false));
                        }
                        if icon_button(ui, IconName::Edit, "改名", true) {
                            self.renaming = Some((group.id.clone(), group.name.clone()));
                        }
                        if icon_button(ui, IconName::Trash, "删除分组（账号保留）", true) {
                            edit = Some(Edit::Remove(group.id.clone()));
                        }
                    });
                }
            });
        });
        match edit {
            Some(Edit::Create) => {
                if cx.change(ui, |store| store.create_group(&self.new_group)).is_some() {
                    self.new_group.clear();
                }
            }
            Some(Edit::Rename(id, name)) => {
                if cx.change(ui, |store| store.rename_group(&id, &name)).is_some() {
                    self.renaming = None;
                }
            }
            Some(Edit::Move(id, up)) => {
                cx.change(ui, |store| store.move_group(&id, up));
            }
            Some(Edit::Remove(id)) => {
                cx.change(ui, |store| store.remove_group(&id));
            }
            None => {}
        }
        if !ui.is_dialog_open("groups") {
            self.renaming = None;
        }
    }

    fn code_dialog(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        ui.dialog("code").title("输入验证码").children(|ui| {
            ui.text(format_args!("{}：手机令牌或邮箱里的 5 位验证码", self.code_for)).muted();
            let submitted = ui.text_input(&mut self.code).max_length(8).mono().w(280).autofocus().submitted();
            ui.row().w_fill().gap(8).children(|ui| {
                ui.spacer();
                let ready = !self.code.trim().is_empty();
                if (ui.button("登录").primary().disabled(!ready).clicked() || submitted) && ready {
                    cx.core.log_in_with_code(self.code_for.clone(), self.code.trim().to_uppercase());
                    ui.close_dialog("code");
                }
            });
        });
    }

    fn confirm_dialog(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let state = &mut self.confirming;
        let mut answer = None;
        ui.dialog("confirmations").title(format_args!("手机确认：{}", state.name)).children(|ui| {
            let idle = !state.loading && !state.busy;
            ui.row().w(464).gap(8).items_center().children(|ui| {
                let all = !state.list.is_empty() && state.picked.len() == state.list.len();
                let mut check = all;
                if ui.checkbox(&mut check, "全选").disabled(state.list.is_empty() || !idle).changed() {
                    state.picked =
                        if check { state.list.iter().map(|item| item.id.clone()).collect() } else { BTreeSet::new() };
                }
                ui.spacer();
                if ui.button("刷新").icon(IconName::Refresh).small().outline().loading(state.loading).clicked() && idle
                {
                    state.loading = true;
                    cx.core.load_confirmations(state.name.clone());
                }
            });
            if !state.error.is_empty() {
                ui.alert(&state.error).danger();
            }
            if state.list.is_empty() {
                ui.text(if state.loading { "正在读取…" } else { "没有待确认的内容" }).muted();
            }
            ui.scroll().w_fill().max_h(380).gap(6).children(|ui| {
                for item in &state.list {
                    confirmation(ui, item, &mut state.picked, idle);
                }
            });
            ui.row().w_fill().gap(8).children(|ui| {
                ui.spacer();
                let ready = idle && !state.picked.is_empty();
                let count = state.picked.len();
                if ui.button(format_args!("拒绝所选（{count}）")).outline().disabled(!ready).clicked() {
                    answer = Some(false);
                }
                if ui
                    .button(format_args!("确认所选（{count}）"))
                    .primary()
                    .disabled(!ready)
                    .loading(state.busy)
                    .clicked()
                {
                    answer = Some(true);
                }
            });
        });
        if let Some(accept) = answer.filter(|_| !state.busy) {
            state.busy = true;
            cx.core.respond(state.name.clone(), state.picked.iter().cloned().collect(), accept);
        }
    }

    fn proxy_dialog(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let form = &mut self.proxy_form;
        let mut save = false;
        let title = match &form.names[..] {
            [one] => format!("代理设置：{one}"),
            many => format!("代理设置：{} 个账号", many.len()),
        };
        ui.dialog("account-proxy").title(title).children(|ui| {
            ui.segmented(&mut form.route).children(|routes| {
                routes.item(Route::Pool, "自动（代理池）");
                routes.item(Route::Direct, "直连");
                routes.item(Route::Bind, "指定代理");
            });
            let hint = match form.route {
                Route::Pool => "账户分组关联了代理组就用那些，否则从没被单独绑定的代理里自动分。没有代理时直连。",
                Route::Direct => "这些账号不走代理。",
                Route::Bind => "选代理或代理组。选的全停用时会拒绝登录，不会改成直连。",
            };
            ui.column().w(440).children(|ui| {
                ui.text(hint).muted();
            });
            if form.route == Route::Bind {
                if cx.data.proxies.proxies.is_empty() {
                    ui.alert("还没有代理，请先到代理管理添加。").warning();
                }
                ui.scroll().w_fill().max_h(300).gap(6).children(|ui| {
                    for group in &cx.data.proxies.groups {
                        tick(ui, &mut form.groups, &group.id, &format!("代理组 {}", group.name));
                    }
                    for proxy in &cx.data.proxies.proxies {
                        let off = if proxy.enabled { "" } else { "（已停用）" };
                        tick(ui, &mut form.proxies, &proxy.id, &format!("{}{off}", proxy.address()));
                    }
                });
                if form.names.len() > 1 && form.proxies.len() > 1 {
                    ui.checkbox(&mut form.spread, "把选的代理平均分给这些账号，每个账号只绑一个");
                }
            }
            ui.row().w_fill().gap(8).children(|ui| {
                ui.spacer();
                if ui.button("取消").outline().clicked() {
                    ui.close_dialog("account-proxy");
                }
                let ready = form.route != Route::Bind || !form.proxies.is_empty() || !form.groups.is_empty();
                save = ui.button("保存").primary().disabled(!ready).clicked();
            });
        });
        if save {
            let saved = cx.change_proxies(ui, |config| {
                let proxy_ids: Vec<String> = form.proxies.iter().cloned().collect();
                let binding = match form.route {
                    Route::Pool => None,
                    Route::Direct => Some(Binding::Direct),
                    Route::Bind if form.spread && form.names.len() > 1 && proxy_ids.len() > 1 => {
                        return config.distribute(&form.names, &proxy_ids);
                    }
                    Route::Bind => Some(Binding::Bind { proxy_ids, group_ids: form.groups.iter().cloned().collect() }),
                };
                config.bind(&form.names, binding.as_ref());
                Ok(())
            });
            if saved.is_some() {
                ui.close_dialog("account-proxy");
                cx.done(ui, "代理设置已保存，在线的账号下次连接时生效");
            }
        }
    }
}

impl ProxyForm {
    /// 只选了一个账号时显示它现在的设置。
    fn of(cx: &Cx<'_>, names: Vec<String>) -> Self {
        let mut form = Self::default();
        if let [name] = &names[..] {
            match cx.data.proxies.accounts.get(&account_key(name)) {
                Some(Binding::Direct) => form.route = Route::Direct,
                Some(Binding::Bind { proxy_ids, group_ids }) => {
                    form.route = Route::Bind;
                    form.proxies = proxy_ids.iter().cloned().collect();
                    form.groups = group_ids.iter().cloned().collect();
                }
                None => {}
            }
        }
        form.names = names;
        form
    }
}

/// 一个勾选项,勾上的 id 记在 `picked`。
pub fn tick(ui: &mut Ui<'_>, picked: &mut BTreeSet<String>, id: &str, label: &str) {
    let mut on = picked.contains(id);
    if ui.checkbox(&mut on, label).changed() {
        if on {
            picked.insert(id.to_owned());
        } else {
            picked.remove(id);
        }
    }
}

pub fn icon_button(ui: &mut Ui<'_>, icon: IconName, label: &str, enabled: bool) -> bool {
    ui.button(label).icon(icon).icon_only().small().ghost().tooltip(label).disabled(!enabled).clicked()
}

fn status_badge(ui: &mut Ui<'_>, status: &Status) {
    let badge = ui.badge(status.label());
    match status {
        Status::Online => drop(badge.success()),
        Status::Offline => drop(badge),
        Status::NeedCode | Status::Reconnecting => drop(badge.warning()),
        Status::Queued | Status::Connecting => drop(badge.primary()),
        Status::Failed(reason) => drop(badge.danger().tooltip(reason)),
    }
}

/// GC 列:没连时点了选游戏,连着时点了断开。
fn gc_cell(ui: &mut Ui<'_>, cx: &Cx<'_>, row: &Row, act: &mut Option<Act>) {
    if *cx.status(&row.key) != Status::Online {
        ui.text("—").muted().tooltip("登录成功后才能连接 GC");
        return;
    }
    let button = match cx.gc(&row.key) {
        Gc::Off => {
            let button = ui.button("连接").small().outline();
            button.tooltip("连接 CS2 / TF2 游戏服务器（GC），内购、库存、终端机要用").response()
        }
        Gc::Connecting(game) => {
            let button = ui.button("连接中").small().ghost();
            button.tooltip(format_args!("正在连接 {} GC，点一下可以取消", game.label())).response()
        }
        Gc::On(game) => {
            let tip = format!("已连接 {} GC，点一下可以断开", game.label());
            let frame = ui.row().rounded_md().hover(|style| style.opacity(0.75));
            let (_, response) = frame.children_with_response(|ui| {
                ui.badge(game.label()).success();
            });
            if response.hovered() {
                ui.set_cursor(CursorIcon::Pointer);
            }
            ui.tooltip(&response, tip);
            response
        }
    };
    ui.dropdown_menu(&button).children(|ui| gc_menu(ui, cx, row, act));
}

fn gc_menu(ui: &mut Ui<'_>, cx: &Cx<'_>, row: &Row, act: &mut Option<Act>) {
    let mut item = |label: String, icon: IconName, game: Option<Game>| {
        if ui.menu_item(label).icon(icon).clicked() {
            *act = Some(Act::Gc(row.name.clone(), game));
        }
    };
    match cx.gc(&row.key) {
        Gc::Off => {
            item("连接 CS2 GC".to_owned(), IconName::Plug, Some(Game::Cs2));
            item("连接 TF2 GC".to_owned(), IconName::Plug, Some(Game::Tf2));
        }
        Gc::Connecting(game) => item(format!("取消连接 {} GC", game.label()), IconName::Close, None),
        Gc::On(game) => item(format!("断开 {} GC", game.label()), IconName::Close, None),
    }
}

fn row_buttons(ui: &mut Ui<'_>, cx: &Cx<'_>, row: &Row, status: &Status, act: &mut Option<Act>) {
    ui.row().gap(0).items_center().children(|ui| {
        if *status == Status::NeedCode {
            if ui.button("填验证码").small().primary().clicked() {
                *act = Some(Act::EnterCode(row.name.clone()));
            }
        } else if status.is_active() {
            if ui.button("登出").small().ghost().clicked() {
                *act = Some(Act::LogOut(vec![row.name.clone()]));
            }
        } else if ui.button("登录").small().outline().clicked() {
            *act = Some(Act::LogIn(vec![row.name.clone()]));
        }
        if row.can_confirm && ui.button("确认").small().ghost().tooltip("手机确认").clicked() {
            *act = Some(Act::Confirm(row.name.clone()));
        }
        let more = ui.button("更多").icon(IconName::More).icon_only().small().ghost().tooltip("更多").response();
        ui.dropdown_menu(&more).children(|ui| {
            if !status.is_active() && ui.menu_item("用验证码登录…").icon(IconName::Key).clicked() {
                *act = Some(Act::EnterCode(row.name.clone()));
            }
            if *status == Status::Online && ui.window_size().0 < ROOMY {
                gc_menu(ui, cx, row, act);
                ui.menu_separator();
            }
            if ui.menu_item("复制账号名").icon(IconName::Copy).clicked() {
                *act = Some(Act::Copy(row.name.clone(), "账号名已复制"));
            }
            if ui.menu_item("复制 SteamID").icon(IconName::Copy).disabled(row.steam_id.is_empty()).clicked() {
                *act = Some(Act::Copy(row.steam_id.clone(), "SteamID 已复制"));
            }
            account_menu(ui, cx, std::slice::from_ref(&row.name), act);
        });
    });
}

fn account_menu(ui: &mut Ui<'_>, cx: &Cx<'_>, names: &[String], act: &mut Option<Act>) {
    ui.submenu("移到分组").icon(IconName::Folder).children(|ui| {
        if ui.menu_item("未分组").clicked() {
            *act = Some(Act::Group(names.to_vec(), String::new()));
        }
        for group in &cx.data.groups {
            if ui.menu_item(&group.name).clicked() {
                *act = Some(Act::Group(names.to_vec(), group.id.clone()));
            }
        }
    });
    if ui.menu_item("代理设置…").icon(IconName::Globe).clicked() {
        *act = Some(Act::Proxy(names.to_vec()));
    }
    ui.menu_separator();
    if ui.menu_item("删除…").icon(IconName::Trash).danger().clicked() {
        *act = Some(Act::Remove(names.to_vec()));
    }
}

fn confirmation(ui: &mut Ui<'_>, item: &Confirmation, picked: &mut BTreeSet<String>, enabled: bool) {
    ui.column().w_fill().px(12).py(8).gap(4).bordered().rounded_md().disabled(!enabled).children(|ui| {
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            tick(ui, picked, &item.id, &item.headline);
            ui.spacer();
            if let Some(at) = Local.timestamp_opt(item.created_at, 0).single().filter(|_| item.created_at > 0) {
                ui.text(at.format("%m-%d %H:%M")).text_sm().muted();
            }
            ui.badge(item.kind_label());
        });
        for line in &item.summary {
            ui.text(line).text_sm().muted();
        }
        if !item.warning.is_empty() {
            ui.alert(&item.warning).warning();
        }
    });
}

fn export_row(cx: &Cx<'_>, row: &Row) -> ExportRow {
    ExportRow {
        name: row.name.clone(),
        group: cx.group_name(&row.group_id).to_owned(),
        status: cx.status(&row.key).label().to_owned(),
        steam_id: row.steam_id.clone(),
        country: row.country.clone(),
        balance: row.balance,
        currency: row.currency.map_or("", money::iso).to_owned(),
    }
}

fn import_mafiles(ui: &mut Ui<'_>, cx: &mut Cx<'_>, paths: &[PathBuf]) {
    let mut done = 0;
    for path in paths {
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        let result = read_text(path).and_then(|text| {
            let (name, value) = mafile::parse(&text).map_err(|error| format!("{file}：{error}"))?;
            cx.core.store().import_mafile(&name, &value).map_err(|error| format!("{file}：{error}"))
        });
        match result {
            Ok(()) => done += 1,
            Err(error) => cx.failed(ui, error),
        }
    }
    cx.reload();
    if done > 0 {
        cx.done(ui, format!("已导入 {done} 个 maFile"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sort_by_number() {
        let mut names = ["user10", "user2", "abc", "user2a", "user02b"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(names, ["abc", "user2", "user2a", "user02b", "user10"]);
    }

    #[test]
    fn filters_combine() {
        let row = Row { key: "alice".into(), steam_id: "765".into(), group_id: "g".into(), ..Row::default() };
        assert!(matches(&row, &Status::Online, "76", "g", StateFilter::Online));
        assert!(!matches(&row, &Status::Online, "", "", StateFilter::All));
        assert!(!matches(&row, &Status::Offline, "ali", ALL, StateFilter::Failed));
    }
}
