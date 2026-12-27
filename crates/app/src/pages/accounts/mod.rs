//! 账户管理:「账户」「账户分组」两个标签页,点进去是账户详情、分组编辑。布局照网页版。

mod detail;
mod dialogs;
mod groups;
mod history;
mod table;

use chrono::Local;
use cpui::{FileDialog, IconName, Ui};
use steam::gc::Game;
use store::{ExportRow, accounts_to_csv};

use super::Cx;
use super::profile::ProfilePage;
use crate::core::{Core, Event, Row, Status};
use crate::money;
use detail::DetailView;
use dialogs::{Confirming, CsvPlan, NewGroup, OldCopy, ProxyForm, TextImport};
use groups::Groups;
use history::HistoryPanel;
use table::AccountTable;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Accounts,
    Groups,
}

#[derive(Clone, PartialEq, Eq, Default)]
enum View {
    #[default]
    Accounts,
    Groups,
    /// 正在编辑的分组 id
    Group(String),
    /// 正在看的账号键
    Account(String),
    /// 批量设置个人资料
    Profile,
}

/// 页面上点的操作,画完再做。
enum Act {
    LogIn(Vec<String>),
    LogOut(Vec<String>),
    Confirm(String),
    Gc(String, Option<Game>),
    /// 账号名、分组 id(空是移出分组)
    Group(Vec<String>, String),
    /// 新建分组,建好把这些账号移进去
    NewGroup(Vec<String>),
    RemoveGroup(String),
    Proxy(Vec<String>),
    Profile(Vec<String>),
    History(String),
    Remove(Vec<String>),
    Copy(String, String),
    Go(View),
}

#[derive(Default)]
pub struct AccountsPage {
    view: View,
    table: AccountTable,
    groups: Groups,
    detail: DetailView,
    history: HistoryPanel,
    /// 正在填验证码的账号键和填了的内容
    guard: (String, String),
    text_import: TextImport,
    csv: CsvPlan,
    old_copy: OldCopy,
    new_group: NewGroup,
    removing: Vec<String>,
    removing_group: String,
    confirming: Confirming,
    proxy_form: ProxyForm,
    profile: ProfilePage,
}

impl AccountsPage {
    /// 后台送来的手机确认、消费记录、账号状态。
    pub fn handle(&mut self, event: Event, cx: &mut Cx<'_>) {
        match event {
            Event::Confirmations(..) | Event::Responded(..) => self.confirming.handle(event, cx),
            Event::Profile(event) => self.profile.handle(event, cx),
            Event::HistoryPage(key, entries) => self.history.page(key, entries),
            Event::HistoryDone(key, result) => self.history.done(&key, result, cx),
            _ => {}
        }
    }

    /// 账号的资料可能变了,详情页要重新读。
    pub fn changed(&mut self) {
        self.detail.changed();
    }

    /// 读到了这个账号的库存,一共几件。
    pub fn inventory_read(&mut self, key: &str, count: usize) {
        self.detail.inventory.insert(key.to_owned(), count);
    }

    #[cfg(test)]
    pub fn picked(&self) -> Vec<&str> {
        self.table.picked.iter().map(String::as_str).collect()
    }

    #[cfg(test)]
    pub fn open_account(&mut self, key: &str, log: bool) {
        self.view = View::Account(key.to_owned());
        self.detail.show_log(log);
    }

    /// 每画完一遍调一次。
    pub fn tidy(&mut self, core: &mut Core) {
        self.profile.tidy(core);
    }

    /// 侧边栏的「资料库」;和「设置个人资料」共用一份。
    pub fn show_library(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        self.profile.show_library(ui, cx);
    }

    #[cfg(test)]
    pub fn open_profile(&mut self) -> &mut ProfilePage {
        self.view = View::Profile;
        &mut self.profile
    }

    #[cfg(test)]
    pub fn show_history(&mut self, name: &str) {
        self.history.look_at(name);
    }

