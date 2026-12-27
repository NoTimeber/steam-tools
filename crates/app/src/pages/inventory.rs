//! 库存管理:选一个在线的账号看它的 CS2 库存。只看不动,没有任何交易操作。

use std::collections::HashSet;
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use cpui::{Align, Color, IconName, Rect, Sizing, TableColumn, Ui};
use serde::{Deserialize, Serialize};
use steam::inventory::Item;

use super::stock::{self, Filters, Order, Stats, Trade, TradeFilter};
use super::{Cx, stat};
use crate::core::inventory::Icons;
use crate::core::{Event, Status};
use crate::log::Level;
use crate::{money, shell};

const VIEW_KEY: &str = "inventory-view";
const PAGE_SIZES: [(usize, &str); 3] = [(30, "每页 30"), (60, "每页 60"), (120, "每页 120")];
/// 小图最多留多少张;超过就只留当前页的
const ICONS_KEPT: usize = 360;
const CARD: f32 = 148.0;
const PICTURE: f32 = 88.0;

const TRADES: [(TradeFilter, &str); 4] = [
    (TradeFilter::All, "全部交易状态"),
    (TradeFilter::Tradable, "可交易"),
    (TradeFilter::Cooling, "冷却中"),
    (TradeFilter::Locked, "不可交易"),
];
const ORDERS: [(Order, &str); 5] = [
    (Order::Newest, "默认顺序"),
    (Order::Name, "按名称"),
    (Order::Rarity, "稀有度从高到低"),
    (Order::Unlock, "按解锁时间"),
    (Order::Wear, "磨损从低到高"),
];

/// 记住的显示方式。
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct View {
    stacked: bool,
    list: bool,
    page_size: usize,
}

impl Default for View {
    fn default() -> Self {
        Self { stacked: false, list: false, page_size: PAGE_SIZES[1].0 }
    }
}

struct Loaded {
    items: Vec<Item>,
    at: DateTime<Local>,
}

/// 算好的显示内容;库存、筛选和分钟都没变就不重算。
#[derive(Default)]
struct Shown {
    filters: Filters,
    minute: i64,
    cells: Vec<Vec<usize>>,
    stats: Stats,
}

#[derive(Default)]
pub struct InventoryPage {
    /// 选中账号的键
    selected: String,
    loaded: Option<Loaded>,
    loading: bool,
    /// 这次是用户点的刷新
    asked: bool,
    error: String,
    view: Option<View>,
    filters: Filters,
    page: usize,
    shown: Option<Shown>,
    icons: Icons,
    /// 详情里的物品(在库存里的位置),和正在看第几件
    detail: (Vec<usize>, usize),
}

impl InventoryPage {
    pub fn handle(&mut self, event: Event, cx: &mut Cx<'_>) {
        match event {
            Event::Icon(url, bitmap) => {
                // 市场页下载的不要
                if let Some(icon) = self.icons.get_mut(&url) {
                    *icon = bitmap;
                }
            }
            Event::Inventory(key, result) if key == self.selected => {
                self.loading = false;
                self.detail = Default::default();
                self.shown = None;
                let name = cx.data.rows.iter().find(|row| row.key == key).map_or(key.as_str(), |row| &row.name);
                match result {
                    Ok(items) => {
                        if self.asked {
                            cx.log.push(Level::Success, format!("{name}：库存已刷新，共 {} 件", items.len()));
                        }
                        self.loaded = Some(Loaded { items, at: Local::now() });
                    }
                    Err(error) => {
                        cx.log.push(Level::Error, format!("{name}：{error}"));
                        self.loaded = None;
                        self.error = error;
                    }
                }
            }
            _ => {}
        }
    }

    fn load(&mut self, cx: &mut Cx<'_>, asked: bool) {
        let Some(row) = cx.data.rows.iter().find(|row| row.key == self.selected) else { return };
        let name = row.name.clone();
        (self.loading, self.asked) = (true, asked);
        self.error.clear();
        // 下载失败的图再试一次
        self.icons.retain(|_, icon| icon.is_some());
        cx.core.load_inventory(name);
    }

