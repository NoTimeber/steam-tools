//! 各个页面,和它们共用的东西。

pub mod accounts;
pub mod buygame;
pub mod inventory;
pub mod list;
pub mod market;
pub mod profile;
pub mod proxies;
pub mod purchase;
pub mod stock;
pub mod uu;

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use cpui::{CursorIcon, IconName, Rect, Response, Ui};
use store::account_key;
use store::proxies::{Binding, Candidates};

use crate::core::{Core, Gc, Row, Snapshot, Status};
use crate::log::{Level, Log};

/// 导入的文件最大多大;选错成大文件时不至于卡住
const FILE_MAX: u64 = 8 * 1024 * 1024;

/// 画页面时用到的东西。
pub struct Cx<'c> {
    pub core: &'c mut Core,
    pub data: &'c mut Snapshot,
    pub statuses: &'c HashMap<String, Status>,
    pub gcs: &'c HashMap<String, Gc>,
    pub log: &'c mut Log,
}

impl Cx<'_> {
    pub fn status(&self, key: &str) -> &Status {
        self.statuses.get(key).unwrap_or(&Status::Offline)
    }

    /// 不在线的一律算没连。
    pub fn gc(&self, key: &str) -> Gc {
        let online = *self.status(key) == Status::Online;
        self.gcs.get(key).copied().filter(|_| online).unwrap_or_default()
    }

    /// 改了数据之后重新读一遍。
    pub fn reload(&mut self) {
        match self.core.snapshot() {
            Ok(data) => *self.data = data,
            Err(error) => self.log.push(Level::Error, format!("读数据失败：{error}")),
        }
    }

    pub fn done(&mut self, ui: &mut Ui<'_>, text: impl Into<String>) {
        let text = text.into();
        ui.toast(&text).success();
        self.log.push(Level::Success, text);
    }

    pub fn failed(&mut self, ui: &mut Ui<'_>, text: impl Into<String>) {
        let text = text.into();
        ui.toast(&text).danger();
        self.log.push(Level::Error, text);
    }

    /// 改数据:成功后重新读,失败就提示。返回结果。
    pub fn change<T>(&mut self, ui: &mut Ui<'_>, change: impl FnOnce(&store::Store) -> store::Result<T>) -> Option<T> {
        let result = change(&self.core.store());
        match result {
            Ok(value) => {
                self.reload();
                Some(value)
            }
            Err(error) => {
                self.failed(ui, error.to_string());
                None
            }
        }
    }

    pub fn change_proxies<T>(
        &mut self,
        ui: &mut Ui<'_>,
        change: impl FnOnce(&mut store::proxies::Config) -> store::Result<T>,
    ) -> Option<T> {
        self.change(ui, |store| {
            let mut config = store.proxies()?;
            let value = change(&mut config)?;
            store.set_proxies(&config)?;
            Ok(value)
        })
    }

    pub fn group_name(&self, id: &str) -> &str {
        self.data.groups.iter().find(|group| group.id == id).map_or("", |group| &group.name)
    }
}

/// 表格按行号选中,这边按 id 记:筛选、排序后选中的还是原来那些。
pub fn to_rows(picked: &BTreeSet<String>, ids: &[&str]) -> BTreeSet<usize> {
    ids.iter().enumerate().filter(|(_, id)| picked.contains(**id)).map(|(at, _)| at).collect()
}

pub fn to_ids(rows: &BTreeSet<usize>, ids: &[&str]) -> BTreeSet<String> {
    rows.iter().filter_map(|at| ids.get(*at)).map(|id| (*id).to_owned()).collect()
}

/// 名字按里面的数字大小比:user2 在 user10 前面。
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
        let (left, right) = (digits(a), digits(b));
        if left > 0 && right > 0 {
            let number = |text: &str, length: usize| text[..length].trim_start_matches('0').to_owned();
            let (x, y) = (number(a, left), number(b, right));
            let order = x.len().cmp(&y.len()).then_with(|| x.cmp(&y));
            if order != Ordering::Equal {
                return order;
            }
            (a, b) = (&a[left..], &b[right..]);
            continue;
        }
        let (mut rest_a, mut rest_b) = (a.chars(), b.chars());
        match (rest_a.next(), rest_b.next()) {
            (None, None) => return Ordering::Equal,
            (x, y) if x != y => return x.cmp(&y),
            _ => (a, b) = (rest_a.as_str(), rest_b.as_str()),
        }
    }
}

/// 读用户选的文本文件。
pub fn read_text(path: &PathBuf) -> Result<String, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let size = std::fs::metadata(path).map_err(|error| format!("{name}：{error}"))?.len();
    if size > FILE_MAX {
        return Err(format!("{name}：文件太大"));
    }
    std::fs::read_to_string(path).map_err(|_| format!("{name}：读不了，要 UTF-8 编码的文本"))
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

