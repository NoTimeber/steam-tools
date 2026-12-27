//! 侧边栏的「资料库」:单独查看、导入、删除名称、头像、简介、国家/地区。
//! 和「设置个人资料」是同一份,这边改了那边马上就是新的。

use std::collections::BTreeSet;
use std::path::PathBuf;

use cpui::{Align, FileDialog, IconName, TableColumn, Ui};
use steam::profile::{countries, country_name};
use store::ProfileLibrary;

use super::plan::{self, AVATAR, COUNTRY, LABELS, NAME, SUMMARY};
use super::{Cx, ProfilePage, file_name, thumb};
use crate::core::art::Style;
use crate::core::names;
use crate::log::Level;
use crate::pages::{footer, icon_button, pressable, read_text, to_ids, to_rows};

/// 头像一页摆几张
const PER_PAGE: usize = 60;
const REMOVE: &str = "library-remove";
const TXT: &str = "library-txt";
const MAKE: &str = "library-make";

/// 「资料库」这一页的状态;内容在 [`ProfilePage`] 里。
#[derive(Default)]
pub struct Shelf {
    /// 在看哪一项:名称、头像、简介、国家/地区
    field: usize,
    search: String,
    picked: BTreeSet<String>,
    page: usize,
    /// 问过再删的
    removing: BTreeSet<String>,
    /// 正在画头像
    making: bool,
    /// 头像没画成的原因
    problem: String,
}

pub(super) fn unit(field: usize) -> &'static str {
    match field {
        AVATAR => "张",
        SUMMARY => "条",
        _ => "个",
    }
}

/// 每一条的内容,在同一项里不重复。
fn items(library: &ProfileLibrary, field: usize) -> Vec<String> {
    match field {
        NAME => library.names.clone(),
        AVATAR => library.avatars.iter().map(|path| path.to_string_lossy().into_owned()).collect(),
        SUMMARY => library.summaries.clone(),
        _ => library.countries.clone(),
    }
}

/// 列表里显示的字,也是搜索时比的。
fn label(field: usize, item: &str) -> String {
    match field {
        AVATAR => file_name(item.as_ref()),
        SUMMARY => item.replace('\n', " "),
        COUNTRY => format!("{} {item}", country_name(item)),
        _ => item.to_owned(),
    }
}

fn keep<T>(list: &mut Vec<T>, gone: &[bool]) {
    let mut gone = gone.iter();
    list.retain(|_| !gone.next().copied().unwrap_or_default());
}

impl ProfilePage {
    /// 从资料库拿掉几条;按顺序分配的位置跟着往前挪,不会跳过没用的。
    pub(super) fn take_out(&mut self, field: usize, wanted: &BTreeSet<String>) {
        let gone: Vec<bool> = items(&self.library, field).iter().map(|item| wanted.contains(item)).collect();
        match field {
            NAME => keep(&mut self.library.names, &gone),
            AVATAR => keep(&mut self.library.avatars, &gone),
            SUMMARY => keep(&mut self.library.summaries, &gone),
            _ => keep(&mut self.library.countries, &gone),
        }
        let left = plan::stock(&self.library)[field];
        let moved = |at: usize| {
            let at = at - gone.iter().take(at).filter(|gone| **gone).count();
            if at < left { at } else { 0 }
        };
        self.library.next[field] = moved(self.library.next[field]);
        self.next[field] = moved(self.next[field]);
        let start = &mut self.fills[field].start;
        *start = moved(start.saturating_sub(1) as usize) as u32 + 1;
    }

    /// 把 TXT 里的名称或简介加到后面,已有的不重复加。
    fn import(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, text: &str) {
        let field = self.shelf.field;
        let (found, skipped) = match field {
            SUMMARY => (plan::parse_summaries(text), 0),
            _ => plan::parse_names(text),
        };
        let list = if field == SUMMARY { &mut self.library.summaries } else { &mut self.library.names };
        let known: BTreeSet<String> = list.iter().cloned().collect();
        let before = list.len();
        list.extend(found.into_iter().filter(|item| !known.contains(item)));
        let added = list.len() - before;
        if !self.save_library(ui, cx) {
            return;
        }
        ui.toast(format_args!("资料库加了 {added} {}{}", unit(field), LABELS[field])).success();
        if skipped > 0 {
            ui.toast(format_args!("{skipped} 个名称超过 32 个字，没有加")).warning();
        }
    }