    /// 选中的账号不在线了,就换成第一个在线的。
    fn keep_selection(&mut self, cx: &mut Cx<'_>, online: &[(String, String)]) {
        if online.iter().any(|(key, _)| *key == self.selected) {
            return;
        }
        self.select(online.first().map(|(key, _)| key.clone()).unwrap_or_default(), cx);
    }

    fn select(&mut self, key: String, cx: &mut Cx<'_>) {
        self.selected = key;
        (self.loaded, self.shown, self.loading, self.page) = (None, None, false, 0);
        self.detail = Default::default();
        self.error.clear();
        if !self.selected.is_empty() {
            self.load(cx, false);
        }
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let online: Vec<(String, String)> = cx
            .data
            .rows
            .iter()
            .filter(|row| *cx.status(&row.key) == Status::Online)
            .map(|row| {
                let balance = row.balance.map(|balance| format!("（{}）", money::format(balance, row.currency)));
                (row.key.clone(), format!("{}{}", row.name, balance.unwrap_or_default()))
            })
            .collect();
        self.keep_selection(cx, &online);
        if self.view.is_none() {
            let saved = cx.core.store().setting::<View>(VIEW_KEY).ok().flatten().unwrap_or_default();
            self.filters.stacked = saved.stacked;
            self.view = Some(saved);
        }
        let now = Utc::now().timestamp();
        ui.column().fill().p(24).gap(14).children(|ui| {
            self.header(ui, cx, &online);
            if online.is_empty() {
                let text = "先到「账户管理」登录账号，再回来看它的库存。";
                ui.empty("没有在线的账号").icon(IconName::Package).description(text).children(|_| {});
                return;
            }
            if !self.error.is_empty() {
                ui.alert(&self.error).title("库存没读到").danger();
                return;
            }
            if self.loaded.is_none() {
                ui.row().gap(10).py(40).items_center().children(|ui| {
                    ui.spinner();
                    ui.text("正在连接 CS2 GC 并读取库存，一般要几秒…").muted();
                });
                return;
            }
            self.refresh_shown(now);
            self.stats(ui, now);
            self.toolbar(ui);
            self.cells(ui, cx, now);
        });
        self.detail_dialog(ui, cx, now);
        if self.shown.as_ref().is_some_and(|shown| shown.stats.cooling > 0) {
            // 冷却时间会走
            ui.request_repaint_after(Duration::from_secs(60));
        }
    }