    #[cfg(test)]
    pub fn open_groups(&mut self, id: Option<&str>) {
        self.view = id.map_or(View::Groups, |id| View::Group(id.to_owned()));
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        // 正在看的账号、分组没了就回列表
        let gone = match &self.view {
            View::Account(key) => !cx.data.rows.iter().any(|row| row.key == *key),
            View::Group(id) => !cx.data.groups.iter().any(|group| group.id == *id),
            _ => false,
        };
        if gone {
            self.view = if matches!(self.view, View::Group(_)) { View::Groups } else { View::Accounts };
        }
        let mut act = None;
        ui.column().fill().p(24).gap(12).children(|ui| {
            self.header(ui, cx, &mut act);
            if matches!(self.view, View::Accounts | View::Groups) {
                let mut tab = if self.view == View::Groups { Tab::Groups } else { Tab::Accounts };
                if ui.tabs(&mut tab, &[(Tab::Accounts, "账户"), (Tab::Groups, "账户分组")]).line().changed() {
                    act = Some(Act::Go(if tab == Tab::Groups { View::Groups } else { View::Accounts }));
                }
            }
            self.guard_banner(ui, cx);
            match &self.view {
                View::Accounts if cx.data.rows.is_empty() => self.welcome(ui),
                View::Accounts => self.table.show(ui, cx, &mut act),
                View::Groups => self.groups.list(ui, cx, &mut act),
                View::Group(id) => self.groups.editor(ui, cx, id, &mut act),
                View::Account(key) => self.detail.show(ui, cx, key, &mut act),
                View::Profile => self.profile.show(ui, cx),
            }
        });
        self.files(ui, cx);
        self.dialogs(ui, cx);
        if let Some(act) = act {
            self.act(ui, cx, act);
        }
    }

    fn header(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, act: &mut Option<Act>) {
        let view = self.view.clone();
        let group = if let View::Group(id) = &view { cx.group_name(id).to_owned() } else { String::new() };
        let account = |key: &str| cx.data.rows.iter().find(|row| row.key == key).cloned().unwrap_or_default();
        let account = if let View::Account(key) = &view { account(key) } else { Row::default() };
        ui.row().w_fill().gap(8).items_end().children(|ui| {
            ui.column().gap(2).children(|ui| {
                ui.breadcrumb().children(|path| {
                    if view == View::Accounts {
                        path.item("账户");
                        path.current("列表");
                        return;
                    }
                    if path.item("账户").clicked() {
                        *act = Some(Act::Go(View::Accounts));
                    }
                    match &view {
                        View::Account(_) => drop(path.current(&account.name)),
                        View::Groups => {
                            path.item("账户分组");
                            path.current("列表");
                        }
                        View::Group(_) => {
                            if path.item("账户分组").clicked() {
                                *act = Some(Act::Go(View::Groups));
                            }
                            path.item(&group);
                            path.current("编辑");
                        }
                        View::Profile => drop(path.current("设置个人资料")),
                        View::Accounts => {}
                    }
                });
                match &view {
                    View::Accounts => ui.title("账户"),
                    View::Groups => ui.title("账户分组"),
                    View::Group(_) => ui.title(format_args!("编辑 {group}")),
                    View::Account(_) => ui.title(&account.name),
                    View::Profile => ui.title("设置个人资料"),
                };
            });
            ui.spacer();
            match &view {
                View::Accounts => self.import_buttons(ui, cx),
                View::Groups => {
                    if ui.button("创建账户分组").icon(IconName::Plus).primary().clicked() {
                        *act = Some(Act::NewGroup(Vec::new()));
                    }
                }
                View::Group(id) => {
                    if ui.button("删除").icon(IconName::Trash).danger().clicked() {
                        *act = Some(Act::RemoveGroup(id.clone()));
                    }
                }
                View::Account(key) => account_buttons(ui, &account, cx.status(key), act),
                View::Profile => {}
            }
        });
    }

