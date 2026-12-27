//! 账户分组:列表,和单个分组的编辑页(改名、关联代理组、添加和移出账户)。

use std::collections::BTreeSet;

use cpui::{Align, IconName, Side, TableColumn, Ui};

use super::{Act, View, found, status_badge};
use crate::core::Row;
use crate::pages::{Cx, footer, icon_button, pressable, tick};

const ADD: &str = "add-accounts";
const ALL: &str = "*";

/// 「添加账户到…」窗口。
#[derive(Default)]
struct Adding {
    /// 只看哪个分组的;`ALL` 不限,空是未分组
    from: String,
    search: String,
    picked: BTreeSet<String>,
    pasting: bool,
    text: String,
    /// 粘贴列表的结果,和要不要用警告色
    result: (String, bool),
}

#[derive(Default)]
pub struct Groups {
    search: String,
    name: String,
    /// 关联的代理组
    links: BTreeSet<String>,
    member_search: String,
    picked: BTreeSet<String>,
    adding: Adding,
}

/// 粘贴的列表拆成一个个账号名或 SteamID,小写,去重。
fn names_in(text: &str) -> Vec<String> {
    let separator = |c: char| c.is_whitespace() || matches!(c, ',' | '，' | ';' | '；' | '、');
    let mut names = Vec::new();
    for name in text.split(separator).filter(|name| !name.is_empty()).map(str::to_lowercase) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

impl Adding {
    /// 粘贴的账号里,能加的选上,其余的说明原因。
    fn apply(&mut self, rows: &[Row], group: &str) {
        let names = names_in(&self.text);
        if names.is_empty() {
            self.result = ("先粘贴账号名或 SteamID".to_owned(), true);
            return;
        }
        let (mut added, mut inside, mut unknown) = (0, 0, Vec::new());
        for name in names {
            match rows.iter().find(|row| row.key == name || row.steam_id == name) {
                None => unknown.push(name),
                Some(row) if row.group_id == group => inside += 1,
                Some(row) => {
                    added += 1;
                    self.picked.insert(row.key.clone());
                }
            }
        }
        let mut parts = vec![format!("选上 {added} 个")];
        if inside > 0 {
            parts.push(format!("{inside} 个已经在这个分组里"));
        }
        if !unknown.is_empty() {
            let shown = unknown.iter().take(5).map(String::as_str).collect::<Vec<_>>().join("、");
            let more = if unknown.len() > 5 { "…" } else { "" };
            parts.push(format!("没找到 {} 个：{shown}{more}", unknown.len()));
        }
        self.result = (parts.join("，"), !unknown.is_empty());
    }
}

impl Groups {
    /// 打开编辑页时填上现在的设置。
    pub fn edit(&mut self, cx: &Cx<'_>, id: &str) {
        cx.group_name(id).clone_into(&mut self.name);
        self.links = linked(cx, id);
        self.member_search.clear();
        self.picked.clear();
    }

    pub fn list(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, act: &mut Option<Act>) {
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(format_args!("共 {} 个分组", cx.data.groups.len())).muted();
            ui.spacer();
            let search = ui.text_input(&mut self.search).placeholder("请输入关键词").icon(IconName::Search);
            search.clearable().small().w(240);
        });
        let search = self.search.trim().to_lowercase();
        let shown: Vec<usize> =
            (0..cx.data.groups.len()).filter(|at| cx.data.groups[*at].name.to_lowercase().contains(&search)).collect();
        if shown.is_empty() {
            let text = if search.is_empty() {
                "还没有分组，点右上角「创建账户分组」"
            } else {
                "没有匹配的分组"
            };
            ui.empty(text).icon(IconName::Folder).children(|_| {});
            return;
        }
        let columns = [
            TableColumn::new("名称").w_fill(),
            TableColumn::new("账户").w(80),
            TableColumn::new("代理组").w(220),
            TableColumn::new("顺序").w(72),
            TableColumn::new("").w(72).align(Align::End),
        ];
        let last = cx.data.groups.len() - 1;
        let mut moved = None;
        ui.table(&columns, shown.len()).row_height(40).h_fill().selected(&mut None).show(|line, index| {
            let at = shown[index];
            let group = &cx.data.groups[at];
            line.cell(|ui| {
                let open = pressable(ui, "编辑：改名、添加和移出账户", |ui| {
                    ui.text(&group.name).font_medium().truncate();
                });
                if open.clicked() {
                    *act = Some(Act::Go(View::Group(group.id.clone())));
                }
            });
            line.text(cx.data.rows.iter().filter(|row| row.group_id == group.id).count());
            line.cell(|ui| {
                let links = linked(cx, &group.id);
                if links.is_empty() {
                    ui.text("无").muted();
                    return;
                }
                ui.row().gap(4).children(|ui| {
                    for proxies in cx.data.proxies.groups.iter().filter(|proxies| links.contains(&proxies.id)) {
                        ui.badge(&proxies.name);
                    }
                });
            });
            line.cell(|ui| {
                ui.row().gap(0).children(|ui| {
                    if icon_button(ui, IconName::ArrowUp, "上移一位", at > 0 && search.is_empty()) {
                        moved = Some((group.id.clone(), true));
                    }
                    if icon_button(ui, IconName::ArrowDown, "下移一位", at < last && search.is_empty()) {
                        moved = Some((group.id.clone(), false));
                    }
                });
            });
            line.cell(|ui| {
                ui.row().gap(0).children(|ui| {
                    if icon_button(ui, IconName::Edit, "编辑：改名、添加和移出账户", true) {
                        *act = Some(Act::Go(View::Group(group.id.clone())));
                    }
                    if icon_button(ui, IconName::Trash, "删除分组（组里的账户不删，变成未分组）", true)
                    {
                        *act = Some(Act::RemoveGroup(group.id.clone()));
                    }
                });
            });
        });
        // 右下角留给运行日志的按钮
        footer(ui, "");
        if let Some((id, up)) = moved {
            cx.change(ui, |store| store.move_group(&id, up));
        }
    }

    pub fn editor(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, id: &str, act: &mut Option<Act>) {
        ui.column().w_fill().p(16).gap(8).bg_surface().bordered().rounded_lg().children(|ui| {
            ui.text("分组详情").font_semibold();
            ui.text("名称").text_sm();
            let entered = ui.text_input(&mut self.name).max_length(20).w(320).submitted();
            ui.text("代理组").text_sm();
            if cx.data.proxies.groups.is_empty() {
                ui.text("还没有代理组，到「代理管理」里建。").muted();
            }
            ui.flow().w_fill().gap(12).children(|ui| {
                for group in &cx.data.proxies.groups {
                    let count = cx.data.proxies.proxies.iter().filter(|proxy| proxy.group_ids.contains(&group.id));
                    tick(ui, &mut self.links, &group.id, &format!("{}（{} 个代理）", group.name, count.count()));
                }
            });
            let help = "此分组中的账户会通过这些代理组登录，效果与在账户上绑定代理组相同。账户上单独绑定的代理或代理组\
                        仍然生效，两套合在一起。留空则成员只用自己的绑定，没有就用代理池。";
            ui.text(help).text_sm().muted().w_fill();
            ui.row().gap(8).children(|ui| {
                let name = self.name.trim();
                let changed = name != cx.group_name(id) || self.links != linked(cx, id);
                let ready = !name.is_empty() && changed;
                if (ui.button("保存").primary().disabled(!ready).clicked() || entered) && ready {
                    self.save(ui, cx, id);
                }
                if ui.button("返回").outline().clicked() {
                    *act = Some(Act::Go(View::Groups));
                }
            });
        });
        self.members(ui, cx, id, act);
        self.add_sheet(ui, cx, id, act);
    }

    fn save(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, id: &str) {
        let name = self.name.trim().to_owned();
        if name != cx.group_name(id) && cx.change(ui, |store| store.rename_group(id, &name)).is_none() {
            return;
        }
        let links: Vec<String> = self.links.iter().cloned().collect();
        let linked_now = self.links == linked(cx, id)
            || cx
                .change_proxies(ui, |config| {
                    config.link_account_group(id, links);
                    Ok(())
                })
                .is_some();
        if linked_now {
            ui.toast("已保存").success();
        }
        self.name = name;
    }

    fn members(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>, id: &str, act: &mut Option<Act>) {
        let search = self.member_search.trim().to_lowercase();
        let all = cx.data.rows.iter().filter(|row| row.group_id == id);
        let rows: Vec<&Row> = all.clone().filter(|row| found(row, &search)).collect();
        self.picked.retain(|key| rows.iter().any(|row| row.key == *key));
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(format_args!("账户 {}", all.count())).font_semibold();
            if !rows.is_empty() {
                tick_all(ui, &mut self.picked, &rows);
            }
            if !self.picked.is_empty() {
                let accent = ui.theme().accent;
                ui.text(format_args!("已选 {} 个", self.picked.len())).font_semibold().text_color(accent);
                if ui.button("移出分组").small().danger().clicked() {
                    *act = Some(Act::Group(names_of(&rows, &self.picked), String::new()));
                }
            }
            ui.spacer();
            let input = ui.text_input(&mut self.member_search).placeholder("请输入关键词").icon(IconName::Search);
            input.clearable().small().w(200);
            if ui.button("添加账户").icon(IconName::Plus).small().primary().clicked() {
                self.adding = Adding::default();
                ui.open_dialog(ADD);
            }
        });
        if rows.is_empty() {
            let text = if search.is_empty() {
                "这个分组还没有账户，点「添加账户」"
            } else {
                "没有匹配的账户"
            };
            ui.empty(text).icon(IconName::Users).children(|_| {});
            return;
        }
        let columns = [
            TableColumn::new("").w(20),
            TableColumn::new("用户名").w_fill(),
            TableColumn::new("会话").w(96),
            TableColumn::new("SteamID").w(180),
            TableColumn::new("").w(32),
        ];
        ui.table(&columns, rows.len()).row_height(38).h_fill().selected(&mut None).show(|line, index| {
            let row = rows[index];
            line.cell(|ui| tick(ui, &mut self.picked, &row.key, ""));
            line.text(&row.name).font_medium();
            line.cell(|ui| status_badge(ui, cx.status(&row.key)));
            line.text(dash(&row.steam_id)).mono();
            line.cell(|ui| {
                if icon_button(ui, IconName::Close, "移出这个分组", true) {
                    *act = Some(Act::Group(vec![row.name.clone()], String::new()));
                }
            });
        });
        footer(ui, "");
    }

    fn add_sheet(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>, id: &str, act: &mut Option<Act>) {
        let form = &mut self.adding;
        let title = format!("添加账户到「{}」", cx.group_name(id));
        let width = 680.0_f32.min(ui.window_size().0 - 80.0);
        ui.sheet(ADD).title(title).side(Side::Right).size(width).children(|ui| {
            let others: Vec<&Row> = cx.data.rows.iter().filter(|row| row.group_id != id).collect();
            let count = |group: &str| others.iter().filter(|row| group == ALL || row.group_id == group).count();
            let mut options = vec![
                (ALL.to_owned(), format!("全部（{}）", count(ALL))),
                (String::new(), format!("未分组（{}）", count(""))),
            ];
            for group in cx.data.groups.iter().filter(|group| group.id != id) {
                options.push((group.id.clone(), format!("{}（{}）", group.name, count(&group.id))));
            }
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.select(&mut form.from, &options).small().w(170);
                let input = ui.text_input(&mut form.search).placeholder("搜索账号名或 SteamID").icon(IconName::Search);
                input.clearable().small().w_fill();
                if ui.button("粘贴列表").small().outline().clicked() {
                    form.pasting = !form.pasting;
                }
            });
            if form.pasting {
                let input = ui.text_input(&mut form.text).multiline(4).max_rows(6);
                input.placeholder("粘贴账号名或 SteamID，用空格、逗号或换行分隔").w_fill();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    if ui.button("选上匹配的").small().primary().clicked() {
                        form.apply(&cx.data.rows, id);
                    }
                    let (text, warn) = &form.result;
                    let color = if *warn { ui.theme().warning } else { ui.theme().muted_foreground };
                    ui.text(text).text_sm().text_color(color);
                });
            }
            let search = form.search.trim().to_lowercase();
            let shown = |row: &&&Row| (form.from == ALL || row.group_id == form.from) && found(row, &search);
            let rows: Vec<&Row> = others.iter().filter(shown).copied().collect();
            if rows.is_empty() {
                ui.empty("没有可以添加的账户").icon(IconName::Users).children(|_| {});
                ui.spacer();
            } else {
                tick_all(ui, &mut form.picked, &rows);
                let columns = [
                    TableColumn::new("").w(20),
                    TableColumn::new("账号").w_fill(),
                    TableColumn::new("当前分组").w(110),
                    TableColumn::new("状态").w(80),
                    TableColumn::new("SteamID").w(160),
                ];
                ui.table(&columns, rows.len()).row_height(38).h_fill().selected(&mut None).show(|line, index| {
                    let row = rows[index];
                    line.cell(|ui| tick(ui, &mut form.picked, &row.key, ""));
                    line.text(&row.name).font_medium();
                    line.text(dash(cx.group_name(&row.group_id)));
                    line.cell(|ui| status_badge(ui, cx.status(&row.key)));
                    line.text(dash(&row.steam_id)).mono().text_sm();
                });
            }
            let names = names_of(&others, &form.picked);
            let moving = others.iter().filter(|row| form.picked.contains(&row.key) && !row.group_id.is_empty()).count();
            if moving > 0 {
                ui.text(format_args!("有 {moving} 个现在在别的分组，添加后会移过来（一个账户只能在一个分组）。"))
                    .text_sm()
                    .muted();
            }
            // 右下角留给运行日志的按钮
            ui.row().w_fill().pr(48).gap(8).items_center().children(|ui| {
                ui.text(format_args!("已选 {} 个 · 共 {} 个可添加", names.len(), others.len())).muted();
                ui.spacer();
                if ui.button("取消").outline().clicked() {
                    ui.close_dialog(ADD);
                }
                let add = ui.button(format_args!("添加 {} 个", names.len())).primary().disabled(names.is_empty());
                if add.clicked() {
                    *act = Some(Act::Group(names, id.to_owned()));
                    ui.close_dialog(ADD);
                }
            });
        });
    }
}