    fn header(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, online: &[(String, String)]) {
        let mut view = self.view.clone().unwrap_or_default();
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.title("库存管理");
            ui.spacer();
            if online.is_empty() {
                return;
            }
            ui.segmented(&mut view.stacked).aria_label("逐件或堆叠").children(|modes| {
                modes.item(false, "逐件");
                modes.item(true, "堆叠");
            });
            ui.segmented(&mut view.list).aria_label("卡片或列表").children(|modes| {
                modes.item(false, "卡片");
                modes.item(true, "列表");
            });
            let mut key = self.selected.clone();
            if ui.combobox(&mut key, online).placeholder("选择账号").w(260).changed() && key != self.selected {
                self.select(key, cx);
            }
            let refresh = ui.button("刷新库存").icon(IconName::Refresh).outline().loading(self.loading);
            if refresh.clicked() && !self.loading {
                self.load(cx, true);
            }
        });
        self.save_view(ui, cx, view);
    }

    fn refresh_shown(&mut self, now: i64) {
        let Some(loaded) = &self.loaded else { return };
        let minute = now / 60;
        let same = |shown: &Shown| shown.minute == minute && shown.filters == self.filters;
        if self.shown.as_ref().is_some_and(same) {
            return;
        }
        if self.shown.as_ref().is_some_and(|shown| shown.filters != self.filters) {
            self.page = 0;
        }
        let stats = Stats::of(&loaded.items, now);
        // 刷新后原来选的分类、稀有度可能没有了
        if self.filters.category.is_some_and(|category| !stats.categories.contains_key(&category)) {
            self.filters.category = None;
        }
        if !stats.rarities.iter().any(|(rarity, _)| *rarity == self.filters.rarity) {
            self.filters.rarity.clear();
        }
        let cells = self.filters.apply(&loaded.items, now);
        self.shown = Some(Shown { filters: self.filters.clone(), minute, cells, stats });
    }

    fn stats(&self, ui: &mut Ui<'_>, now: i64) {
        let (Some(loaded), Some(shown)) = (&self.loaded, &self.shown) else { return };
        let stats = &shown.stats;
        ui.flow().w_fill().gap(8).children(|ui| {
            stat(ui, "物品总数", stats.total);
            stat(ui, "不同物品", stats.kinds);
            stat(ui, "可交易", stats.tradable);
            stat(ui, "冷却中", stats.cooling);
            stat(ui, "不可交易", stats.locked);
            if let Some(at) = stats.next_unlock {
                stat(ui, "最早解锁", stock::short_time(at, now));
            }
            stat(ui, "更新时间", loaded.at.format("%H:%M:%S"));
        });
    }

    fn toolbar(&mut self, ui: &mut Ui<'_>) {
        let Some(shown) = &self.shown else { return };
        let mut categories = vec![(None, format!("全部分类（{}）", shown.stats.total))];
        categories.extend(
            shown.stats.categories.iter().map(|(kind, count)| (Some(*kind), format!("{}（{count}）", kind.label()))),
        );
        let mut rarities = vec![(String::new(), "全部稀有度".to_owned())];
        rarities.extend(shown.stats.rarities.iter().map(|(name, count)| (name.clone(), format!("{name}（{count}）"))));
        ui.flow().w_fill().gap(8).items_center().children(|ui| {
            ui.text_input(&mut self.filters.search).placeholder("搜索名称、英文名、Asset ID").w(218);
            ui.select(&mut self.filters.category, &categories).w(160);
            ui.select(&mut self.filters.trade, &TRADES).w(150);
            ui.select(&mut self.filters.rarity, &rarities).w(150);
            ui.select(&mut self.filters.order, &ORDERS).w(160);
        });
    }

    fn save_view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, view: View) {
        if self.view.as_ref() == Some(&view) {
            return;
        }
        if let Err(error) = cx.core.store().set_setting(VIEW_KEY, &view) {
            ui.toast(format_args!("显示方式没存上：{error}")).danger();
        }
        self.filters.stacked = view.stacked;
        self.view = Some(view);
        ui.request_repaint_after(Duration::ZERO);
    }

    fn cells(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, now: i64) {
        let (Some(loaded), Some(shown)) = (&self.loaded, &self.shown) else { return };
        let mut view = self.view.clone().unwrap_or_default();
        if shown.cells.is_empty() {
            let title =
                if loaded.items.is_empty() { "这个账号没有 CS2 物品" } else { "没有符合条件的物品" };
            ui.empty(title).icon(IconName::Package).children(|_| {});
            return;
        }
        let pages = shown.cells.len().div_ceil(view.page_size);
        self.page = self.page.min(pages - 1);
        let start = self.page * view.page_size;
        let cells = &shown.cells[start..shown.cells.len().min(start + view.page_size)];
        fetch_icons(&mut self.icons, cx, cells.iter().map(|cell| loaded.items[cell[0]].about.icon.as_str()));

        let mut opened = None;
        if view.list {
            opened = list(ui, &loaded.items, cells, &self.icons, view.stacked, now);
        } else {
            // 换页后从头看起
            ui.key((self.page, view.page_size), |ui| {
                ui.scroll().fill().children(|ui| {
                    ui.grid(CARD).gap(10).children(|ui| {
                        for (at, cell) in cells.iter().enumerate() {
                            let clicked = ui.key(loaded.items[cell[0]].asset_id, |ui| {
                                card(ui, &loaded.items, cell, &self.icons, now)
                            });
                            if clicked {
                                opened = Some(at);
                            }
                        }
                    });
                });
            });
        }
        if let Some(cell) = opened.and_then(|at| cells.get(at)) {
            self.detail = (cell.clone(), 0);
            ui.open_dialog("item");
        }
        let count = shown.cells.len();
        // 右下角留给运行日志的按钮
        ui.row().w_fill().h(32).pr(56).gap(12).items_center().children(|ui| {
            let unit = if view.stacked { "种" } else { "件" };
            ui.text(format_args!("共 {count} {unit}")).text_sm().muted();
            ui.spacer();
            ui.pagination(&mut self.page, pages);
            ui.select(&mut view.page_size, &PAGE_SIZES).small().w(96);
        });
        self.save_view(ui, cx, view);
    }

    fn detail_dialog(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, now: i64) {
        let Some(loaded) = &self.loaded else { return };
        let (cell, at) = &mut self.detail;
        let Some(item) = cell.get(*at).and_then(|at| loaded.items.get(*at)) else { return };
        let about = &item.about;
        let steam_id = cx.data.rows.iter().find(|row| row.key == self.selected).map_or("", |row| &row.steam_id);
        ui.dialog("item").title("物品详情").children(|ui| {
            ui.row().w(464).gap(14).items_center().children(|ui| {
                picture(ui, item, &self.icons, PICTURE, 104.0);
                ui.column().w_fill().gap(6).children(|ui| {
                    ui.heading(&about.name);
                    if !about.market_name.is_empty() && about.market_name != about.name {
                        ui.text(&about.market_name).text_sm().muted().selectable();
                    }
                    ui.flow().gap(6).children(|ui| {
                        rarity_badge(ui, item);
                        trade_badge(ui, Trade::of(item, now), now);
                        if !about.marketable {
                            ui.badge("不能上架市场");
                        }
                    });
                });
            });
            if let Some(wear) = item.wear {
                ui.column().w_fill().gap(6).p(12).bg_muted().rounded_md().children(|ui| {
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.text("磨损").muted();
                        ui.spacer();
                        ui.text(stock::wear_text(wear)).mono().selectable();
                        ui.text(stock::wear_name(wear));
                    });
                    wear_bar(ui, wear, 8.0);
                    if let Some(seed) = item.seed {
                        ui.text(format_args!("图案模板 {seed}")).text_sm().muted();
                    }
                });
            }
            ui.description_list().children(|list| {
                for (label, value) in [("类型", &about.kind), ("收藏品", &about.collection), ("外观", &about.exterior)]
                {
                    if !value.is_empty() {
                        list.item(label).text(value);
                    }
                }
                if item.amount > 1 {
                    list.item("数量").text(item.amount);
                }
                list.item("交易").text(Trade::of(item, now).detail(now));
                list.item("Asset ID").text(item.asset_id);
            });
            if cell.len() > 1 {
                ui.text(format_args!("这一堆共 {} 件，点一件看它的详情", cell.len())).text_sm().muted();
                ui.scroll().w_fill().max_h(150).gap(2).children(|ui| {
                    for (index, place) in cell.iter().enumerate() {
                        let entry = &loaded.items[*place];
                        let wear = entry.wear.map(|wear| format!("  {wear:.6}")).unwrap_or_default();
                        let text = format!("{}{wear}  {}", entry.asset_id, Trade::of(entry, now).label(now));
                        let button = ui.button(text).small();
                        let button = if index == *at { button } else { button.ghost() };
                        if button.clicked() {
                            *at = index;
                        }
                    }
                });
            }
            ui.row().w_fill().gap(8).children(|ui| {
                if ui.button("复制英文名").icon(IconName::Copy).ghost().disabled(about.market_name.is_empty()).clicked()
                {
                    ui.copy_text(&about.market_name);
                    ui.toast("英文名已复制").success();
                }
                ui.spacer();
                if ui.button("Steam 库存").icon(IconName::ExternalLink).outline().clicked() {
                    shell::open_url(&item.inventory_url(steam_id));
                }
                if let Some(url) = item.market_url()
                    && ui.button("Steam 市场").icon(IconName::ExternalLink).outline().clicked()
                {
                    shell::open_url(&url);
                }
            });
        });
    }

    #[cfg(test)]
    pub fn put(&mut self, key: &str, items: Vec<Item>, icon: &cpui::Bitmap) {
        for item in &items {
            self.icons.insert(item.about.icon.clone(), Some(icon.clone()));
        }
        self.selected = key.to_owned();
        self.loaded = Some(Loaded { items, at: DateTime::from_timestamp(0, 0).unwrap().with_timezone(&Local) });
    }

    #[cfg(test)]
    pub fn set_view(&mut self, stacked: bool, list: bool) {
        self.view = Some(View { stacked, list, ..View::default() });
        self.filters.stacked = stacked;
    }

    #[cfg(test)]
    pub fn failed(&self) -> bool {
        !self.error.is_empty()
    }

    #[cfg(test)]
    pub fn looking_at(&self) -> usize {
        self.detail.0.len()
    }
}

