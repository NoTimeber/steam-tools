//! 各个页面,和它们共用的东西。

pub mod accounts;
pub mod inventory;
pub mod list;
pub mod proxies;
pub mod stock;

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use cpui::Ui;

use crate::core::{Core, Gc, Snapshot, Status};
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
