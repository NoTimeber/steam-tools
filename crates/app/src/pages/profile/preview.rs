//! 新旧对照:每个账号一行,可以逐个调整;确认后开始,在同一张表里看进度。

use cpui::{IconName, TableColumn, Ui};

use super::plan::{self, check_name};
use super::{
    CONFIRM, Cx, GAPS, Line, Look, ProfilePage, RESTORE, State, Step, Want, country_name, country_options, file_name,
    pick_picture, thumb,
};
use crate::pages::{footer, icon_button};

const EDIT: &str = "profile-edit";
const WIDE: f32 = 1120.0;

/// 单独调整一个账号的弹窗。
#[derive(Default)]
pub struct EditForm {
    key: String,
    name: String,
    pub want: Want,
    error: String,
}

/// 上面是新的,下面是原来的;不改的只显示原来的。
fn change(ui: &mut Ui<'_>, new: Option<&str>, old: Option<&str>) {
    let shown = |text: &str| if text.trim().is_empty() { "（空）".to_owned() } else { text.replace('\n', " ") };
    ui.column().w_fill().gap(0).children(|ui| match (new, old) {
        (Some(new), old) => {
            ui.text(shown(new)).font_semibold().truncate().tooltip(new);
            let old = old.map_or_else(|| "原：…".to_owned(), |old| format!("原：{}", shown(old)));
            ui.text(old).text_sm().muted().truncate();
        }
        (None, Some(old)) => drop(ui.text(shown(old)).muted().truncate().tooltip("不改")),
        (None, None) => drop(ui.text("不改").muted()),
    });
}

fn state_cell(ui: &mut Ui<'_>, line: &Line) {
    let verb = if line.restore { "还原" } else { "修改" };
    match (&line.state, &line.old) {
        // 读不出来的多半也改不了,先提醒
        (State::Waiting, Some(Err(error))) => drop(ui.badge("读不到资料").warning().tooltip(error)),
        (State::Waiting, None) => drop(ui.text("读取中…").muted()),
        (State::Waiting, Some(Ok(look))) if look.blank => {
            ui.badge("未开通").tooltip("还没设置过社区资料，开始后会自动开通");
        }
        (State::Waiting, _) => drop(ui.badge(format_args!("待{verb}"))),
        (State::Queued, _) => drop(ui.badge("排队中")),
        (State::Running, _) => drop(ui.badge(format_args!("{verb}中")).warning()),
        (State::Done, _) => drop(ui.badge(format_args!("已{verb}")).success()),
        (State::Failed(reason), _) => drop(ui.badge("失败").danger().tooltip(reason)),
        (State::Skipped, _) => drop(ui.badge("没改").tooltip("停止了，没有动这个账号")),
    }
}