    pub fn show_library(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        if self.loaded.is_none() {
            self.load_library(ui, cx);
        }
        self.library_files(ui, cx);
        if let Some([path]) = ui.file_dialog_result(TXT).map(<[PathBuf]>::to_vec).as_deref() {
            match read_text(path) {
                Ok(text) => self.import(ui, cx, &text),
                Err(error) => drop(ui.toast(error).danger()),
            }
        }
        ui.column().fill().p(24).gap(14).children(|ui| {
            ui.row().w_fill().h(32).gap(8).items_center().children(|ui| {
                ui.title("资料库");
                ui.spacer();
                if self.loaded == Some(true) {
                    self.imports(ui);
                }
            });
            if self.loaded != Some(true) {
                ui.alert("资料库读不出来，原来的内容没有动过。重新打开软件再试，原因在运行日志里。").danger();
                return;
            }
            let stock = plan::stock(&self.library);
            let tab = |field: usize| (field, format!("{} {}", LABELS[field], stock[field]));
            let tabs = [NAME, SUMMARY, AVATAR, COUNTRY].map(tab);
            if ui.tabs(&mut self.shelf.field, &tabs).line().changed() {
                let (field, making) = (self.shelf.field, self.shelf.making);
                self.shelf = Shelf { field, making, ..Shelf::default() };
            }
            self.shelf_body(ui, cx);
            footer(ui, "账户管理里勾选账号，点「个人资料」，就能从这里分配");
        });
        self.list_dialog(ui, cx);
        self.shelf_remove_dialog(ui, cx);
        self.make_dialog(ui, cx);
    }

    fn make_dialog(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let field = self.shelf.field;
        let mut go = false;
        ui.dialog(MAKE).title(format_args!("随机生成{}", LABELS[field])).children(|ui| {
            ui.text(match field {
                NAME if self.make_english => "像玩家自己起的英文名，不和资料库里的重复。",
                NAME => "五个字的小吃名，像「软软奶黄包」，不和资料库里的重复。",
                SUMMARY => "一句话的短简介，不和资料库里的重复。",
                _ => "软件在本机画，不联网，每张都不一样。",
            })
            .muted();
            ui.row().gap(8).items_center().children(|ui| {
                ui.text("生成");
                ui.number_input(&mut self.make_count, 1..=500).w(100);
                ui.text(unit(field));
                if field == AVATAR {
                    ui.segmented(&mut self.make_style).children(|ways| {
                        ways.item(Style::Chibi, "Q 版小人");
                        ways.item(Style::Pattern, "图案");
                    });
                } else {
                    ui.segmented(&mut self.make_english).children(|ways| {
                        ways.item(false, "中文");
                        ways.item(true, "英文");
                    });
                }
            });
            if field == AVATAR {
                ui.text("图片存在软件旁边的 avatars 文件夹，用到时才读，别删掉。").text_sm().muted();
            }
            ui.row().w_fill().gap(8).children(|ui| {
                ui.spacer();
                if ui.button("取消").outline().clicked() {
                    ui.close_dialog(MAKE);
                }
                go = ui.button("生成").primary().clicked();
            });
        });
        if go {
            ui.close_dialog(MAKE);
            self.shelf.problem.clear();
            if field == AVATAR {
                self.shelf.making = true;
                cx.core.make_avatars(self.make_count as usize, self.make_style);
            } else {
                self.make_lines(ui, cx);
            }
        }
    }

    /// 随机取名称或简介,加在最后。
    fn make_lines(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let (field, count, english) = (self.shelf.field, self.make_count as usize, self.make_english);
        let (list, made) = if field == SUMMARY {
            let list = &mut self.library.summaries;
            let made = names::summaries(count, list, english);
            (list, made)
        } else {
            let list = &mut self.library.names;
            let made = names::names(count, list, english);
            (list, made)
        };
        match made {
            Ok(made) => {
                let added = made.len();
                list.extend(made);
                if self.save_library(ui, cx) {
                    ui.toast(format_args!("加了 {added} {}{}，在列表最后", unit(field), LABELS[field])).success();
                }
            }
            Err(error) => cx.failed(ui, error),
        }
    }

    /// 画好了,放进资料库;人在别的页面也照样存。
    pub(super) fn made(&mut self, made: Vec<PathBuf>, error: Option<String>, cx: &mut Cx<'_>) {
        self.shelf.making = false;
        let count = made.len();
        self.library.avatars.extend(made);
        let saved = self.write_library(cx);
        if saved.is_ok() && count > 0 {
            cx.log.push(Level::Success, format!("资料库加了 {count} 张随机头像"));
        }
        // 翻到最后一页,看得到新画的
        self.shelf.page = usize::MAX;
        if let Some(error) = error.or(saved.err()) {
            cx.log.push(Level::Error, &error);
            self.shelf.problem = error;
        }
    }

