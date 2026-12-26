//! 代理管理:代理池、代理组、检测。

use std::collections::{BTreeSet, HashSet};

use chrono::{Local, TimeZone};
use cpui::{Align, Color, IconName, TableColumn, Ui};
use store::proxies::{Binding, CheckStatus, Kind, Protocol, Proxy};

use super::accounts::{icon_button, tick};
use super::{Cx, footer, stat, to_ids, to_rows};

const ALL: &str = "*";
const COLORS: [(&str, u32); 8] = [
    ("amber", 0xf5_9e0b),
    ("blue", 0x3b_82f6),
    ("green", 0x22_c55e),
    ("red", 0xef_4444),
    ("violet", 0x8b_5cf6),
    ("cyan", 0x06_b6d4),
    ("pink", 0xec_4899),
    ("gray", 0x6b_7280),
];
const PROTOCOLS: [(Protocol, &str); 2] = [(Protocol::Http, "HTTP"), (Protocol::Https, "HTTPS")];

enum Act {
    Edit(Box<Proxy>),
    Check(Vec<Proxy>),
    Enable(String, bool),
    Remove(BTreeSet<String>),
}

pub struct ProxiesPage {
    search: String,
    group: String,
    picked: BTreeSet<String>,
    checking: HashSet<String>,
    form: Proxy,
    form_groups: BTreeSet<String>,
    import_text: String,
    error: String,
    removing: BTreeSet<String>,
    /// 正在改的代理组;id 为空是新建
    group_form: Option<(String, String, String)>,
}

impl Default for ProxiesPage {
    fn default() -> Self {
        Self {
            search: String::new(),
            group: ALL.to_owned(),
            picked: BTreeSet::new(),
            checking: HashSet::new(),
            form: Proxy::default(),
            form_groups: BTreeSet::new(),
            import_text: String::new(),
            error: String::new(),
            removing: BTreeSet::new(),
            group_form: None,
        }
    }
}

fn color_of(name: &str) -> Color {
    let known = COLORS.iter().find(|(known, _)| *known == name).unwrap_or(&COLORS[7]);
    Color::hex(known.1)
}

fn dot(ui: &mut Ui<'_>, color: Color) {
    ui.column().w(10).h(10).rounded_full().bg(color).children(|_| {});
}