/// 下载这一页还没有的小图,顺便清掉太多的旧图。
pub fn fetch_icons<'i>(icons: &mut Icons, cx: &mut Cx<'_>, urls: impl Iterator<Item = &'i str>) {
    let wanted: HashSet<&str> = urls.filter(|url| !url.is_empty()).collect();
    let missing: Vec<String> =
        wanted.iter().filter(|url| !icons.contains_key(**url)).map(|url| (*url).to_owned()).collect();
    if missing.is_empty() {
        return;
    }
    if icons.len() + missing.len() > ICONS_KEPT {
        icons.retain(|url, _| wanted.contains(url.as_str()));
    }
    icons.extend(missing.iter().map(|url| (url.clone(), None)));
    cx.core.load_icons(missing);
}

/// 稀有度底色上的小图。
fn picture(ui: &mut Ui<'_>, item: &Item, icons: &Icons, size: f32, width: impl Into<Sizing>) {
    let theme = ui.theme();
    let tint = stock::rarity_rgb(item).map_or(theme.muted, |rgb| Color::hex(rgb).alpha(0.14));
    ui.column().w(width).h(size + 8.0).bg(tint).rounded_sm().items_center().justify_center().children(|ui| match icons
        .get(&item.about.icon)
    {
        Some(Some(bitmap)) => {
            ui.image(bitmap).size(size, size).alt(&item.about.name);
        }
        _ => {
            ui.icon(IconName::Package).text_color(theme.muted_foreground);
        }
    });
}