/// 让一块不是按钮的内容也能点,放上去有说明。
pub fn pressable(ui: &mut Ui<'_>, tip: impl std::fmt::Display, content: impl FnOnce(&mut Ui<'_>)) -> Response {
    let frame = ui.row().rounded_md().hover(|style| style.opacity(0.75));
    let (_, response) = frame.children_with_response(content);
    if response.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    ui.tooltip(&response, tip);
    response
}

/// 验证码还剩多久的细条,快过期时变红。
pub fn code_bar(ui: &mut Ui<'_>, width: f32, left: i64) {
    let theme = ui.theme();
    let color = if left <= 5 { theme.danger } else { theme.accent };
    let filled = width * left as f32 / steam::totp::PERIOD as f32;
    ui.canvas(width, 3.0).pointer_events_none().paint(move |p| {
        p.rounded(Rect::new(0.0, 0.0, width, 3.0), 1.5, theme.border);
        p.rounded(Rect::new(0.0, 0.0, filled, 3.0), 1.5, color);
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyMode {
    Pool,
    Bound,
    Direct,
    /// 绑定的全停用了,不会登录
    Refused,
}

/// 一个账号的代理怎么走,给列表和详情显示。
pub struct ProxyView {
    pub mode: ProxyMode,
    pub label: String,
    pub tip: String,
}

pub fn proxy_view(cx: &Cx<'_>, row: &Row) -> ProxyView {
    let config = &cx.data.proxies;
    let view = |mode, label: &str, tip: String| ProxyView { mode, label: label.to_owned(), tip };
    let slot = || match cx.core.slot(&row.key).and_then(|slot| Some((config.find(&slot.proxy_id)?, slot.index))) {
        Some((proxy, 0)) => format!("现在用 {}", proxy.address()),
        Some((proxy, index)) => format!("现在用 {} 的第 {index} 个 IP", proxy.address()),
        None => "第一次用 Steam 时分配".to_owned(),
    };
    let binding = config.accounts.get(&account_key(&row.name));
    let (own, groups) = match binding {
        Some(Binding::Direct) => {
            return view(ProxyMode::Direct, "不走代理", "这个账号单独设置了不走代理，Steam 请求直连".to_owned());
        }
        Some(Binding::Bind { proxy_ids, group_ids }) => (proxy_ids.len(), group_ids.as_slice()),
        None => (0, &[][..]),
    };
    let linked = config.account_groups.get(&row.group_id).map_or(&[][..], Vec::as_slice);
    let names = |test: &dyn Fn(&String) -> bool| {
        let names = config.groups.iter().filter(|group| test(&group.id)).map(|group| group.name.as_str());
        names.collect::<Vec<_>>().join("、")
    };
    let total = config
        .proxies
        .iter()
        .filter(|proxy| {
            matches!(binding, Some(Binding::Bind { proxy_ids, .. }) if proxy_ids.contains(&proxy.id))
                || proxy.group_ids.iter().any(|id| groups.contains(id) || linked.contains(id))
        })
        .count();
    let source = if linked.is_empty() {
        String::new()
    } else {
        format!("（含账户分组关联的代理组 {}）", names(&|id| linked.contains(id)))
    };
    match config.candidates(&row.name, &row.group_id) {
        Candidates::Refused(total) => view(
            ProxyMode::Refused,
            "代理全停用",
            format!("绑定的 {total} 个代理{source}都停用了，这个账号不登录、不发 Steam 请求"),
        ),
        Candidates::Direct if config.proxies.is_empty() => {
            view(ProxyMode::Direct, "直连", "还没有代理，Steam 请求直连".to_owned())
        }
        Candidates::Direct => view(
            ProxyMode::Direct,
            "直连",
            "代理池里没有可用的代理（都停用了或被账号单独绑定了），Steam 请求直连".to_owned(),
        ),
        Candidates::Proxies(usable) if total > 0 => {
            let groups = names(&|id| groups.contains(id) || linked.contains(id));
            let label = if own == 0 && !groups.is_empty() { groups } else { format!("{total} 个代理") };
            let tip = format!("只用绑定的 {total} 个代理{source}，{} 个启用着；{}", usable.len(), slot());
            view(ProxyMode::Bound, &label, tip)
        }
        Candidates::Proxies(pool) => {
            view(ProxyMode::Pool, "代理池", format!("从代理池的 {} 个代理里分一个；{}", pool.len(), slot()))
        }
    }
}

/// 一格统计。
pub fn stat(ui: &mut Ui<'_>, label: &str, value: impl std::fmt::Display) {
    ui.column().px(14).py(10).gap(2).min_w(104).bg_surface().bordered().rounded_md().children(|ui| {
        ui.text(label).text_sm().muted();
        ui.text(value).font_semibold();
    });
}

/// 表格下面的一行提示;右下角留给运行日志的按钮,免得盖住表格。
pub fn footer(ui: &mut Ui<'_>, text: &str) {
    ui.row().w_fill().h(32).items_center().children(|ui| {
        ui.text(text).text_sm().muted();
    });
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
}