    /// 右上角的导入按钮。
    fn imports(&mut self, ui: &mut Ui<'_>) {
        let field = self.shelf.field;
        match field {
            NAME | SUMMARY => {
                if ui.button("从 TXT 导入…").icon(IconName::Upload).outline().clicked() {
                    ui.show_file_dialog(TXT, FileDialog::open_file().title("选 TXT 文件").filter("TXT", &["txt"]));
                }
                if ui.button("添加 / 编辑…").icon(IconName::Edit).outline().clicked() {
                    self.open_list(ui, field == SUMMARY);
                }
                if ui.button("随机生成…").icon(IconName::Sparkle).primary().clicked() {
                    ui.open_dialog(MAKE);
                }
            }
            AVATAR => {
                self.picture_buttons(ui, false);
                let button = ui.button("随机生成…").icon(IconName::Sparkle).primary();
                if button.loading(self.shelf.making).clicked() && !self.shelf.making {
                    ui.open_dialog(MAKE);
                }
            }
            _ => {}
        }
    }

    fn shelf_body(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let field = self.shelf.field;
        if field == COUNTRY {
            self.country_picker(ui, cx);
        }
        if !self.shelf.problem.is_empty() {
            ui.alert(&self.shelf.problem).danger();
        }
        let all = items(&self.library, field);
        if all.is_empty() {
            let (icon, hint) = match field {
                NAME => (IconName::User, "点「随机生成」来一批，也可以自己粘贴或从 TXT 导入，一行一个，最多 32 个字。"),
                SUMMARY => (
                    IconName::Edit,
                    "点「随机生成」来一批，也可以自己粘贴或从 TXT 导入，一行一条，要换行的地方写 \\n。",
                ),
                AVATAR => {
                    (IconName::Image, "点「随机生成」让软件画一批，或者选一个放头像的文件夹，支持 JPG、PNG、WebP。")
                }
                _ => (IconName::Globe, "在上面选几个国家/地区。"),
            };
            ui.empty(format_args!("资料库里还没有{}", LABELS[field])).icon(icon).description(hint).children(|_| {});
            return;
        }
        self.shelf.picked.retain(|item| all.contains(item));
        self.shelf_bar(ui, &all);
        let search = self.shelf.search.trim().to_lowercase();
        let found: Vec<&str> = all
            .iter()
            .map(String::as_str)
            .filter(|item| search.is_empty() || label(field, item).to_lowercase().contains(&search))
            .collect();
        if found.is_empty() {
            ui.empty("没有符合条件的").icon(IconName::Search).children(|_| {});
        } else if field == AVATAR {
            self.gallery(ui, cx, &found);
        } else {
            self.shelf_table(ui, &found);
        }
    }

    fn country_picker(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let options: Vec<(String, String)> =
            countries().iter().map(|(code, name)| ((*code).to_owned(), format!("{name} {code}"))).collect();
        let picked = ui.multi_combobox(&mut self.library.countries, &options);
        if picked.placeholder("选几个国家/地区，分给各个账号").w_fill().changed() {
            self.save_library(ui, cx);
        }
    }

    fn shelf_bar(&mut self, ui: &mut Ui<'_>, all: &[String]) {
        let shelf = &mut self.shelf;
        let mut ask = None;
        ui.row().w_fill().h(32).gap(8).items_center().children(|ui| {
            let hint = if shelf.field == AVATAR { "搜索文件名" } else { "搜索" };
            let input = ui.text_input(&mut shelf.search).placeholder(hint).icon(IconName::Search);
            if input.clearable().w(220).changed() {
                shelf.page = 0;
                // 看不见的不能跟着删
                shelf.picked.clear();
            }
            ui.spacer();
            if shelf.picked.is_empty() {
                if ui.button("清空").icon(IconName::Trash).small().ghost().clicked() {
                    ask = Some(all.iter().cloned().collect());
                }
                return;
            }
            ui.text(format_args!("已选 {}", shelf.picked.len())).muted();
            if ui.button("取消选择").small().ghost().clicked() {
                shelf.picked.clear();
            }
            if ui.button("删除所选").icon(IconName::Trash).small().outline().clicked() {
                ask = Some(shelf.picked.clone());
            }
        });
        if let Some(items) = ask {
            self.ask_remove(ui, items);
        }
    }

    fn ask_remove(&mut self, ui: &mut Ui<'_>, items: BTreeSet<String>) {
        self.shelf.removing = items;
        ui.open_dialog(REMOVE);
    }