impl ProfilePage {
    pub(super) fn preview_view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        self.preview_bar(ui, cx);
        let failed = self.lines.iter().filter_map(|line| match &line.state {
            State::Failed(reason) => Some(format!("{}：{reason}", line.name)),
            _ => None,
        });
        if let Some(first) = failed.into_iter().next() {
            ui.alert(first).danger();
        }
        self.preview_table(ui);
        let reading = self.lines.iter().filter(|line| line.old.is_none()).count();
        let text = match (self.run, reading) {
            (0, 0) => format!("共 {} 个账号，还没开始修改", self.lines.len()),
            (0, _) => format!("共 {} 个账号，还在读 {reading} 个的原资料，不用等也能开始", self.lines.len()),
            _ => "改之前的资料已经存在本机，以后勾选账号再进来可以还原".to_owned(),
        };
        footer(ui, &text);
        self.confirm_start(ui, cx);
    }

    fn preview_bar(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let (running, started) = (self.running(), self.run != 0);
        let restoring = self.lines.iter().any(|line| line.restore);
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            let back = if started { "再改一批" } else { "返回填写" };
            if ui.button(back).icon(IconName::ChevronLeft).outline().disabled(running).clicked() {
                self.stop.cancel();
                self.step = Step::Fill;
                self.look_for_backups(cx);
                self.fit_starts();
            }
            if started {
                let [done, failed, skipped] = self.tally();
                let mut text = format!("完成 {}/{}", done + failed + skipped, self.lines.len());
                for (label, count) in [("成功", done), ("失败", failed), ("没改", skipped)] {
                    if count > 0 {
                        text.push_str(&format!(" · {label} {count}"));
                    }
                }
                ui.text(text).font_semibold();
            }
            ui.spacer();
            if running {
                let stopping = self.stop.is_cancelled();
                let label = if stopping { "正在停…" } else { "停止" };
                let button = ui.button(label).icon(IconName::Stop).outline().disabled(stopping);
                if button.tooltip("正在改的这个会改完，后面的不改").clicked() {
                    self.stop.cancel();
                }
                return;
            }
            ui.select(&mut self.gap, &GAPS).w(130);
            if started {
                let left = self.tally()[1..].iter().sum::<usize>();
                if left > 0 && ui.button(format_args!("重试没成的（{left}）")).primary().clicked() {
                    self.start(ui, cx, true);
                }
            } else {
                let label = if restoring { "开始还原" } else { "开始修改" };
                let button = ui.button(label).icon(IconName::Play).primary().disabled(self.lines.is_empty());
                if button.clicked() {
                    ui.open_dialog(if restoring { RESTORE } else { CONFIRM });
                }
            }
        });
    }

    fn confirm_start(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let count = self.lines.len();
        let minutes = (count as u64 * (self.gap + 3)).div_ceil(60);
        let mut fields = Vec::new();
        for (label, wanted) in plan::LABELS.into_iter().zip([
            (|line: &Line| line.want.name.is_some()) as fn(&Line) -> bool,
            |line| line.want.avatar.is_some() || line.saved.is_some(),
            |line| line.want.summary.is_some(),
            |line| line.want.country.is_some(),
        ]) {
            let count = self.lines.iter().filter(|line| wanted(line)).count();
            if count > 0 {
                fields.push(format!("{label} {count} 个"));
            }
        }
        let fields = fields.join("、");
        let start = ui
            .alert_dialog(CONFIRM, format_args!("修改 {count} 个账号的资料？"))
            .description(format_args!(
                "要改：{fields}。会一个个改，大约 {minutes} 分钟。改之前先把原来的资料存在本机，之后可以还原。"
            ))
            .confirm("开始修改")
            .cancel("取消")
            .confirmed();
        let restore = ui
            .alert_dialog(RESTORE, format_args!("还原 {count} 个账号的资料？"))
            .description(format_args!("要还原：{fields}。会改回最近一次修改前的样子，大约 {minutes} 分钟。"))
            .confirm("开始还原")
            .cancel("取消")
            .confirmed();
        if start || restore {
            self.start(ui, cx, false);
        }
    }

    fn preview_table(&mut self, ui: &mut Ui<'_>) {
        let wide = ui.window_size().0 >= WIDE;
        let mut columns = vec![
            TableColumn::new("账户").w(if wide { 150 } else { 104 }),
            TableColumn::new("头像").w(100),
            TableColumn::new("名称").w_fill(),
        ];
        if wide {
            columns.push(TableColumn::new("简介").w_fill());
        }
        columns.extend([
            TableColumn::new("国家/地区").w(if wide { 120 } else { 84 }),
            TableColumn::new("状态").w(84),
            TableColumn::new("").w(64),
        ]);
        let busy = self.running();
        let (mut edit, mut removed) = (None, None);
        ui.table(&columns, self.lines.len()).row_height(52).h_fill().show(|cells, at| {
            let line = &self.lines[at];
            let old: Option<&Look> = line.old.as_ref().and_then(|old| old.as_ref().ok());
            cells.text(&line.name).truncate().tooltip(&line.name);
            cells.cell(|ui| self.avatar_cell(ui, line, old));
            cells.cell(|ui| change(ui, line.want.name.as_deref(), old.map(|old| old.name.as_str())));
            if wide {
                cells.cell(|ui| change(ui, line.want.summary.as_deref(), old.map(|old| old.summary.as_str())));
            }
            let new = line.want.country.as_deref().map(country_name);
            cells.cell(|ui| change(ui, new, old.map(|old| country_name(&old.country))));
            cells.cell(|ui| state_cell(ui, line));
            cells.cell(|ui| {
                ui.row().gap(2).children(|ui| {
                    let open = !busy && line.state != State::Done;
                    if icon_button(ui, IconName::Edit, "单独调整", open && !line.restore) {
                        edit = Some(at);
                    }
                    if icon_button(ui, IconName::Close, "这次不改这个账号", open) {
                        removed = Some(at);
                    }
                });
            });
        });
        if let Some(at) = removed {
            self.lines.remove(at);
        }
        if let Some(line) = edit.and_then(|at| self.lines.get(at)) {
            let (key, name) = (line.key.clone(), line.name.clone());
            self.edit = EditForm { key, name, want: line.want.clone(), error: String::new() };
            ui.open_dialog(EDIT);
        }
    }

    fn avatar_cell(&self, ui: &mut Ui<'_>, line: &Line, old: Option<&Look>) {
        ui.row().gap(4).items_center().children(|ui| {
            thumb(ui, old.and_then(|old| old.avatar.as_ref()), 36.0, "现在的头像");
            let path = line.want.avatar.as_ref();
            if path.is_none() && line.saved.is_none() {
                return;
            }
            ui.text("→").muted();
            let shown = path.and_then(|path| self.thumbs.get(path)).and_then(Option::as_ref);
            let tip = match (shown, path) {
                (Some(Err(error)), _) => error.clone(),
                (_, Some(path)) => file_name(path),
                _ => "改之前的头像".to_owned(),
            };
            thumb(ui, shown.and_then(|shown| shown.as_ref().ok()).or(line.saved.as_ref()), 36.0, &tip);
        });
    }

    pub(super) fn edit_dialog(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        if !ui.is_dialog_open(EDIT) {
            return;
        }
        let form = &mut self.edit;
        let library = &self.library;
        let thumbs = &self.thumbs;
        let mut save = false;
        ui.dialog(EDIT).title(format_args!("调整：{}", form.name)).children(|ui| {
            ui.column().w(460).gap(12).children(|ui| {
                ui.text("没勾的项目保持原样。").muted();
                toggle(ui, "名称", &mut form.want.name, |ui, name| {
                    ui.text_input(name).max_length(32).placeholder("名称，最多 32 个字").w_fill();
                    from_library(ui, name, &library.names, "从资料库选名称");
                });
                toggle(ui, "头像", &mut form.want.avatar, |ui, path| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        let shown = thumbs.get(path).and_then(Option::as_ref).and_then(|shown| shown.as_ref().ok());
                        thumb(ui, shown, 48.0, "");
                        let options: Vec<_> =
                            library.avatars.iter().map(|path| (path.clone(), file_name(path))).collect();
                        let picker = ui.combobox(path, &options).placeholder("从资料库选头像");
                        picker.disabled(options.is_empty()).w_fill();
                        if ui.button("选图片…").outline().clicked() {
                            pick_picture(ui, "profile-line-avatar");
                        }
                    });
                });
                toggle(ui, "简介", &mut form.want.summary, |ui, summary| {
                    ui.text_input(summary).multiline(3).max_rows(6).placeholder("留空会清掉原来的简介").w_fill();
                    from_library(ui, summary, &library.summaries, "从资料库选简介");
                });
                toggle(ui, "国家/地区", &mut form.want.country, |ui, country| {
                    ui.combobox(country, &country_options()).placeholder("搜国家/地区").w_fill();
                });
                if !form.error.is_empty() {
                    ui.alert(&form.error).danger();
                }
            });
            ui.row().w_fill().gap(8).children(|ui| {
                ui.spacer();
                if ui.button("取消").outline().clicked() {
                    ui.close_dialog(EDIT);
                }
                save = ui.button("确定").primary().clicked();
            });
        });
        let picked = form.want.avatar.clone().filter(|path| !path.as_os_str().is_empty());
        if save {
            let want = &mut form.want;
            want.name = want.name.take().map(|name| name.trim().to_owned());
            let checked = match (&want.name, &want.avatar) {
                (Some(name), _) if check_name(name).is_err() => check_name(name),
                (_, Some(path)) if path.as_os_str().is_empty() => Err("请选择头像图片".to_owned()),
                _ if *want == Want::default() => Err("一项都没勾；不想改这个账号，就在表格里点 ×".to_owned()),
                _ => Ok(()),
            };
            match checked {
                Ok(()) => {
                    let want = want.clone();
                    if let Some(line) = self.lines.iter_mut().find(|line| line.key == form.key) {
                        line.want = want;
                    }
                    ui.close_dialog(EDIT);
                }
                Err(error) => form.error = error,
            }
        }
        self.need_thumbs(cx, picked.into_iter().collect());
    }
}

/// 一个勾选框,勾上才能填。
fn toggle<T: Default>(ui: &mut Ui<'_>, label: &str, value: &mut Option<T>, body: impl FnOnce(&mut Ui<'_>, &mut T)) {
    ui.column().w_fill().gap(6).children(|ui| {
        let mut on = value.is_some();
        if ui.checkbox(&mut on, format_args!("修改{label}")).changed() {
            *value = on.then(T::default);
        }
        if let Some(value) = value {
            body(ui, value);
        }
    });
}

fn from_library(ui: &mut Ui<'_>, value: &mut String, items: &[String], hint: &str) {
    if items.is_empty() {
        return;
    }
    let options: Vec<(String, String)> = items.iter().map(|item| (item.clone(), item.replace('\n', " "))).collect();
    ui.combobox(value, &options).placeholder(hint).small().w_fill();
}
