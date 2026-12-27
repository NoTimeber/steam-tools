//! 资料库:名称、头像、简介、国家/地区,分给各账号用。

use std::path::PathBuf;

use cpui::{FileDialog, IconName, Ui};
use steam::profile::countries;

use super::plan::{self, AVATAR, COUNTRY, LABELS, NAME, SUMMARY};
use super::shelf::unit;
use super::{Cx, PICTURES, ProfilePage, file_name, thumb};
use crate::pages::{natural, pressable, read_text};

/// 资料库卡片里最多摆几张头像
pub const SHOWN: usize = 40;
const DIALOG: &str = "profile-list";
const TXT: &str = "profile-list-txt";
const FOLDER: &str = "profile-avatar-folder";
const FILES: &str = "profile-avatar-files";

/// 编辑名称或简介列表的弹窗。
#[derive(Default)]
pub struct ListForm {
    /// 在编辑简介,否则是名称
    summaries: bool,
    text: String,
}

/// 文件夹里的图片,按文件名排;不进子文件夹。
fn pictures_in(folder: &PathBuf) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(folder).map_err(|error| format!("文件夹打不开：{error}"))?;
    let is_picture = |path: &PathBuf| {
        let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        path.is_file() && PICTURES.contains(&&*extension)
    };
    let mut found: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).filter(is_picture).collect();
    found.sort_by(|a, b| natural(&file_name(a), &file_name(b)));
    Ok(found)
}

impl ProfilePage {
    pub(super) fn library_files(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        if let Some([path]) = ui.file_dialog_result(TXT).map(<[PathBuf]>::to_vec).as_deref() {
            match read_text(path) {
                Ok(text) => {
                    if !self.list.text.is_empty() && !self.list.text.ends_with('\n') {
                        self.list.text.push('\n');
                    }
                    self.list.text.push_str(text.trim_start_matches('\u{feff}'));
                }
                Err(error) => drop(ui.toast(error).danger()),
            }
        }
        if let Some([folder]) = ui.file_dialog_result(FOLDER).map(<[PathBuf]>::to_vec).as_deref() {
            match pictures_in(folder) {
                Ok(found) if found.is_empty() => {
                    ui.toast("这个文件夹里没有 JPG、PNG 或 WebP 图片").warning();
                }
                Ok(found) => self.add_pictures(ui, cx, found),
                Err(error) => drop(ui.toast(error).danger()),
            }
        }
        if let Some(found) = ui.file_dialog_result(FILES).map(<[PathBuf]>::to_vec) {
            self.add_pictures(ui, cx, found);
        }
    }

    pub(super) fn add_pictures(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, found: Vec<PathBuf>) {
        let before = self.library.avatars.len();
        for path in found {
            if !self.library.avatars.contains(&path) {
                self.library.avatars.push(path);
            }
        }
        let added = self.library.avatars.len() - before;
        if self.save_library(ui, cx) {
            ui.toast(format_args!("资料库加了 {added} 张头像")).success();
        }
        self.show_avatars(cx);
    }

    fn show_avatars(&mut self, cx: &mut Cx<'_>) {
        let paths = self.library.avatars.iter().take(SHOWN).cloned().collect();
        self.need_thumbs(cx, paths);
    }