fn linked(cx: &Cx<'_>, id: &str) -> BTreeSet<String> {
    cx.data.proxies.account_groups.get(id).map(|links| links.iter().cloned().collect()).unwrap_or_default()
}

fn names_of(rows: &[&Row], picked: &BTreeSet<String>) -> Vec<String> {
    rows.iter().filter(|row| picked.contains(&row.key)).map(|row| row.name.clone()).collect()
}

/// 勾上或去掉列出来的这些,其它的不动。
fn tick_all(ui: &mut Ui<'_>, picked: &mut BTreeSet<String>, rows: &[&Row]) {
    let count = rows.iter().filter(|row| picked.contains(&row.key)).count();
    let mut all = count == rows.len();
    let partly = count > 0 && !all;
    if ui.checkbox(&mut all, "全选").indeterminate(partly).changed() {
        for row in rows {
            if all {
                picked.insert(row.key.clone());
            } else {
                picked.remove(&row.key);
            }
        }
    }
}

fn dash(text: &str) -> &str {
    if text.is_empty() { "—" } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_lists_pick_what_matches() {
        let row = |key: &str, id: &str, group: &str| Row {
            key: key.into(),
            steam_id: id.into(),
            group_id: group.into(),
            ..Row::default()
        };
        let rows = [row("a", "7651", ""), row("b", "7652", "other"), row("c", "7653", "g")];
        let mut form = Adding { text: "A，7652\n c;nobody a".into(), ..Adding::default() };
        form.apply(&rows, "g");
        assert_eq!(form.picked, ["a", "b"].map(str::to_owned).into());
        assert_eq!(form.result, ("选上 2 个，1 个已经在这个分组里，没找到 1 个：nobody".into(), true));
        form.text = " , ".into();
        form.apply(&rows, "g");
        assert!(form.result.1);
    }
}