fn rarity_badge(ui: &mut Ui<'_>, item: &Item) {
    if item.about.rarity.is_empty() {
        return;
    }
    ui.row().gap(5).items_center().children(|ui| {
        if let Some(rgb) = stock::rarity_rgb(item) {
            ui.canvas(8, 8).pointer_events_none().paint(|p| {
                p.rounded(Rect::new(0.0, 0.0, 8.0, 8.0), 4.0, Color::hex(rgb));
            });
        }
        ui.text(&item.about.rarity).text_sm();
    });
}

fn trade_badge(ui: &mut Ui<'_>, trade: Trade, now: i64) {
    let badge = ui.badge(trade.label(now));
    match trade {
        Trade::Tradable => badge.success(),
        Trade::Cooling(_) => badge.warning().tooltip(trade.detail(now)),
        Trade::Locked => badge.tooltip(trade.detail(now)),
    };
}

/// 一格的交易状态;堆叠的写有几件可交易。
fn cell_badge(ui: &mut Ui<'_>, items: &[Item], cell: &[usize], now: i64) {
    if let [one] = cell {
        return trade_badge(ui, Trade::of(&items[*one], now), now);
    }
    let ready = cell.iter().filter(|at| Trade::of(&items[**at], now) == Trade::Tradable).count();
    let badge = ui.badge(format_args!("{ready}/{} 可交易", cell.len()));
    if ready == cell.len() {
        badge.success();
    } else if ready > 0 {
        badge.warning();
    }
}

