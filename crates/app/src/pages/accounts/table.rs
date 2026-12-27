//! 账户列表:统计、搜索、筛选、列设置、按序号勾选、表格。

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::time::Duration;

use cpui::{Align, IconName, Sort, SortDirection, TableColumn, Ui};
use steam::gc::Game;

use super::{Act, View, found, move_menu, status_badge};
use crate::core::{Gc, Row, Status, guard_code};
use crate::money;
use crate::pages::{Cx, ProxyMode, code_bar, footer, icon_button, natural, pressable, proxy_view, tick, to_rows};

const ALL: &str = "*";
const HIDDEN_KEY: &str = "accounts-hidden-columns";
/// 侧边栏、页边距和表格边框占的宽度
const AROUND: f32 = 259.0;
/// 表格每列之间的空隙
const GAP: f32 = 12.0;
const NAME_MIN: f32 = 110.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    Check,
    Seq,
    Name,
    Group,
    Guard,
    Status,
    Gc,
    Code,
    Balance,
    Country,
    Proxy,
    SteamId,
    Actions,
}

impl Column {
    const ALL: [Self; 13] = [
        Self::Check,
        Self::Seq,
        Self::Name,
        Self::Group,
        Self::Guard,
        Self::Status,
        Self::Gc,
        Self::Code,
        Self::Balance,
        Self::Country,
        Self::Proxy,
        Self::SteamId,
        Self::Actions,
    ];
    /// 窗口太窄时先不显示的,从前往后
    const FIRST_TO_GO: [Self; 7] =
        [Self::Proxy, Self::Country, Self::SteamId, Self::Guard, Self::Group, Self::Seq, Self::Gc];

    /// 存进设置里的名字和列设置里的叫法;`None` 是不能隐藏的列。
    fn option(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            Self::Check | Self::Name | Self::Actions => return None,
            Self::Seq => ("seq", "序号"),
            Self::Group => ("group", "分组"),
            Self::Guard => ("guard", "Steam Guard"),
            Self::Status => ("status", "会话"),
            Self::Gc => ("gc", "GC"),
            Self::Code => ("code", "令牌验证码"),
            Self::Balance => ("balance", "钱包"),
            Self::Country => ("country", "国家"),
            Self::Proxy => ("proxy", "代理"),
            Self::SteamId => ("steamID", "SteamID"),
        })
    }

    fn width(self) -> f32 {
        match self {
            Self::Check => 20.0,
            Self::Seq => 32.0,
            Self::Name => NAME_MIN,
            Self::Group => 76.0,
            Self::Guard => 44.0,
            Self::Status => 74.0,
            Self::Gc => 60.0,
            Self::Code => 78.0,
            Self::Balance => 88.0,
            Self::Country => 40.0,
            Self::Proxy => 86.0,
            Self::SteamId => 150.0,
            Self::Actions => 148.0,
        }
    }

    fn head(self) -> TableColumn<'static> {
        let (title, sortable, align) = match self {
            Self::Check | Self::Actions => ("", false, Align::Start),
            Self::Seq => ("序号", false, Align::Start),
            Self::Name => return TableColumn::new("用户名").w_fill().sortable(),
            Self::Group => ("分组", false, Align::Start),
            Self::Guard => ("Guard", false, Align::Center),
            Self::Status => ("会话", true, Align::Start),
            Self::Gc => ("GC", false, Align::Start),
            Self::Code => ("验证码", false, Align::Start),
            Self::Balance => ("钱包", true, Align::End),
            Self::Country => ("国家", false, Align::Start),
            Self::Proxy => ("代理", false, Align::Start),
            Self::SteamId => ("SteamID", false, Align::Start),
        };
        let column = TableColumn::new(title).w(self.width()).align(align);
        if sortable { column.sortable() } else { column }
    }
}

