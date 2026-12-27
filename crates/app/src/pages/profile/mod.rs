//! 设置个人资料:给勾选的账号批量改 Steam 名称、头像、简介、国家/地区。
//! 先填写(统一填,或从资料库分配),再预览新旧对照、逐个调整,确认后一个个改。

mod library;
mod plan;
mod preview;
mod shelf;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use cpui::{Bitmap, FileDialog, IconName, Ui};
use steam::profile::{countries, country_name};
use store::{ProfileLibrary, account_key};
use tokio_util::sync::CancellationToken;

use super::Cx;
use crate::core::profile::{Job, Look, ProfileEvent, State, Want, saved_thumb};
use crate::log::Level;
use library::ListForm;
use plan::{AVATAR, COUNTRY, Fill, LABELS, NAME, SUMMARY, Same};
use preview::EditForm;
use shelf::Shelf;

use crate::core::art::Style;

const PICTURES: [&str; 4] = ["jpg", "jpeg", "png", "webp"];
const CONFIRM: &str = "profile-start";
const RESTORE: &str = "profile-restore";
const GAPS: [(u64, &str); 4] = [(3, "间隔 3 秒"), (5, "间隔 5 秒"), (10, "间隔 10 秒"), (30, "间隔 30 秒")];

/// 图片位置 → 小图;没有的在读,错误是打不开的原因。
type Thumbs = HashMap<PathBuf, Option<Result<Bitmap, String>>>;

/// 一个要改的账号。
struct Line {
    key: String,
    name: String,
    /// 现在的资料;`None` 是还在读
    old: Option<Result<Look, String>>,
    want: Want,
    /// 还原时用的原头像
    saved: Option<Bitmap>,
    restore: bool,
    state: State,
}

impl Line {
    fn new(name: String, want: Want) -> Self {
        let key = account_key(&name);
        Self { key, name, old: None, want, saved: None, restore: false, state: State::Waiting }
    }