impl ProxiesPage {
    pub fn checked(&mut self, id: &str) {
        self.checking.remove(id);
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        self.picked.retain(|id| cx.data.proxies.find(id).is_some());
        if self.group != ALL && !cx.data.proxies.groups.iter().any(|group| group.id == self.group) {
            ALL.clone_into(&mut self.group);
        }
        let mut act = None;
        ui.column().fill().p(24).gap(14).children(|ui| {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.title("代理管理");
                ui.spacer();
                if ui.button("代理组").icon(IconName::Folder).outline().clicked() {
                    ui.open_dialog("proxy-groups");
                }
                if ui.button("批量导入").icon(IconName::Upload).outline().clicked() {
                    self.open_form(ui, "proxy-import", Proxy::default());
                }
                if ui.button("添加代理").icon(IconName::Plus).primary().clicked() {
                    self.open_form(ui, "proxy", Proxy::default());
                }
            });
            if cx.data.proxies.proxies.is_empty() {
                ui.empty("还没有代理")
                    .icon(IconName::Globe)
                    .description("没有代理时所有账号都直连 Steam。支持 HTTP 和 HTTPS 代理，只有 Steam 的流量走代理。")
                    .children(|_| {});
                return;
            }
            stats(ui, cx);
            self.filters(ui, cx, &mut act);
            self.table(ui, cx, &mut act);
            footer(ui, "没单独绑定的账号自动从启用的代理里分，软件开着时同一个账号一直用同一个");
        });
        self.proxy_dialog(ui, cx);
        self.import_dialog(ui, cx);
        self.groups_dialog(ui, cx);
        self.remove_dialog(ui, cx);
        match act {
            Some(Act::Edit(proxy)) => self.open_form(ui, "proxy", *proxy),
            Some(Act::Check(proxies)) => {
                let fresh: Vec<Proxy> =
                    proxies.into_iter().filter(|proxy| self.checking.insert(proxy.id.clone())).collect();
                cx.core.check_proxies(fresh);
            }
            Some(Act::Enable(id, on)) => {
                cx.change_proxies(ui, |config| {
                    if let Some(proxy) = config.proxies.iter_mut().find(|proxy| proxy.id == id) {
                        proxy.enabled = on;
                    }
                    Ok(())
                });
            }
            Some(Act::Remove(ids)) => {
                self.removing = ids;
                ui.open_dialog("remove-proxies");
            }
            None => {}
        }
    }

    fn open_form(&mut self, ui: &mut Ui<'_>, dialog: &str, proxy: Proxy) {
        self.form_groups = proxy.group_ids.iter().cloned().collect();
        self.form = proxy;
        self.error.clear();
        ui.open_dialog(dialog);
    }

    fn filters(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>, act: &mut Option<Act>) {
        let config = &cx.data.proxies;
        let mut groups = vec![(ALL.to_owned(), "全部代理组".to_owned())];
        groups.extend(config.groups.iter().map(|group| (group.id.clone(), group.name.clone())));
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text_input(&mut self.search).placeholder("搜索地址或备注").icon(IconName::Search).clearable().w(220);
            ui.select(&mut self.group, &groups).w(150);
            ui.spacer();
            if !self.picked.is_empty() {
                ui.text(format_args!("已选 {}", self.picked.len())).muted();
                if ui.button("删除").icon(IconName::Trash).small().outline().clicked() {
                    *act = Some(Act::Remove(self.picked.clone()));
                }
            }
            let label = if self.picked.is_empty() { "检测全部" } else { "检测所选" };
            let busy = !self.checking.is_empty();
            if ui.button(label).icon(IconName::Refresh).small().outline().loading(busy).clicked() && !busy {
                let wanted = |proxy: &&Proxy| self.picked.is_empty() || self.picked.contains(&proxy.id);
                *act = Some(Act::Check(config.proxies.iter().filter(wanted).cloned().collect()));
            }
        });
    }

    fn table(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>, act: &mut Option<Act>) {
        let config = &cx.data.proxies;
        let search = self.search.trim().to_lowercase();
        let rows: Vec<&Proxy> = config
            .proxies
            .iter()
            .filter(|proxy| {
                (self.group == ALL || proxy.group_ids.contains(&self.group))
                    && (search.is_empty()
                        || proxy.address().to_lowercase().contains(&search)
                        || proxy.notes.to_lowercase().contains(&search))
            })
            .collect();
        if rows.is_empty() {
            ui.empty("没有符合条件的代理").icon(IconName::Search).children(|_| {});
            return;
        }
        let ids: Vec<&str> = rows.iter().map(|proxy| proxy.id.as_str()).collect();
        let mut selected = to_rows(&self.picked, &ids);
        let slots = cx.core.slots();
        let columns = [
            TableColumn::new("地址").w_fill(),
            TableColumn::new("类型").w(92),
            TableColumn::new("代理组").w(90),
            TableColumn::new("检测").w(84),
            TableColumn::new("出口").w(150),
            TableColumn::new("账号").w(48).align(Align::End),
            TableColumn::new("启用").w(52),
            TableColumn::new("").w(96).align(Align::End),
        ];
        let table = ui.table(&columns, rows.len()).row_height(40).h_fill().selection(&mut selected);
        let changed = table
            .show(|line, index| {
                let proxy = rows[index];
                line.text(proxy.address()).truncate();
                let kind = match proxy.kind {
                    Kind::Static => "静态".to_owned(),
                    Kind::Rotating if proxy.is_sticky() => format!("轮换 {} IP", proxy.pool_size),
                    Kind::Rotating => "轮换".to_owned(),
                };
                line.text(kind).muted();
                line.cell(|ui| {
                    ui.row().gap(4).items_center().children(|ui| {
                        for group in config.groups.iter().filter(|group| proxy.group_ids.contains(&group.id)) {
                            dot(ui, color_of(&group.color));
                            ui.text(&group.name).text_sm().truncate();
                        }
                    });
                });
                let check = proxy.check.as_ref();
                line.cell(|ui| {
                    if self.checking.contains(&proxy.id) {
                        ui.badge("检测中").primary();
                        return;
                    }
                    let when = check
                        .and_then(|check| Local.timestamp_millis_opt(check.checked_at).single())
                        .map(|at| at.format("%m-%d %H:%M 检测").to_string())
                        .unwrap_or_default();
                    match check {
                        None => drop(ui.badge("没测过")),
                        Some(check) if check.status == CheckStatus::Healthy => {
                            drop(ui.badge(format_args!("{} ms", check.latency_ms)).success().tooltip(when));
                        }
                        Some(check) => {
                            drop(ui.badge("不通").danger().tooltip(format_args!("{}\n{when}", check.error)));
                        }
                    }
                });
                match check.filter(|check| !check.ip.is_empty()) {
                    Some(check) if check.ips.len() > 1 => {
                        line.text(format_args!("{} 等 {} 个 {}", check.ip, check.ips.len(), check.country)).truncate()
                    }
                    Some(check) => line.text(format_args!("{} {}", check.ip, check.country)).truncate(),
                    None => line.text("—").muted(),
                };
                line.text(slots.values().filter(|slot| slot.proxy_id == proxy.id).count());
                line.cell(|ui| {
                    let mut on = proxy.enabled;
                    if ui.switch(&mut on, "").aria_label("启用").changed() {
                        *act = Some(Act::Enable(proxy.id.clone(), on));
                    }
                });
                line.cell(|ui| {
                    ui.row().gap(2).children(|ui| {
                        if icon_button(ui, IconName::Refresh, "检测", !self.checking.contains(&proxy.id)) {
                            *act = Some(Act::Check(vec![proxy.clone()]));
                        }
                        if icon_button(ui, IconName::Edit, "编辑", true) {
                            *act = Some(Act::Edit(Box::new(proxy.clone())));
                        }
                        if icon_button(ui, IconName::Trash, "删除", true) {
                            *act = Some(Act::Remove(BTreeSet::from([proxy.id.clone()])));
                        }
                    });
                });
            })
            .response()
            .changed();
        if changed {
            self.picked = to_ids(&selected, &ids);
        } else {
            self.picked.retain(|id| ids.contains(&id.as_str()));
        }
    }

    /// 单个和批量共用的设置:类型、IP 数、限速、代理组。
    fn shared_fields(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>) {
        let form = &mut self.form;
        ui.field("类型").children(|ui| {
            ui.segmented(&mut form.kind).children(|kinds| {
                kinds.item(Kind::Static, "静态 IP");
                kinds.item(Kind::Rotating, "轮换 IP");
            });
        });
        if form.kind == Kind::Rotating {
            ui.field("IP 数量")
                .description("填了就给每个账号固定一个 IP：地址或用户名里用 {n} 写编号的位置，webshare 的 -rotate 会自动换。0 为每次连接都换。")
                .children(|ui| {
                    ui.number_input(&mut form.pool_size, 0..=100_000);
                });
        }
        ui.field("每分钟最多登录几次").description("超过就排队，0 为不限。").children(|ui| {
            ui.number_input(&mut form.logins_per_minute, 0..=10_000);
        });
        if !cx.data.proxies.groups.is_empty() {
            ui.field("代理组").children(|ui| {
                ui.flow().w_fill().gap(10).children(|ui| {
                    for group in &cx.data.proxies.groups {
                        tick(ui, &mut self.form_groups, &group.id, &group.name);
                    }
                });
            });
        }
        if !self.error.is_empty() {
            ui.alert(&self.error).danger();
        }
    }

    fn proxy_dialog(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let mut save = false;
        let title = if self.form.id.is_empty() { "添加代理" } else { "编辑代理" };
        ui.dialog("proxy").title(title).children(|ui| {
            ui.column().w(460).gap(12).children(|ui| {
                let form = &mut self.form;
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.field("协议").children(|ui| {
                        ui.select(&mut form.protocol, &PROTOCOLS).w(100);
                    });
                    ui.field("主机").children(|ui| {
                        ui.text_input(&mut form.host).placeholder("proxy.example.com").w(220);
                    });
                    ui.field("端口").children(|ui| {
                        ui.number_input(&mut form.port, 0..=u16::MAX);
                    });
                });
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.field("用户名").children(|ui| {
                        ui.text_input(&mut form.username).w(220);
                    });
                    ui.field("密码").children(|ui| {
                        ui.text_input(&mut form.password).password().revealable().w(220);
                    });
                });
                ui.field("备注").children(|ui| {
                    ui.text_input(&mut form.notes).w_fill();
                });
                self.shared_fields(ui, cx);
            });
            save = buttons(ui, "proxy", "保存");
        });
        if save {
            let mut proxy = self.form.clone();
            proxy.group_ids = self.form_groups.iter().cloned().collect();
            let result = {
                let store = cx.core.store();
                store.proxies().and_then(|mut config| {
                    // 表单打开期间开关可能被拨过
                    if let Some(current) = config.find(&proxy.id) {
                        proxy.enabled = current.enabled;
                        proxy.check.clone_from(&current.check);
                    }
                    config.save_proxy(proxy)?;
                    store.set_proxies(&config)
                })
            };
            match result {
                Ok(()) => {
                    cx.reload();
                    ui.close_dialog("proxy");
                    cx.done(ui, "代理已保存");
                }
                Err(error) => self.error = error.to_string(),
            }
        }
        if !ui.is_dialog_open("proxy") && !ui.is_dialog_open("proxy-import") {
            self.form = Proxy::default();
        }
    }

    fn import_dialog(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let mut save = false;
        ui.dialog("proxy-import").title("批量导入代理").children(|ui| {
            ui.column().w(464).gap(12).children(|ui| {
                ui.text("每行一个：host:port、host:port:用户名:密码，或 http://用户名:密码@host:port。").muted();
                ui.text_input(&mut self.import_text).multiline(7).max_rows(10).mono().w_fill();
                self.shared_fields(ui, cx);
            });
            save = buttons(ui, "proxy-import", "导入");
        });
        if save {
            let mut template = self.form.clone();
            template.group_ids = self.form_groups.iter().cloned().collect();
            let text = std::mem::take(&mut self.import_text);
            if let Some(result) = cx.change_proxies(ui, |config| config.import(&text, &template)) {
                if result.errors.is_empty() {
                    ui.close_dialog("proxy-import");
                } else {
                    let lines: Vec<String> =
                        result.errors.iter().take(8).map(|(line, error)| format!("第 {line} 行：{error}")).collect();
                    self.error = lines.join("\n");
                    // 只留下没导进去的行,改了可以直接再导
                    let failed: Vec<&str> =
                        result.errors.iter().filter_map(|(line, _)| text.lines().nth(line - 1)).collect();
                    self.import_text = failed.join("\n");
                }
                cx.done(ui, format!("新增 {} 个代理，跳过 {} 个重复的", result.added, result.duplicates));
            }
        }
        if !ui.is_dialog_open("proxy-import") {
            self.import_text = String::new();
        }
    }

    fn remove_dialog(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let bound = cx
            .data
            .proxies
            .accounts
            .values()
            .filter(|binding| match binding {
                Binding::Bind { proxy_ids, .. } => proxy_ids.iter().any(|id| self.removing.contains(id)),
                Binding::Direct => false,
            })
            .count();
        let note = if bound > 0 {
            format!("有 {bound} 个账号绑定了它们。绑定的代理都删掉后，账号会改用代理池，池里没有代理时直连。")
        } else {
            "没有账号单独绑定它们。".to_owned()
        };
        let confirmed = ui
            .alert_dialog("remove-proxies", format_args!("删除 {} 个代理？", self.removing.len()))
            .description(note)
            .confirm("删除")
            .cancel("取消")
            .danger()
            .confirmed();
        if confirmed {
            let ids = std::mem::take(&mut self.removing);
            cx.change_proxies(ui, |config| {
                config.remove_proxies(&ids);
                Ok(())
            });
        }
    }

    fn groups_dialog(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let (mut save, mut remove, mut link) = (false, None, None);
        ui.dialog("proxy-groups").title("代理组").children(|ui| {
            ui.column().w(464).gap(12).children(|ui| match &mut self.group_form {
                Some((id, name, color)) => {
                    ui.field("名字").children(|ui| {
                        ui.text_input(name).w_fill().autofocus();
                    });
                    ui.field("颜色").children(|ui| {
                        ui.row().gap(8).children(|ui| {
                            for (key, _) in COLORS {
                                let on = color == key;
                                let ring = if on { ui.theme().foreground } else { ui.theme().border };
                                let swatch = ui.canvas(24, 24).focusable().aria_label(key).paint(|p| {
                                    p.rounded(cpui::Rect::new(0.0, 0.0, 24.0, 24.0), 12.0, ring);
                                    p.rounded(cpui::Rect::new(2.0, 2.0, 20.0, 20.0), 10.0, color_of(key));
                                });
                                if swatch.clicked() {
                                    key.clone_into(color);
                                }
                            }
                        });
                    });
                    if !id.is_empty() && !cx.data.groups.is_empty() {
                        ui.field("给这些账户分组用").description("里面没单独设置代理的账号会用这个代理组。").children(
                            |ui| {
                                ui.flow().w_fill().gap(10).children(|ui| {
                                    for group in &cx.data.groups {
                                        let linked = cx.data.proxies.account_groups.get(&group.id);
                                        let mut on = linked.is_some_and(|linked| linked.contains(id));
                                        if ui.checkbox(&mut on, &group.name).changed() {
                                            link = Some((group.id.clone(), id.clone(), on));
                                        }
                                    }
                                });
                            },
                        );
                    }
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.spacer();
                        if ui.button("返回").outline().clicked() {
                            save = false;
                            remove = Some(String::new());
                        }
                        if ui.button("保存").primary().disabled(name.trim().is_empty()).clicked() {
                            save = true;
                        }
                    });
                }
                None => {
                    for group in &cx.data.proxies.groups {
                        let count =
                            cx.data.proxies.proxies.iter().filter(|proxy| proxy.group_ids.contains(&group.id)).count();
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            dot(ui, color_of(&group.color));
                            ui.text(&group.name).truncate();
                            ui.text(format_args!("{count} 个代理")).text_sm().muted();
                            ui.spacer();
                            if icon_button(ui, IconName::Edit, "编辑", true) {
                                self.group_form = Some((group.id.clone(), group.name.clone(), group.color.clone()));
                            }
                            if icon_button(ui, IconName::Trash, "删除代理组（代理保留）", true) {
                                remove = Some(group.id.clone());
                            }
                        });
                    }
                    if ui.button("新建代理组").icon(IconName::Plus).outline().clicked() {
                        let color = COLORS[cx.data.proxies.groups.len() % COLORS.len()].0;
                        self.group_form = Some((String::new(), String::new(), color.to_owned()));
                    }
                }
            });
        });
        if save
            && let Some((id, name, color)) = &self.group_form
            && cx.change_proxies(ui, |config| config.save_group(id, name, color)).is_some()
        {
            self.group_form = None;
        }
        if let Some((account_group, id, on)) = link {
            cx.change_proxies(ui, |config| {
                let mut linked = config.account_groups.get(&account_group).cloned().unwrap_or_default();
                linked.retain(|other| *other != id);
                if on {
                    linked.push(id);
                }
                config.link_account_group(&account_group, linked);
                Ok(())
            });
        }
        match remove {
            Some(id) if id.is_empty() => self.group_form = None,
            Some(id) => {
                cx.change_proxies(ui, |config| {
                    config.remove_group(&id);
                    Ok(())
                });
            }
            None => {}
        }
        if !ui.is_dialog_open("proxy-groups") {
            self.group_form = None;
        }
    }
}

fn stats(ui: &mut Ui<'_>, cx: &Cx<'_>) {
    let proxies = &cx.data.proxies.proxies;
    let count = |status: Option<CheckStatus>| {
        proxies.iter().filter(|proxy| proxy.check.as_ref().map(|check| check.status) == status).count()
    };
    ui.flow().w_fill().gap(8).children(|ui| {
        stat(ui, "代理", proxies.len());
        stat(ui, "已启用", proxies.iter().filter(|proxy| proxy.enabled).count());
        stat(ui, "能用", count(Some(CheckStatus::Healthy)));
        stat(ui, "不通", count(Some(CheckStatus::Unreachable)));
        stat(ui, "没测过", count(None));
        stat(ui, "用着的账号", cx.core.slots().len());
    });
}

fn buttons(ui: &mut Ui<'_>, dialog: &str, label: &str) -> bool {
    ui.row().w_fill().gap(8).children(|ui| {
        ui.spacer();
        if ui.button("取消").outline().clicked() {
            ui.close_dialog(dialog);
        }
        ui.button(label).primary().clicked()
    })
}