    fn import_buttons(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        if ui.button("导出 CSV").icon(IconName::Download).outline().clicked() {
            if self.table.visible(cx).is_empty() {
                ui.toast("没有可导出的账户").warning();
            } else {
                let name = format!("账户-{}.csv", Local::now().format("%Y-%m-%d"));
                ui.show_file_dialog("export", FileDialog::save_file().file_name(name).filter("CSV", &["csv"]));
            }
        }
        if ui.button("导入 maFile").icon(IconName::Key).outline().clicked() {
            let dialog = FileDialog::open_files().title("选 maFile，可以多选");
            ui.show_file_dialog("mafiles", dialog.filter("maFile", &["maFile", "json"]));
        }
        if ui.button("导入 CSV").icon(IconName::Upload).outline().clicked() {
            dialogs::pick_csv(ui);
        }
        if ui.button("导入账户").icon(IconName::Upload).primary().clicked() {
            ui.open_dialog("import");
        }
    }

    fn welcome(&mut self, ui: &mut Ui<'_>) {
        ui.empty("暂无账户")
            .icon(IconName::Users)
            .description("点右上角「导入账户」或「导入 maFile」添加，也可以把网页版里的账号复制过来。")
            .children(|ui| {
                if ui.button("从网页版复制").icon(IconName::Copy).outline().clicked() {
                    ui.open_dialog("copy-old");
                }
            });
    }

    /// 有账号等验证码时,在上面填。几个都在等就一个个来。
    fn guard_banner(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let waiting = cx.data.rows.iter().find(|row| *cx.status(&row.key) == Status::NeedCode);
        let Some(row) = waiting.cloned() else {
            self.guard = Default::default();
            return;
        };
        if self.guard.0 != row.key {
            self.guard = (row.key, String::new());
        }
        let color = ui.theme().warning;
        ui.row().w_fill().px(14).py(8).gap(10).items_center().rounded_md().bg(color.alpha(0.12)).children(|ui| {
            ui.icon(IconName::Warning).text_color(color);
            ui.text(format_args!("{}：需要 Steam Guard", row.name)).font_semibold();
            ui.text("请输入手机令牌或邮箱里的验证码").muted().truncate();
            ui.spacer();
            let input = ui.text_input(&mut self.guard.1).placeholder("验证码").max_length(8).mono().small().w(110);
            let entered = input.submitted();
            let code = self.guard.1.trim().to_uppercase();
            let sent = ui.button("提交").small().primary().disabled(code.is_empty()).clicked();
            if (sent || entered) && !code.is_empty() {
                cx.core.log_in_with_code(row.name.clone(), code);
                self.guard.1.clear();
            }
            if ui.button("不登了").small().ghost().clicked() {
                cx.core.log_out(&row.name);
            }
        });
    }

    fn act(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, act: Act) {
        match act {
            Act::LogIn(names) => cx.core.log_in(names),
            Act::LogOut(names) => names.iter().for_each(|name| cx.core.log_out(name)),
            Act::Gc(name, game) => cx.core.connect_gc(&name, game),
            Act::Confirm(name) => {
                self.confirming = Confirming::start(cx, name);
                ui.open_dialog("confirmations");
            }
            Act::Group(names, group) => {
                if cx.change(ui, |store| store.assign_group(&names, &group)).is_some() {
                    let text = if group.is_empty() { "移出分组" } else { "移动" };
                    ui.toast(format_args!("已{text} {} 个账户", names.len())).success();
                }
            }
            Act::NewGroup(names) => {
                self.new_group = NewGroup::with(names);
                ui.open_dialog("new-group");
            }
            Act::RemoveGroup(id) => {
                self.removing_group = id;
                ui.open_dialog("remove-group");
            }
            Act::Proxy(names) => {
                self.proxy_form = ProxyForm::of(cx, names);
                ui.open_dialog("account-proxy");
            }
            Act::Profile(names) => {
                if self.profile.running() {
                    ui.toast("上一批还没改完，先看它的进度").warning();
                } else {
                    self.profile.open(ui, cx, names);
                }
                self.go(ui, cx, View::Profile);
            }
            Act::History(name) => self.history.open(ui, cx, &name),
            Act::Remove(names) => {
                self.removing = names;
                ui.open_dialog("remove-accounts");
            }
            Act::Copy(text, done) => {
                ui.copy_text(&text);
                ui.toast(done).success();
            }
            Act::Go(view) => self.go(ui, cx, view),
        }
    }