/// 窗口这么宽时显示哪些列。放不下的按顺序去掉几列,免得账号名和行尾的按钮看不见。
fn columns(hidden: &BTreeSet<String>, width: f32) -> (Vec<Column>, Vec<&'static str>) {
    let mut shown = Column::ALL.to_vec();
    shown.retain(|column| column.option().is_none_or(|(key, _)| !hidden.contains(key)));
    let mut dropped = Vec::new();
    for column in Column::FIRST_TO_GO {
        let need = shown.iter().map(|column| column.width() + GAP).sum::<f32>() + GAP;
        if need <= width - AROUND {
            break;
        }
        if let (Some(at), Some((_, label))) = (shown.iter().position(|shown| *shown == column), column.option()) {
            shown.remove(at);
            dropped.push(label);
        }
    }
    (shown, dropped)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionFilter {
    Online,
    Offline,
    Busy,
    Failed,
}

const SESSIONS: [(Option<SessionFilter>, &str); 5] = [
    (None, "全部"),
    (Some(SessionFilter::Online), "在线"),
    (Some(SessionFilter::Offline), "离线"),
    (Some(SessionFilter::Busy), "登录中"),
    (Some(SessionFilter::Failed), "登录失败"),
];
const GCS: [(Option<bool>, &str); 3] = [(None, "全部"), (Some(true), "已连接"), (Some(false), "未连接")];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Guard {
    MaFile,
    Secret,
    Missing,
}

const GUARDS: [(Option<Guard>, &str); 4] = [
    (None, "全部"),
    (Some(Guard::MaFile), "有 maFile"),
    (Some(Guard::Secret), "只有 shared_secret"),
    (Some(Guard::Missing), "没有令牌"),
];

impl Guard {
    fn of(row: &Row) -> Self {
        if row.has_mafile {
            Self::MaFile
        } else if row.shared_secret.is_empty() {
            Self::Missing
        } else {
            Self::Secret
        }
    }
}

struct Filters {
    /// 分组 id;`ALL` 不限,空是未分组
    group: String,
    session: Option<SessionFilter>,
    gc: Option<bool>,
    guard: Option<Guard>,
    /// 输入框里的内容,不是数字就当没填
    min: String,
    max: String,
}

impl Default for Filters {
    fn default() -> Self {
        Self { group: ALL.to_owned(), session: None, gc: None, guard: None, min: String::new(), max: String::new() }
    }
}

fn amount(text: &str) -> Option<f64> {
    text.trim().parse().ok().filter(|value: &f64| value.is_finite())
}

fn label_of<T: PartialEq>(options: &[(Option<T>, &'static str)], value: &T) -> &'static str {
    options.iter().find(|(option, _)| option.as_ref() == Some(value)).map_or("", |(_, label)| label)
}

impl Filters {
    /// 设了余额范围就只留有钱包、余额在范围里的。
    fn matches(&self, row: &Row, status: &Status, connected: bool) -> bool {
        let session = match status {
            Status::Online => SessionFilter::Online,
            Status::Offline => SessionFilter::Offline,
            Status::Failed(_) => SessionFilter::Failed,
            _ => SessionFilter::Busy,
        };
        let (min, max) = (amount(&self.min), amount(&self.max));
        let in_range = || {
            row.balance
                .is_some_and(|balance| min.is_none_or(|min| balance >= min) && max.is_none_or(|max| balance <= max))
        };
        (self.group == ALL || self.group == row.group_id)
            && self.session.is_none_or(|wanted| wanted == session)
            && self.gc.is_none_or(|wanted| wanted == connected)
            && self.guard.is_none_or(|wanted| wanted == Guard::of(row))
            && ((min.is_none() && max.is_none()) || in_range())
    }

    fn count(&self) -> usize {
        [
            self.group != ALL,
            self.session.is_some(),
            self.gc.is_some(),
            self.guard.is_some(),
            amount(&self.min).is_some(),
            amount(&self.max).is_some(),
        ]
        .into_iter()
        .filter(|on| *on)
        .count()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortKey {
    Name,
    Status,
    Balance,
}

impl SortKey {
    const ALL: [(Self, Column); 3] =
        [(Self::Name, Column::Name), (Self::Status, Column::Status), (Self::Balance, Column::Balance)];
}

/// GC 连着的、在线的在前。
fn rank(status: &Status, connected: bool) -> u8 {
    match status {
        _ if connected => 0,
        Status::Online => 1,
        Status::Reconnecting | Status::Connecting | Status::Queued | Status::NeedCode => 2,
        Status::Failed(_) => 3,
        Status::Offline => 4,
    }
}

/// 按序号勾选哪一段(从 1 数,含两头)。只填一边是单个,填反了换过来,超出的收回来。
fn seq_range(from: &str, to: &str, total: usize) -> Result<(usize, usize), String> {
    if total == 0 {
        return Err("暂无账户".to_owned());
    }
    let (from, to) = (from.trim().parse::<usize>().ok(), to.trim().parse::<usize>().ok());
    let Some((a, b)) = from.or(to).zip(to.or(from)) else {
        return Err("请输入要勾选的序号".to_owned());
    };
    let (start, end) = (a.min(b).max(1), a.max(b).min(total));
    if start > end {
        return Err(format!("序号超出范围（共 {total} 个账户）"));
    }
    Ok((start, end))
}

#[derive(Default)]
pub struct AccountTable {
    search: String,
    filters: Filters,
    sort: Option<(SortKey, SortDirection)>,
    pub picked: BTreeSet<String>,
    /// 隐藏的列;第一次画时从设置里读
    hidden: Option<BTreeSet<String>>,
    range: (String, String),
}

impl AccountTable {
    /// 筛选、排序之后的样子。
    pub fn visible<'c>(&self, cx: &'c Cx<'_>) -> Vec<&'c Row> {
        let connected = |row: &Row| matches!(cx.gc(&row.key), Gc::On(_));
        let search = self.search.trim().to_lowercase();
        let mut rows: Vec<&Row> = cx
            .data
            .rows
            .iter()
            .filter(|row| found(row, &search) && self.filters.matches(row, cx.status(&row.key), connected(row)))
            .collect();
        if let Some((key, direction)) = self.sort {
            let sort = Sort { column: 0, direction };
            rows.sort_by(|a, b| match key {
                SortKey::Name => sort.order(natural(&a.key, &b.key)),
                SortKey::Status => {
                    let rank = |row: &Row| rank(cx.status(&row.key), connected(row));
                    sort.order(rank(a).cmp(&rank(b)))
                }
                // 没有余额的总在最后
                SortKey::Balance => match (a.balance, b.balance) {
                    (Some(x), Some(y)) => sort.order(x.total_cmp(&y)),
                    (None, None) => Ordering::Equal,
                    (x, y) => y.is_some().cmp(&x.is_some()),
                },
            });
        }
        rows
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>, act: &mut Option<Act>) {
        self.picked.retain(|key| cx.data.rows.iter().any(|row| row.key == *key));
        if self.filters.group != ALL
            && !self.filters.group.is_empty()
            && !cx.data.groups.iter().any(|group| group.id == self.filters.group)
        {
            ALL.clone_into(&mut self.filters.group);
        }
        if self.hidden.is_none() {
            let saved = cx.core.store().setting(HIDDEN_KEY).ok().flatten();
            self.hidden = Some(saved.unwrap_or_else(|| ["country", "steamID"].map(str::to_owned).into()));
        }
        stats(ui, cx);
        self.toolbar(ui, cx, act);
        self.chips(ui, cx);
        let dropped = self.table(ui, cx, act);
        let (shown, total) = (self.visible(cx).len(), cx.data.rows.len());
        let mut text = format!("显示 {shown} 个，共 {total} 个账户");
        if !dropped.is_empty() {
            text.push_str(&format!("。窗口较窄，暂时没显示：{}", dropped.join("、")));
        }
        footer(ui, &text);
    }

    fn toolbar(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>, act: &mut Option<Act>) {
        // 勾了账号时左边按钮多,窄窗口把搜索框让一让
        let roomy = self.picked.is_empty() || ui.window_size().0 >= 1280.0;
        ui.row().w_fill().gap(6).items_center().children(|ui| {
            if self.picked.is_empty() {
                self.seq_pick(ui, cx);
            } else {
                self.batch(ui, cx, act);
            }
            ui.spacer();
            let search = ui.text_input(&mut self.search).placeholder("请输入关键词").icon(IconName::Search);
            search.clearable().small().w(if roomy { 200 } else { 130 });
            self.filter_form(ui, cx);
            self.column_form(ui, cx);
        });
    }

    fn select_all(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>) {
        let keys: Vec<String> = self.visible(cx).iter().map(|row| row.key.clone()).collect();
        let count = keys.iter().filter(|key| self.picked.contains(*key)).count();
        let mut all = count > 0 && count == keys.len();
        let partly = count > 0 && !all;
        if ui.checkbox(&mut all, "全选").indeterminate(partly).changed() {
            if all {
                self.picked.extend(keys);
            } else {
                self.picked.clear();
            }
        }
    }

    fn seq_pick(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>) {
        self.select_all(ui, cx);
        ui.text("按序号勾选").muted().tooltip("输入序号区间，勾选对应账户（只填一边就是单个）");
        let mut go = ui.text_input(&mut self.range.0).placeholder("00").small().w(48).submitted();
        ui.text("–").muted();
        go |= ui.text_input(&mut self.range.1).placeholder("00").small().w(48).submitted();
        go |= ui.button("勾选").small().outline().clicked();
        if !go {
            return;
        }
        let keys: Vec<String> = self.visible(cx).iter().map(|row| row.key.clone()).collect();
        match seq_range(&self.range.0, &self.range.1, keys.len()) {
            Ok((start, end)) => {
                self.picked.extend(keys[start - 1..end].iter().cloned());
                let count = end - start + 1;
                ui.toast(format_args!("已勾选序号 {start:02}–{end:02}，共 {count} 个账户")).success();
            }
            Err(error) => drop(ui.toast(error).warning()),
        }
    }

    fn batch(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>, act: &mut Option<Act>) {
        self.select_all(ui, cx);
        let rows = cx.data.rows.iter().filter(|row| self.picked.contains(&row.key));
        let names: Vec<String> = rows.map(|row| row.name.clone()).collect();
        let accent = ui.theme().accent;
        ui.text(format_args!("已选 {} 个", names.len())).font_semibold().text_color(accent);
        if ui.button("登录").icon(IconName::LogIn).small().outline().clicked() {
            *act = Some(Act::LogIn(names.clone()));
        }
        if ui.button("登出").icon(IconName::LogOut).small().outline().clicked() {
            *act = Some(Act::LogOut(names.clone()));
        }
        let group = ui.button("移到分组").icon(IconName::Folder).small().outline().response();
        ui.dropdown_menu(&group).children(|ui| move_menu(ui, cx, &names, None, act));
        let profile = ui.button("个人资料").icon(IconName::User).small().outline();
        if profile.tooltip("批量改 Steam 名称、头像、简介、国家/地区").clicked() {
            *act = Some(Act::Profile(names.clone()));
        }
        if ui.button("代理").icon(IconName::Globe).small().outline().clicked() {
            *act = Some(Act::Proxy(names.clone()));
        }
        if ui.button("删除").icon(IconName::Trash).small().danger().clicked() {
            *act = Some(Act::Remove(names));
        }
        if ui.button("取消选择").small().ghost().clicked() {
            self.picked.clear();
        }
    }

    fn filter_form(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>) {
        let count = self.filters.count();
        let button = if count == 0 {
            ui.button("筛选").icon(IconName::Filter).icon_only().small().ghost()
        } else {
            ui.button(count).icon(IconName::Filter).small().outline()
        };
        let button = button.tooltip("筛选（按分组、会话、GC、令牌、余额）").response();
        let mut groups = vec![(ALL.to_owned(), "全部".to_owned()), (String::new(), "未分组".to_owned())];
        groups.extend(cx.data.groups.iter().map(|group| (group.id.clone(), group.name.clone())));
        ui.popover(&button).align(Align::End).w(300).children(|ui| {
            let filters = &mut self.filters;
            ui.column().w_fill().gap(8).children(|ui| {
                ui.text("筛选条件").font_semibold();
                ui.text("分组").text_sm();
                ui.select(&mut filters.group, &groups).small().w_fill();
                ui.text("会话").text_sm();
                ui.select(&mut filters.session, &SESSIONS).small().w_fill();
                ui.text("GC").text_sm();
                ui.select(&mut filters.gc, &GCS).small().w_fill();
                ui.text("Steam Guard").text_sm();
                ui.select(&mut filters.guard, &GUARDS).small().w_fill();
                ui.text("钱包余额").text_sm();
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    ui.text_input(&mut filters.min).placeholder("下限").small().w_fill();
                    ui.text("–").muted();
                    ui.text_input(&mut filters.max).placeholder("上限").small().w_fill();
                });
                if ui.button("重置").small().outline().w_fill().disabled(count == 0).clicked() {
                    *filters = Filters::default();
                }
            });
        });
    }

    fn column_form(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>) {
        let button = ui.button("显示的列").icon(IconName::Table).icon_only().small().ghost();
        let button = button.tooltip("设置显示哪些列").response();
        let Some(hidden) = &mut self.hidden else { return };
        let mut changed = false;
        ui.popover(&button).align(Align::End).w(180).children(|ui| {
            ui.column().w_fill().gap(8).children(|ui| {
                ui.text("显示的列").font_semibold();
                for (key, label) in Column::ALL.into_iter().filter_map(Column::option) {
                    let mut on = !hidden.contains(key);
                    if ui.checkbox(&mut on, label).changed() {
                        changed = true;
                        if on {
                            hidden.remove(key);
                        } else {
                            hidden.insert(key.to_owned());
                        }
                    }
                }
            });
        });
        if changed && let Err(error) = cx.core.store().set_setting(HIDDEN_KEY, hidden) {
            ui.toast(format_args!("列设置没存上：{error}")).danger();
        }
    }

    /// 生效的筛选条件,点 × 去掉。
    fn chips(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>) {
        if self.filters.count() == 0 {
            return;
        }
        let filters = &mut self.filters;
        ui.flow().w_fill().gap(6).items_center().children(|ui| {
            ui.text("当前筛选").text_sm().muted();
            let chip = |ui: &mut Ui<'_>, text: String| ui.badge(text).warning().closable().closed();
            if filters.group != ALL {
                let name = if filters.group.is_empty() { "未分组" } else { cx.group_name(&filters.group) };
                if chip(ui, format!("分组：{name}")) {
                    ALL.clone_into(&mut filters.group);
                }
            }
            if filters.session.is_some_and(|value| chip(ui, format!("会话：{}", label_of(&SESSIONS, &value)))) {
                filters.session = None;
            }
            if filters.gc.is_some_and(|value| chip(ui, format!("GC：{}", label_of(&GCS, &value)))) {
                filters.gc = None;
            }
            if filters.guard.is_some_and(|value| chip(ui, format!("Steam Guard：{}", label_of(&GUARDS, &value)))) {
                filters.guard = None;
            }
            if amount(&filters.min).is_some_and(|value| chip(ui, format!("余额 ≥ {value}"))) {
                filters.min.clear();
            }
            if amount(&filters.max).is_some_and(|value| chip(ui, format!("余额 ≤ {value}"))) {
                filters.max.clear();
            }
            if ui.button("清除全部").small().link().clicked() {
                *filters = Filters::default();
            }
        });
    }

    /// 返回因为窗口窄没显示的列。
    fn table(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>, act: &mut Option<Act>) -> Vec<&'static str> {
        let rows = self.visible(cx);
        if rows.is_empty() {
            self.picked.clear();
            ui.empty("没有符合条件的账户").icon(IconName::Search).children(|ui| {
                if ui.button("清除筛选和搜索").outline().clicked() {
                    self.filters = Filters::default();
                    self.search.clear();
                }
            });
            return Vec::new();
        }
        let ids: Vec<&str> = rows.iter().map(|row| row.key.as_str()).collect();
        // 被筛掉的也不再勾着:批量操作只对看得见的生效
        self.picked.retain(|key| ids.contains(&key.as_str()));
        let (shown, dropped) = columns(self.hidden.as_ref().unwrap_or(&BTreeSet::new()), ui.window_size().0);
        let heads: Vec<TableColumn<'_>> = shown.iter().map(|column| column.head()).collect();
        let place = |column: Column| shown.iter().position(|shown| *shown == column);
        let mut sort = self.sort.and_then(|(key, direction)| {
            let (_, column) = SortKey::ALL.into_iter().find(|(known, _)| *known == key)?;
            Some(Sort { column: place(column)?, direction })
        });
        let before = sort;
        let mut highlighted = to_rows(&self.picked, &ids);
        let mut codes_shown = false;
        let mut group = None;
        let picked = &mut self.picked;
        ui.table(&heads, rows.len()).row_height(40).h_fill().selection(&mut highlighted).sort(&mut sort).show(
            |line, index| {
                let row = rows[index];
                let status = cx.status(&row.key);
                for column in &shown {
                    match column {
                        Column::Check => line.cell(|ui| tick(ui, picked, &row.key, "")),
                        Column::Seq => drop(line.text(format_args!("{:02}", index + 1)).mono().muted()),
                        Column::Name => line.cell(|ui| {
                            let open = pressable(ui, "查看账户详情和登录日志", |ui| {
                                ui.text(&row.name).font_medium().truncate();
                            });
                            if open.clicked() {
                                *act = Some(Act::Go(View::Account(row.key.clone())));
                            }
                        }),
                        Column::Group => line.cell(|ui| {
                            let name = cx.group_name(&row.group_id);
                            if name.is_empty() {
                                ui.text("—").muted();
                                return;
                            }
                            let tip = format!("按「{name}」筛选账户");
                            if pressable(ui, tip, |ui| drop(ui.badge(name))).clicked() {
                                group = Some(row.group_id.clone());
                            }
                        }),
                        Column::Guard => line.cell(|ui| guard_cell(ui, row)),
                        Column::Status => line.cell(|ui| status_badge(ui, status)),
                        Column::Gc => line.cell(|ui| gc_cell(ui, cx, row, act)),
                        Column::Code => codes_shown |= line.cell(|ui| code_cell(ui, row, act)),
                        Column::Balance => match row.balance {
                            Some(balance) => drop(line.text(money::format(balance, row.currency))),
                            None => drop(line.text("—").muted()),
                        },
                        Column::Country if row.country.is_empty() => drop(line.text("—").muted()),
                        Column::Country => drop(line.text(&row.country)),
                        Column::Proxy => line.cell(|ui| proxy_cell(ui, cx, row, act)),
                        Column::SteamId if row.steam_id.is_empty() => drop(line.text("—").muted()),
                        Column::SteamId => drop(line.text(&row.steam_id).mono().text_sm()),
                        Column::Actions => line.cell(|ui| row_buttons(ui, cx, row, status, act)),
                    }
                }
            },
        );
        if highlighted.len() == rows.len() && rows.len() > 1 {
            // Ctrl+A
            picked.extend(ids.iter().map(|id| (*id).to_owned()));
        }
        if sort != before {
            self.sort = sort.and_then(|sort| {
                let column = *shown.get(sort.column)?;
                let (key, _) = SortKey::ALL.into_iter().find(|(_, known)| *known == column)?;
                Some((key, sort.direction))
            });
        }
        if let Some(group) = group {
            self.filters.group = group;
        }
        if codes_shown {
            ui.request_repaint_after(Duration::from_secs(1));
        }
        dropped
    }
}

/// 顶上四格统计。
fn stats(ui: &mut Ui<'_>, cx: &Cx<'_>) {
    let rows = &cx.data.rows;
    let count = |test: &dyn Fn(&Row) -> bool| rows.iter().filter(|row| test(row)).count();
    let online = count(&|row| *cx.status(&row.key) == Status::Online);
    let connected = count(&|row| matches!(cx.gc(&row.key), Gc::On(_)));
    let guarded = count(&|row| Guard::of(row) != Guard::Missing);
    // 币种、合计、有几个账号
    let mut wallets: Vec<(Option<i64>, f64, usize)> = Vec::new();
    for row in rows {
        let Some(balance) = row.balance else { continue };
        match wallets.iter_mut().find(|(currency, ..)| *currency == row.currency) {
            Some((_, total, accounts)) => (*total, *accounts) = (*total + balance, *accounts + 1),
            None => wallets.push((row.currency, balance, 1)),
        }
    }
    wallets.sort_by(|a, b| b.2.cmp(&a.2).then(b.1.total_cmp(&a.1)));
    let wallets: Vec<String> = wallets.iter().map(|(currency, total, _)| money::format(*total, *currency)).collect();
    let theme = ui.theme();
    ui.row().w_fill().bg_surface().bordered().rounded_lg().children(|ui| {
        let mut card = |icon: IconName, label: &str, value: &str, note: &str, color: cpui::Color| {
            ui.column().w_fill().px(16).py(10).gap(2).children(|ui| {
                ui.row().gap(6).items_center().children(|ui| {
                    ui.icon(icon).text_color(theme.muted_foreground);
                    ui.text(label).text_sm().muted();
                });
                ui.text(value).text_size(22).font_bold().truncate();
                ui.text(note).text_sm().text_color(color).truncate();
            });
        };
        let ungrouped = count(&|row| row.group_id.is_empty());
        let note = if cx.data.groups.is_empty() {
            "你的账户池总计".to_owned()
        } else {
            format!("未分组 {ungrouped} 个")
        };
        card(IconName::Users, "账户", &rows.len().to_string(), &note, theme.accent);
        let note = format!("GC 已连接 {connected} 个");
        card(IconName::Wifi, "在线", &online.to_string(), &note, theme.success);
        let missing = rows.len() - guarded;
        let (note, color) = if missing > 0 {
            (format!("{missing} 个没有令牌"), theme.warning)
        } else {
            (format!("有 maFile {} 个", count(&|row| row.has_mafile)), theme.muted_foreground)
        };
        card(IconName::ShieldCheck, "Steam Guard", &guarded.to_string(), &note, color);
        let total = wallets.first().map_or("—".to_owned(), |total| format!("≈ {total}"));
        let mut note = "所有账户合计".to_owned();
        if wallets.len() > 1 {
            note.push_str(&format!(" · 另有 {}", wallets[1..].join(" · ")));
        }
        card(IconName::Wallet, "钱包余额", &total, &note, theme.muted_foreground);
    });
}

fn guard_cell(ui: &mut Ui<'_>, row: &Row) {
    let theme = ui.theme();
    let (color, tip) = match Guard::of(row) {
        Guard::MaFile => (theme.success, "有 maFile（手机令牌），能自动生成验证码、确认交易"),
        Guard::Secret => (theme.warning, "名单里有 shared_secret，能生成验证码；没有 maFile，确认交易用不了"),
        Guard::Missing => (theme.muted_foreground, "没有令牌，登录要手动输验证码"),
    };
    ui.icon(IconName::Smartphone).text_color(color).tooltip(tip);
}

/// 返回显示了没有(要跟着倒计时刷新)。
fn code_cell(ui: &mut Ui<'_>, row: &Row, act: &mut Option<Act>) -> bool {
    let Some((code, left)) = guard_code(&row.shared_secret) else {
        ui.text("—").muted().tooltip("没有 maFile 或 shared_secret，生成不了验证码");
        return false;
    };
    let tip = format!("Steam 令牌验证码，点击复制（{left} 秒后换新的）");
    let copy = pressable(ui, tip, |ui| {
        ui.column().gap(3).children(|ui| {
            ui.text(&code).mono().font_semibold();
            code_bar(ui, 48.0, left);
        });
    });
    if copy.clicked() {
        let done = format!("已复制验证码 {code}");
        *act = Some(Act::Copy(code, done));
    }
    true
}

fn proxy_cell(ui: &mut Ui<'_>, cx: &Cx<'_>, row: &Row, act: &mut Option<Act>) {
    let view = proxy_view(cx, row);
    let edit = pressable(ui, format_args!("{}（点击修改）", view.tip), |ui| {
        let badge = ui.badge(&view.label);
        match view.mode {
            ProxyMode::Pool => drop(badge),
            ProxyMode::Bound => drop(badge.primary()),
            ProxyMode::Direct => drop(badge.warning()),
            ProxyMode::Refused => drop(badge.danger()),
        }
    });
    if edit.clicked() {
        *act = Some(Act::Proxy(vec![row.name.clone()]));
    }
}

/// 没连时点了选游戏,连着时点了断开。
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
            let tip = format!("已连接 {} 游戏服务器（GC），点击可断开", game.label());
            pressable(ui, tip, |ui| drop(ui.badge(game.label()).success()))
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
            item("连接 CS2".to_owned(), IconName::Plug, Some(Game::Cs2));
            item("连接 TF2".to_owned(), IconName::Plug, Some(Game::Tf2));
        }
        Gc::Connecting(game) => item(format!("取消连接 {} GC", game.label()), IconName::Close, None),
        Gc::On(game) => item(format!("断开 {} GC", game.label()), IconName::Close, None),
    }
}