    /// 「从资料库分配」时卡片里的内容。
    pub(super) fn library_part(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, field: usize) {
        let stock = plan::stock(&self.library)[field];
        let wanted = self.names.len();
        let roomy = ui.window_size().0 >= 1000.0;
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(format_args!("资料库有 {stock} {}{}", unit(field), LABELS[field]));
            match field {
                NAME | SUMMARY => {
                    if ui.button("编辑列表…").icon(IconName::Edit).small().outline().clicked() {
                        self.open_list(ui, field == SUMMARY);
                    }
                }
                AVATAR => {
                    self.picture_buttons(ui, true);
                    if stock > 0 && ui.button("清空").small().ghost().tooltip("只从资料库拿掉，不删文件").clicked()
                    {
                        let all = self.library.avatars.iter().map(|path| path.to_string_lossy().into_owned());
                        self.take_out(AVATAR, &all.collect());
                        self.save_library(ui, cx);
                    }
                }
                _ => {}
            }
            if roomy {
                ui.spacer();
                self.order(ui, field, stock);
            }
        });
        if !roomy {
            ui.row().w_fill().gap(8).items_center().children(|ui| self.order(ui, field, stock));
        }
        match field {
            AVATAR => self.avatar_strip(ui, cx),
            COUNTRY => {
                let options: Vec<(String, String)> =
                    countries().iter().map(|(code, name)| ((*code).to_owned(), format!("{name} {code}"))).collect();
                let picked = ui.multi_combobox(&mut self.library.countries, &options);
                if picked.placeholder("选几个国家/地区，分给各个账号").w_fill().changed() {
                    self.save_library(ui, cx);
                }
            }
            _ => {
                let items = if field == NAME { &self.library.names } else { &self.library.summaries };
                if !items.is_empty() {
                    let some: Vec<String> = items.iter().take(12).map(|item| item.replace('\n', " ")).collect();
                    ui.text(some.join("、")).text_sm().muted().truncate();
                }
            }
        }
        if stock > 0 && stock < wanted {
            let color = ui.theme().warning;
            let text = format!("选了 {wanted} 个账号，只有 {stock} {}{}，用完一遍后会重复", unit(field), LABELS[field]);
            ui.text(text).text_sm().text_color(color);
        }
    }

    /// 加头像的两个按钮。
    pub(super) fn picture_buttons(&mut self, ui: &mut Ui<'_>, small: bool) {
        let button = |ui: &mut Ui<'_>, label: &str, icon| {
            let button = ui.button(label).icon(icon).outline();
            if small { button.small().clicked() } else { button.clicked() }
        };
        if button(ui, "选文件夹…", IconName::FolderOpen) {
            ui.show_file_dialog(FOLDER, FileDialog::open_folder().title("选放头像的文件夹"));
        }
        if button(ui, "选图片…", IconName::Image) {
            let dialog = FileDialog::open_files().title("选头像图片，可以多选");
            ui.show_file_dialog(FILES, dialog.filter("图片", &PICTURES));
        }
    }

    /// 按顺序还是随机,从第几个开始。
    fn order(&mut self, ui: &mut Ui<'_>, field: usize, stock: usize) {
        let fill = &mut self.fills[field];
        ui.segmented(&mut fill.random).small().children(|ways| {
            ways.item(false, "按顺序");
            ways.item(true, "随机");
        });
        if !fill.random && stock > 0 {
            ui.text("从第").muted();
            ui.number_input(&mut fill.start, 1..=stock as u32).small().w(80);
            ui.text("个开始").muted();
        }
    }

    fn avatar_strip(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        if self.library.avatars.is_empty() {
            ui.text("选一个放头像的文件夹，支持 JPG、PNG、WebP；不是正方形的会居中裁剪。").text_sm().muted();
            return;
        }
        let mut removed = None;
        ui.flow().w_fill().gap(6).children(|ui| {
            for path in self.library.avatars.iter().take(SHOWN) {
                let name = file_name(path);
                let shown = self.thumbs.get(path).and_then(Option::as_ref);
                let tip = match shown {
                    Some(Err(error)) => format!("{error}（点一下从资料库拿掉）"),
                    _ => format!("{name}（点一下从资料库拿掉，不删文件）"),
                };
                let bitmap = shown.and_then(|shown| shown.as_ref().ok());
                let broken = matches!(shown, Some(Err(_)));
                let picture = |ui: &mut Ui<'_>| {
                    if !broken {
                        return thumb(ui, bitmap, 44.0, "");
                    }
                    let danger = ui.theme().danger;
                    ui.row().w(44).h(44).items_center().justify_center().children(|ui| {
                        ui.icon(IconName::Warning).text_color(danger);
                    });
                };
                if pressable(ui, tip, picture).clicked() {
                    removed = Some(path.clone());
                }
            }
        });
        if self.library.avatars.len() > SHOWN {
            ui.text(format_args!("还有 {} 张没显示", self.library.avatars.len() - SHOWN)).text_sm().muted();
        }
        if let Some(path) = removed {
            self.take_out(AVATAR, &[path.to_string_lossy().into_owned()].into());
            self.save_library(ui, cx);
            self.show_avatars(cx);
        }
    }

    pub(super) fn open_list(&mut self, ui: &mut Ui<'_>, summaries: bool) {
        let text =
            if summaries { plan::summaries_text(&self.library.summaries) } else { self.library.names.join("\n") };
        self.list = ListForm { summaries, text };
        ui.open_dialog(DIALOG);
    }

    pub(super) fn list_dialog(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let form = &mut self.list;
        let mut save = false;
        let title = if form.summaries { "资料库：简介" } else { "资料库：名称" };
        ui.dialog(DIALOG).title(title).children(|ui| {
            let hint = if form.summaries {
                "一行一条简介，要换行的地方写 \\n。重复的只留一条。"
            } else {
                "一行一个名称，最多 32 个字。重复的只留一个。"
            };
            ui.text(hint).muted();
            ui.text_input(&mut form.text).multiline(10).max_rows(14).w(460).autofocus();
            ui.row().w_fill().gap(8).children(|ui| {
                if ui.button("从 TXT 加入…").icon(IconName::Upload).outline().clicked() {
                    ui.show_file_dialog(TXT, FileDialog::open_file().title("选 TXT 文件").filter("TXT", &["txt"]));
                }
                ui.spacer();
                if ui.button("取消").outline().clicked() {
                    ui.close_dialog(DIALOG);
                }
                save = ui.button("保存").primary().clicked();
            });
        });
        if !save {
            return;
        }
        ui.close_dialog(DIALOG);
        let field = if form.summaries {
            self.library.summaries = plan::parse_summaries(&form.text);
            SUMMARY
        } else {
            let (names, skipped) = plan::parse_names(&form.text);
            self.library.names = names;
            if skipped > 0 {
                ui.toast(format_args!("{skipped} 个名称超过 32 个字，没有存")).warning();
            }
            NAME
        };
        let stock = plan::stock(&self.library)[field] as u32;
        self.fills[field].start = self.fills[field].start.clamp(1, stock.max(1));
        self.save_library(ui, cx);
    }
}