    fn go(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>, view: View) {
        match &view {
            View::Group(id) => self.groups.edit(cx, id),
            View::Account(_) => self.detail = self.detail.reopened(),
            _ => {}
        }
        self.view = view;
        ui.request_repaint_after(std::time::Duration::ZERO);
    }

    fn export(&self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, path: &std::path::Path) {
        let rows: Vec<ExportRow> = self.table.visible(cx).into_iter().map(|row| export_row(cx, row)).collect();
        match std::fs::write(path, accounts_to_csv(&rows)) {
            Ok(()) => cx.done(ui, format!("已导出 {} 个账户（不含密码和密钥）", rows.len())),
            Err(error) => cx.failed(ui, format!("导出失败：{error}")),
        }
    }
}

/// 详情页右上角的操作。
fn account_buttons(ui: &mut Ui<'_>, row: &Row, status: &Status, act: &mut Option<Act>) {
    if status.is_active() {
        if ui.button("登出").icon(IconName::LogOut).outline().clicked() {
            *act = Some(Act::LogOut(vec![row.name.clone()]));
        }
    } else if ui.button("登录").icon(IconName::LogIn).primary().clicked() {
        *act = Some(Act::LogIn(vec![row.name.clone()]));
    }
    let confirm = ui.button("令牌确认").icon(IconName::ShieldCheck).outline().disabled(!row.can_confirm);
    let tip = if row.can_confirm {
        "交易报价、市场上架等待确认项"
    } else {
        "没有导入 maFile（identity_secret），用不了令牌确认"
    };
    if confirm.tooltip(tip).clicked() {
        *act = Some(Act::Confirm(row.name.clone()));
    }
    if ui.button("消费记录").icon(IconName::Receipt).outline().clicked() {
        *act = Some(Act::History(row.name.clone()));
    }
    if ui.button("个人资料").icon(IconName::User).outline().tooltip("改 Steam 名称、头像、简介、国家/地区").clicked()
    {
        *act = Some(Act::Profile(vec![row.name.clone()]));
    }
    if ui.button("代理").icon(IconName::Globe).outline().clicked() {
        *act = Some(Act::Proxy(vec![row.name.clone()]));
    }
}

fn status_badge(ui: &mut Ui<'_>, status: &Status) {
    let badge = ui.badge(status.label());
    match status {
        Status::Online => drop(badge.success()),
        Status::Offline => drop(badge),
        Status::NeedCode | Status::Reconnecting | Status::Queued | Status::Connecting => drop(badge.warning()),
        Status::Failed(reason) => drop(badge.danger().tooltip(reason)),
    }
}

/// 「移到分组」的菜单。`current` 是单个账号现在的分组,几个账号时不传。
fn move_menu(ui: &mut Ui<'_>, cx: &Cx<'_>, names: &[String], current: Option<&str>, act: &mut Option<Act>) {
    for group in &cx.data.groups {
        if ui.menu_item(&group.name).disabled(current == Some(&group.id)).clicked() {
            *act = Some(Act::Group(names.to_vec(), group.id.clone()));
        }
    }
    if !cx.data.groups.is_empty() {
        if ui.menu_item("移出分组").disabled(current == Some("")).clicked() {
            *act = Some(Act::Group(names.to_vec(), String::new()));
        }
        ui.menu_separator();
    }
    if ui.menu_item("新建分组…").icon(IconName::Plus).clicked() {
        *act = Some(Act::NewGroup(names.to_vec()));
    }
}

/// 搜索框:账号名或 SteamID。`search` 要先去掉空白、变成小写。
fn found(row: &Row, search: &str) -> bool {
    search.is_empty() || row.key.contains(search) || row.steam_id.contains(search)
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