/// 五段按磨损区间画,竖线是这件的位置。
fn wear_bar(ui: &mut Ui<'_>, wear: f32, height: f32) {
    ui.canvas(Sizing::FILL, height).pointer_events_none().paint(|p| {
        let (width, line) = (p.size().0, p.theme().foreground);
        let mut from = 0.0;
        for (to, _, rgb) in stock::WEARS {
            p.rect(Rect::new(from * width, 2.0, (to - from) * width, height - 4.0), Color::hex(rgb));
            from = to;
        }
        p.rect(Rect::new((wear * width - 1.0).min(width - 2.0).max(0.0), 0.0, 2.0, height), line);
    });
}

/// 返回有没有被点。
fn card(ui: &mut Ui<'_>, items: &[Item], cell: &[usize], icons: &Icons, now: i64) -> bool {
    let item = &items[cell[0]];
    let theme = ui.theme();
    let frame = ui.column().w_fill().p(8).gap(6).bg_surface().bordered().rounded_md();
    let (_, response) = frame.hover(|style| style.border(1, theme.border_strong)).children_with_response(|ui| {
        picture(ui, item, icons, PICTURE, Sizing::FILL);
        match item.wear {
            Some(wear) if cell.len() == 1 => wear_bar(ui, wear, 6.0),
            _ => {
                ui.canvas(1, 6).pointer_events_none().paint(|_| {});
            }
        }
        ui.text(&item.about.name).text_sm().truncate().w_fill();
        let exterior = &item.about.exterior;
        ui.text(if exterior.is_empty() { &item.about.kind } else { exterior }).text_sm().muted().truncate().w_fill();
        ui.row().w_fill().items_center().children(|ui| {
            cell_badge(ui, items, cell, now);
            ui.spacer();
            if cell.len() > 1 {
                ui.text(format_args!("×{}", cell.len())).font_semibold();
            }
        });
    });
    response.clicked()
}

/// 返回点了第几行。
fn list(
    ui: &mut Ui<'_>,
    items: &[Item],
    cells: &[Vec<usize>],
    icons: &Icons,
    stacked: bool,
    now: i64,
) -> Option<usize> {
    let mut columns = vec![
        TableColumn::new("").w(52),
        TableColumn::new("物品").w_fill(),
        TableColumn::new("类型").w(88),
        TableColumn::new("稀有度").w(92),
        TableColumn::new("磨损 / 外观").w(158),
        TableColumn::new("交易").w(142),
    ];
    if stacked {
        columns.insert(2, TableColumn::new("数量").w(64).align(Align::End));
    }
    let mut selected = None;
    ui.table(&columns, cells.len()).row_height(44).h_fill().selected(&mut selected).show(|line, index| {
        let cell = &cells[index];
        let item = &items[cell[0]];
        let about = &item.about;
        line.cell(|ui| picture(ui, item, icons, 30.0, 40.0));
        line.text(&about.name).truncate();
        if stacked {
            line.text(format_args!("×{}", cell.len()));
        }
        line.text(&about.kind).muted().truncate();
        line.cell(|ui| rarity_badge(ui, item));
        match item.wear {
            Some(wear) if cell.len() == 1 => line.text(format_args!("{wear:.6} {}", about.exterior)),
            _ => line.text(&about.exterior).muted(),
        };
        line.cell(|ui| cell_badge(ui, items, cell, now));
    });
    selected
}