    fn shelf_table(&mut self, ui: &mut Ui<'_>, found: &[&str]) {
        let field = self.shelf.field;
        let mut selected = to_rows(&self.shelf.picked, found);
        let mut remove = None;
        let columns = [TableColumn::new(LABELS[field]).w_fill(), TableColumn::new("").w(48).align(Align::End)];
        let table = ui.table(&columns, found.len()).row_height(36).h_fill().selection(&mut selected);
        let changed = table
            .show(|line, index| {
                line.text(label(field, found[index])).truncate();
                line.cell(|ui| {
                    if icon_button(ui, IconName::Trash, "删除", true) {
                        remove = Some(BTreeSet::from([found[index].to_owned()]));
                    }
                });
            })
            .response()
            .changed();
        if changed {
            self.shelf.picked = to_ids(&selected, found);
        }
        if let Some(items) = remove {
            self.ask_remove(ui, items);
        }
    }

    fn gallery(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, found: &[&str]) {
        let pages = found.len().div_ceil(PER_PAGE);
        self.shelf.page = self.shelf.page.min(pages - 1);
        let shown: Vec<&str> = found.iter().skip(self.shelf.page * PER_PAGE).take(PER_PAGE).copied().collect();
        self.need_thumbs(cx, shown.iter().map(PathBuf::from).collect());
        let mut clicked = None;
        ui.scroll().fill().children(|ui| {
            ui.flow().w_fill().gap(10).children(|ui| {
                let (accent, danger) = (ui.theme().accent, ui.theme().danger);
                for item in shown {
                    let picture = self.thumbs.get(&PathBuf::from(item)).and_then(Option::as_ref);
                    let name = label(AVATAR, item);
                    let tip = match picture {
                        Some(Err(error)) => error.clone(),
                        _ => name.clone(),
                    };
                    let picked = self.shelf.picked.contains(item);
                    let card = |ui: &mut Ui<'_>| {
                        ui.column().w(92).p(6).gap(4).items_center().children(|ui| {
                            match picture {
                                Some(Err(_)) => {
                                    ui.row().w(72).h(72).items_center().justify_center().children(|ui| {
                                        ui.icon(IconName::Warning).text_color(danger);
                                    });
                                }
                                _ => thumb(ui, picture.and_then(|picture| picture.as_ref().ok()), 72.0, ""),
                            }
                            ui.row().max_w(80).gap(3).items_center().children(|ui| {
                                if picked {
                                    ui.icon(IconName::Check).size(12).text_color(accent);
                                    ui.text(name).text_sm().text_color(accent).truncate();
                                } else {
                                    ui.text(name).text_sm().muted().truncate();
                                }
                            });
                        });
                    };
                    if pressable(ui, tip, card).clicked() {
                        clicked = Some(item.to_owned());
                    }
                }
            });
        });
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text("点一下选中，再点取消。").text_sm().muted();
            ui.pagination(&mut self.shelf.page, pages);
        });
        if let Some(item) = clicked
            && !self.shelf.picked.remove(&item)
        {
            self.shelf.picked.insert(item);
        }
    }

    fn shelf_remove_dialog(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let field = self.shelf.field;
        let count = self.shelf.removing.len();
        let note = if field == AVATAR {
            "只从资料库拿掉，电脑上的图片文件不会删。"
        } else {
            "删掉后要重新导入才有。已经改好的账号不受影响。"
        };
        let confirmed = ui
            .alert_dialog(REMOVE, format_args!("从资料库删除 {count} {}{}？", unit(field), LABELS[field]))
            .description(note)
            .confirm("删除")
            .cancel("取消")
            .danger()
            .confirmed();
        if confirmed {
            let wanted = std::mem::take(&mut self.shelf.removing);
            self.take_out(field, &wanted);
            self.shelf.picked.clear();
            self.save_library(ui, cx);
        }
    }
}

#[cfg(test)]
impl ProfilePage {
    pub fn show_field(&mut self, field: usize) {
        self.shelf = Shelf { field, ..Shelf::default() };
    }

    pub fn stock(&self) -> [usize; 4] {
        plan::stock(&self.library)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taking_out_keeps_the_place_in_line() {
        let mut page = ProfilePage::default();
        page.library.names = ["甲", "乙", "丙", "丁"].map(str::to_owned).into();
        page.library.next[NAME] = 2;
        page.fills[NAME].start = 3;
        page.take_out(NAME, &BTreeSet::from(["甲".to_owned(), "丁".to_owned()]));
        assert_eq!(page.library.names, ["乙", "丙"]);
        assert_eq!((page.library.next[NAME], page.fills[NAME].start), (1, 2), "下一个还是丙");
        page.take_out(NAME, &BTreeSet::from(["丙".to_owned()]));
        assert_eq!((page.library.next[NAME], page.fills[NAME].start), (0, 1), "后面没有了,从头开始");
        page.take_out(NAME, &BTreeSet::from(["乙".to_owned()]));
        assert_eq!((page.library.names.len(), page.fills[NAME].start), (0, 1));
    }
}