fn row_buttons(ui: &mut Ui<'_>, cx: &Cx<'_>, row: &Row, status: &Status, act: &mut Option<Act>) {
    let names = std::slice::from_ref(&row.name);
    ui.row().gap(0).items_center().children(|ui| {
        if status.is_active() || *status == Status::NeedCode {
            if icon_button(ui, IconName::LogOut, "登出这个账号", true) {
                *act = Some(Act::LogOut(names.to_vec()));
            }
        } else if icon_button(ui, IconName::LogIn, "登录这个账号", true) {
            *act = Some(Act::LogIn(names.to_vec()));
        }
        let group = ui.button("设置账户分组").icon(IconName::Folder).icon_only().small().ghost();
        let group = group.tooltip("设置账户分组").response();
        ui.dropdown_menu(&group).children(|ui| move_menu(ui, cx, names, Some(&row.group_id), act));
        let tip = if row.can_confirm {
            "令牌确认：交易报价、市场上架等待确认项"
        } else {
            "没有 maFile，用不了令牌确认"
        };
        if icon_button(ui, IconName::ShieldCheck, tip, row.can_confirm) {
            *act = Some(Act::Confirm(row.name.clone()));
        }
        if icon_button(ui, IconName::Receipt, "查看 Steam 消费记录", true) {
            *act = Some(Act::History(row.name.clone()));
        }
        if icon_button(ui, IconName::Globe, "设置这个账号的 Steam 代理", true) {
            *act = Some(Act::Proxy(names.to_vec()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_combine() {
        let row = Row { group_id: "g".into(), balance: Some(12.5), shared_secret: "x".into(), ..Row::default() };
        let check = |change: &dyn Fn(&mut Filters)| {
            let mut filters = Filters::default();
            change(&mut filters);
            (filters.count(), filters.matches(&row, &Status::Online, true))
        };
        assert_eq!(check(&|_| {}), (0, true));
        assert_eq!(check(&|filters| filters.group = "g".into()), (1, true));
        assert_eq!(check(&|filters| filters.group.clear()), (1, false));
        assert_eq!(check(&|filters| filters.session = Some(SessionFilter::Busy)), (1, false));
        assert_eq!(check(&|filters| filters.gc = Some(false)), (1, false));
        assert_eq!(check(&|filters| filters.guard = Some(Guard::Secret)), (1, true));
        assert_eq!(check(&|filters| (filters.min, filters.max) = ("12.5".into(), "20".into())), (2, true));
        assert_eq!(check(&|filters| filters.max = "12".into()), (1, false));
        assert_eq!(check(&|filters| filters.min = "abc".into()), (0, true));
        let poor = Row::default();
        assert!(!Filters { min: "0".into(), ..Filters::default() }.matches(&poor, &Status::Offline, false));
    }

    #[test]
    fn sequence_ranges() {
        assert_eq!(seq_range("2", "4", 9), Ok((2, 4)));
        assert_eq!(seq_range("4", "2", 9), Ok((2, 4)));
        assert_eq!(seq_range("", " 03 ", 9), Ok((3, 3)));
        assert_eq!(seq_range("0", "99", 9), Ok((1, 9)));
        assert_eq!(seq_range("10", "12", 9), Err("序号超出范围（共 9 个账户）".into()));
        assert_eq!(seq_range("0", "", 9).unwrap_err(), "序号超出范围（共 9 个账户）");
        assert!(seq_range("", "x", 9).is_err() && seq_range("1", "1", 0).is_err());
    }

    #[test]
    fn narrow_windows_drop_columns_but_keep_the_buttons() {
        let hidden: BTreeSet<String> = ["country", "steamID"].map(str::to_owned).into();
        let (all, dropped) = columns(&hidden, 1280.0);
        assert_eq!((all.len(), dropped.len()), (11, 0));
        let (few, dropped) = columns(&hidden, 860.0);
        assert!(!dropped.is_empty());
        assert!([Column::Name, Column::Code, Column::Actions].iter().all(|column| few.contains(column)));
    }
}