    fn job(&self) -> Job {
        if self.restore { Job::Restore } else { Job::Change(self.want.clone()) }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Step {
    #[default]
    Fill,
    Preview,
}

pub struct ProfilePage {
    step: Step,
    /// 选中的账号名
    names: Vec<String>,
    /// 其中存过原来资料的
    restorable: Vec<String>,
    fills: [Fill; 4],
    same: Same,
    library: ProfileLibrary,
    /// 资料库读出来没有;`None` 是还没读,没读出来时不能存,免得盖掉原来的
    loaded: Option<bool>,
    shelf: Shelf,
    /// 一次随机生成几张头像
    make_count: u32,
    /// 随机生成英文的,否则中文
    make_english: bool,
    /// 头像画小人还是图案
    make_style: Style,
    list: ListForm,
    thumbs: Thumbs,
    lines: Vec<Line>,
    /// 开始修改后存进资料库的「下次从哪开始」
    next: [usize; 4],
    edit: EditForm,
    /// 这次修改的编号,没开始是 0
    run: i64,
    gap: u64,
    /// 停掉还在读的、还没改的
    stop: CancellationToken,
}

impl Default for ProfilePage {
    fn default() -> Self {
        let mut fills = [Fill { on: false, library: true, random: false, start: 1 }; 4];
        fills[NAME].on = true;
        fills[AVATAR].on = true;
        Self {
            step: Step::Fill,
            names: Vec::new(),
            restorable: Vec::new(),
            fills,
            same: Same::default(),
            library: ProfileLibrary::default(),
            loaded: None,
            shelf: Shelf::default(),
            make_count: 50,
            make_english: false,
            make_style: Style::default(),
            list: ListForm::default(),
            thumbs: Thumbs::new(),
            lines: Vec::new(),
            next: [0; 4],
            edit: EditForm::default(),
            run: 0,
            gap: 5,
            stop: CancellationToken::new(),
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn country_options() -> Vec<(String, String)> {
    let named = countries().iter().map(|(code, name)| ((*code).to_owned(), format!("{name} {code}")));
    std::iter::once((String::new(), country_name("").to_owned())).chain(named).collect()
}

/// 一张小图;没有时画个占位图标。
fn thumb(ui: &mut Ui<'_>, bitmap: Option<&Bitmap>, size: f32, tip: &str) {
    let border = ui.theme().border_strong;
    let frame = ui.row().w(size).h(size).items_center().justify_center();
    let picture = |ui: &mut Ui<'_>| match bitmap {
        Some(bitmap) => drop(ui.image(bitmap).size(size, size)),
        None => drop(ui.icon(IconName::Image).text_color(border)),
    };
    // 没有说明的不接鼠标,点击才归外面那层
    if tip.is_empty() {
        frame.children(picture);
    } else {
        let (_, response) = frame.children_with_response(picture);
        ui.tooltip(&response, tip);
    }
}

impl ProfilePage {
    /// 改到一半时不能换一批账号。
    pub fn running(&self) -> bool {
        self.lines.iter().any(|line| matches!(line.state, State::Queued | State::Running))
    }

    /// 给这些账号重新开始填;填过的内容留着。
    pub fn open(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, names: Vec<String>) {
        self.stop.cancel();
        self.step = Step::Fill;
        self.lines.clear();
        self.run = 0;
        self.names = names;
        self.look_for_backups(cx);
        self.load_library(ui, cx);
        let paths = self.library.avatars.iter().take(library::SHOWN).cloned().collect();
        self.need_thumbs(cx, paths);
    }

    fn load_library(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let library = cx.core.store().profile_library();
        self.loaded = Some(library.is_ok());
        match library {
            Ok(library) => self.library = library,
            Err(error) => cx.failed(ui, format!("资料库读不出来：{error}")),
        }
        self.fit_starts();
    }

    fn look_for_backups(&mut self, cx: &Cx<'_>) {
        let store = cx.core.store();
        let saved = |name: &&String| store.profile_backup(name).is_ok_and(|backup| backup.is_some());
        self.restorable = self.names.iter().filter(saved).cloned().collect();
    }

    /// 从上次停下的地方接着分。
    fn fit_starts(&mut self) {
        let stock = plan::stock(&self.library);
        for ((fill, next), stock) in self.fills.iter_mut().zip(self.library.next).zip(stock) {
            fill.start = if next < stock { next as u32 + 1 } else { 1 };
        }
    }

    fn need_thumbs(&mut self, cx: &mut Cx<'_>, paths: Vec<PathBuf>) {
        let mut wanted = Vec::new();
        for path in paths {
            if !self.thumbs.contains_key(&path) {
                self.thumbs.insert(path.clone(), None);
                wanted.push(path);
            }
        }
        if !wanted.is_empty() {
            cx.core.load_thumbs(wanted);
        }
    }

    fn write_library(&self, cx: &Cx<'_>) -> Result<(), String> {
        if self.loaded == Some(false) {
            return Err("资料库没存：原来的内容读不出来，存了会盖掉".to_owned());
        }
        let saved = cx.core.store().set_profile_library(&self.library);
        saved.map_err(|error| format!("资料库没存上：{error}"))
    }

    /// 返回存上没有,没存上会提示。
    fn save_library(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> bool {
        let saved = self.write_library(cx);
        if let Err(error) = &saved {
            cx.failed(ui, error);
        }
        saved.is_ok()
    }

    pub fn handle(&mut self, event: ProfileEvent, cx: &mut Cx<'_>) {
        match event {
            ProfileEvent::Read(key, result) => {
                if let Some(line) =
                    self.lines.iter_mut().find(|line| line.key == key && !matches!(line.old, Some(Ok(_))))
                {
                    line.old = Some(result);
                }
            }
            ProfileEvent::Thumb(path, result) => drop(self.thumbs.insert(path, Some(result))),
            ProfileEvent::Made(made, error) => self.made(made, error, cx),
            ProfileEvent::Progress(run, key, state) => {
                if run == self.run {
                    self.progress(&key, state, cx);
                }
            }
        }
    }

    fn progress(&mut self, key: &str, state: State, cx: &mut Cx<'_>) {
        let Some(line) = self.lines.iter_mut().find(|line| line.key == key) else { return };
        let verb = if line.restore { "还原" } else { "改" };
        match &state {
            State::Done => cx.log.push(Level::Success, format!("{}：个人资料{verb}好了", line.name)),
            State::Failed(reason) => {
                cx.log.push(Level::Error, format!("{}：个人资料没{verb}成：{reason}", line.name));
            }
            _ => {}
        }
        line.state = state;
        if !self.running() {
            let [done, failed, skipped] = self.tally();
            let level = if failed + skipped > 0 { Level::Warn } else { Level::Success };
            let mut text = format!("设置个人资料：成功 {done}，失败 {failed}");
            if skipped > 0 {
                text.push_str(&format!("，没改 {skipped}"));
            }
            cx.log.push(level, text);
        }
    }

    /// 成功、失败、没动的各几个。
    fn tally(&self) -> [usize; 3] {
        let count = |wanted: fn(&State) -> bool| self.lines.iter().filter(|line| wanted(&line.state)).count();
        [
            count(|state| *state == State::Done),
            count(|state| matches!(state, State::Failed(_))),
            count(|state| *state == State::Skipped),
        ]
    }

    /// 填好了,列出每个账号的新旧对照。
    fn preview(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        match plan::assign(self.names.len(), &self.fills, &self.same, &self.library) {
            Ok((wants, next)) => {
                let lines = self.names.iter().cloned().zip(wants).map(|(name, want)| Line::new(name, want));
                self.lines = lines.collect();
                self.next = next;
                self.enter_preview(cx);
            }
            Err(error) => drop(ui.toast(error).warning()),
        }
    }

    fn enter_preview(&mut self, cx: &mut Cx<'_>) {
        self.step = Step::Preview;
        self.run = 0;
        self.stop.cancel();
        self.stop = CancellationToken::new();
        let paths = self.lines.iter().filter_map(|line| line.want.avatar.clone()).collect();
        self.need_thumbs(cx, paths);
        cx.core.read_profiles(self.lines.iter().map(|line| line.name.clone()).collect(), &self.stop);
    }

    /// 列出要还原成什么样,同样先预览再开始。
    fn preview_restore(&mut self, cx: &mut Cx<'_>) {
        let mut lines = Vec::new();
        for name in &self.restorable {
            let backup = cx.core.store().profile_backup(name);
            let Ok(Some(backup)) = backup else { continue };
            let saved = saved_thumb(&backup);
            let want = Want {
                name: backup.name,
                avatar: None,
                summary: backup.summary,
                country: backup.place.map(|[country, ..]| country),
            };
            lines.push(Line { saved, restore: true, ..Line::new(name.clone(), want) });
        }
        self.lines = lines;
        self.next = self.library.next;
        self.enter_preview(cx);
    }

    /// 开始改;`again` 是只重试没成的。
    fn start(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, again: bool) {
        if self.running() {
            return;
        }
        // 重试要沿用原来的编号,免得把改到一半的样子当成原样存下
        if self.run == 0 {
            self.run = chrono::Utc::now().timestamp_millis();
            self.library.next = self.next;
            self.save_library(ui, cx);
        }
        // 还在读的不用读了,开始改时会重新读
        self.stop.cancel();
        self.stop = CancellationToken::new();
        let mut jobs = Vec::new();
        for line in &mut self.lines {
            if !again || matches!(line.state, State::Failed(_) | State::Skipped) {
                line.state = State::Queued;
                jobs.push((line.name.clone(), line.job()));
            }
        }
        cx.log.push(Level::Info, format!("开始设置个人资料：{} 个账号", jobs.len()));
        cx.core.change_profiles(self.run, jobs, Duration::from_secs(self.gap), self.stop.clone());
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        self.files(ui, cx);
        match self.step {
            Step::Fill => self.fill_view(ui, cx),
            Step::Preview => self.preview_view(ui, cx),
        }
        self.list_dialog(ui, cx);
        self.edit_dialog(ui, cx);
    }

    fn files(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        self.library_files(ui, cx);
        for (key, for_all) in [("profile-same-avatar", true), ("profile-line-avatar", false)] {
            if let Some([path]) = ui.file_dialog_result(key).map(<[PathBuf]>::to_vec).as_deref() {
                self.need_thumbs(cx, vec![path.clone()]);
                if for_all {
                    self.same.avatar = Some(path.clone());
                } else {
                    self.edit.want.avatar = Some(path.clone());
                }
            }
        }
    }

    fn fill_view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let count = self.names.len();
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(format_args!("给选中的 {count} 个账号改资料，没勾的项目保持原样。")).muted().truncate();
            ui.spacer();
            if !self.restorable.is_empty() {
                let label = format!("还原上次修改（{}）", self.restorable.len());
                let button = ui.button(label).icon(IconName::Undo).outline();
                if button.tooltip("这些账号改之前的资料存着，可以改回去").clicked() {
                    self.preview_restore(cx);
                }
            }
            if ui.button("预览").icon(IconName::ArrowRight).primary().disabled(count == 0).clicked() {
                self.preview(ui, cx);
            }
        });
        if self.step != Step::Fill {
            return;
        }
        // 右下角留给运行日志的按钮
        ui.scroll().fill().gap(12).pb(48).children(|ui| {
            for field in [NAME, AVATAR, SUMMARY, COUNTRY] {
                self.field_card(ui, cx, field);
            }
        });
    }

    fn field_card(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, field: usize) {
        ui.card().p(14).gap(10).children(|ui| {
            let fill = &mut self.fills[field];
            ui.row().w_fill().h(28).gap(12).items_center().children(|ui| {
                ui.checkbox(&mut fill.on, format_args!("修改{}", LABELS[field]));
                ui.spacer();
                if fill.on {
                    ui.segmented(&mut fill.library).small().children(|ways| {
                        ways.item(true, "从资料库分配");
                        ways.item(false, "统一填写");
                    });
                }
            });
            if !fill.on {
                return;
            }
            if fill.library {
                self.library_part(ui, cx, field);
            } else {
                self.same_part(ui, field);
            }
        });
    }

    fn same_part(&mut self, ui: &mut Ui<'_>, field: usize) {
        let same = &mut self.same;
        match field {
            NAME => {
                ui.row().w_fill().gap(10).items_center().children(|ui| {
                    ui.text_input(&mut same.name).placeholder("名称，最多 32 个字").max_length(32).w(280);
                    ui.checkbox(&mut same.numbered, "自动加序号");
                    if same.numbered {
                        ui.text("从").muted();
                        ui.number_input(&mut same.first, 0..=999_999).w(100);
                        ui.text("开始").muted();
                    }
                });
            }
            AVATAR => {
                ui.row().w_fill().gap(10).items_center().children(|ui| {
                    let shown = same.avatar.as_ref().and_then(|path| self.thumbs.get(path)).and_then(Option::as_ref);
                    thumb(ui, shown.and_then(|shown| shown.as_ref().ok()), 48.0, "");
                    if ui.button("选图片…").icon(IconName::Image).outline().clicked() {
                        pick_picture(ui, "profile-same-avatar");
                    }
                    match (&same.avatar, shown) {
                        (_, Some(Err(error))) => {
                            let danger = ui.theme().danger;
                            ui.text(error).text_color(danger).truncate();
                        }
                        (Some(path), _) => drop(ui.text(file_name(path)).muted().truncate()),
                        _ => drop(ui.text("JPG、PNG 或 WebP，不是正方形的会居中裁剪").muted().truncate()),
                    }
                });
            }
            SUMMARY => {
                let input = ui.text_input(&mut same.summary).multiline(3).max_rows(8).w_fill();
                input.placeholder("所有账号用同一段简介；留空会清掉原来的简介");
            }
            _ => {
                ui.row().w_fill().gap(10).items_center().children(|ui| {
                    let options: Vec<_> =
                        country_options().into_iter().map(|(code, name)| (Some(code), name)).collect();
                    ui.combobox(&mut same.country, &options).placeholder("搜国家/地区").w(280);
                    ui.text("原来填的州省、城市会清掉").muted().truncate();
                });
            }
        }
    }
}

fn pick_picture(ui: &mut Ui<'_>, key: &'static str) {
    ui.show_file_dialog(key, FileDialog::open_file().title("选头像图片").filter("图片", &PICTURES));
}

#[cfg(test)]
impl ProfilePage {
    /// 编的资料库和小图。
    pub fn put_sample(&mut self, names: &[&str]) {
        self.names = names.iter().map(|name| (*name).to_owned()).collect();
        self.restorable = vec![self.names[0].clone()];
        self.loaded = Some(true);
        self.library = ProfileLibrary {
            names: ["星河", "CloudNine", "夜航船", "Foxglove", "北纬三十度"].map(str::to_owned).into(),
            summaries: vec!["你好\n欢迎加好友".into(), "只收 CS2 皮肤，报价秒回".into()],
            countries: vec!["CN".into(), "US".into(), "JP".into()],
            avatars: (1..=4).map(|at| PathBuf::from(format!("C:/头像/{at}.png"))).collect(),
            next: [2, 0, 0, 0],
        };
        self.fit_starts();
        let colors = [[37, 99, 235, 255], [217, 119, 6, 255], [22, 163, 74, 255]];
        for (at, path) in self.library.avatars.iter().enumerate() {
            let shown = match colors.get(at) {
                Some(color) => Ok(Bitmap::from_rgba(64, 64, color.repeat(64 * 64)).unwrap()),
                None => Err("4.png：图片坏了，打不开".to_owned()),
            };
            self.thumbs.insert(path.clone(), Some(shown));
        }
    }

    pub fn put_old(&mut self, key: &str, old: Result<Look, String>) {
        let line = self.lines.iter_mut().find(|line| line.key == key).unwrap();
        line.old = Some(old);
    }

    pub fn use_all(&mut self) {
        self.fills.iter_mut().for_each(|fill| fill.on = true);
    }

    pub fn fill_same(&mut self) {
        self.fills.iter_mut().for_each(|fill| fill.library = false);
        self.same.name = "Lucky".to_owned();
        self.fills[AVATAR].on = false;
        self.same.country = Some("JP".to_owned());
    }

    /// 编号、各账号的新名称、状态。
    pub fn plan(&self) -> (i64, Vec<Option<String>>, Vec<State>) {
        let names = self.lines.iter().map(|line| line.want.name.clone()).collect();
        (self.run, names, self.lines.iter().map(|line| line.state.clone()).collect())
    }

    pub fn next(&self) -> [usize; 4] {
        self.library.next
    }
}
