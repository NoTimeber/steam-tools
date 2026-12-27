//! 我的在售:几个账号正在卖的,能单个或批量下架。

use std::collections::{BTreeMap, BTreeSet, HashSet};

use cpui::{Align, IconName, TableColumn, Ui};
use steam::market::{Listing, ListingStatus};

use super::{Tools, minute, panel, price, table_height, thumb};
use crate::core::market::MarketEvent;
use crate::log::Level;
use crate::pages::{Cx, icon_button, tick};

const PAGE: usize = 50;
const STATUSES: [(Option<ListingStatus>, &str); 4] = [
    (None, "全部状态"),
    (Some(ListingStatus::Active), "在售"),
    (Some(ListingStatus::ToConfirm), "待确认"),
    (Some(ListingStatus::OnHold), "暂挂"),
];

#[derive(Default)]
pub struct ListingsTab {
    /// 选中账号的键
    accounts: Vec<String>,
    /// 第一次进来默认全选并读取
    started: bool,
    loading: HashSet<String>,
    /// 账号键 → 它的在售
    found: BTreeMap<String, Vec<Listing>>,
    failures: Vec<String>,
    account: Option<String>,
    status: Option<ListingStatus>,
    page: usize,
    /// 勾上的在售编号
    picked: BTreeSet<String>,
    /// 点了下架、等确认的:账号名、编号、物品名
    asking: Vec<(String, String, String)>,
    removing: HashSet<String>,
    /// 这一批共几件
    batch: usize,
}

/// 各币种的合计:(币种, 买家付, 到手)。不同币种不能加在一起。
fn totals<'l>(listings: impl Iterator<Item = &'l Listing>) -> Vec<(i64, i64, i64)> {
    let mut totals: Vec<(i64, i64, i64)> = Vec::new();
    for listing in listings {
        match totals.iter_mut().find(|(currency, ..)| *currency == listing.currency) {
            Some(total) => {
                total.1 += listing.buyer_pays;
                total.2 += listing.receive;
            }
            None => totals.push((listing.currency, listing.buyer_pays, listing.receive)),
        }
    }
    totals
}

impl ListingsTab {
    pub fn handle(&mut self, event: MarketEvent, cx: &mut Cx<'_>) {
        let name = |key: &str| {
            cx.data.rows.iter().find(|row| row.key == key).map_or_else(|| key.to_owned(), |row| row.name.clone())
        };
        match event {
            MarketEvent::Listings(key, result) => {
                self.loading.remove(&key);
                match result {
                    Ok(listings) => {
                        self.found.insert(key, listings);
                    }
                    Err(error) => {
                        let text = format!("{}：在售没读到：{error}", name(&key));
                        cx.log.push(Level::Error, text.clone());
                        self.failures.push(text);
                    }
                }
            }
            MarketEvent::Removed(key, id, result) => {
                self.removing.remove(&id);
                let listings = self.found.entry(key.clone()).or_default();
                let item = listings.iter().find(|one| one.id == id).map_or(id.as_str(), |one| &one.goods.name);
                match result {
                    Ok(()) => {
                        cx.log.push(Level::Success, format!("{}：已下架「{item}」", name(&key)));
                        listings.retain(|one| one.id != id);
                        self.picked.remove(&id);
                    }
                    Err(error) => {
                        let text = format!("{}：「{item}」没下架：{error}", name(&key));
                        cx.log.push(Level::Error, text.clone());
                        self.failures.push(text);
                    }
                }
            }
            _ => {}
        }
    }

    #[cfg(test)]
    pub fn put_sample(&mut self, account: &str) {
        (self.started, self.accounts) = (true, vec![account.to_owned()]);
        let statuses = [ListingStatus::Active, ListingStatus::ToConfirm, ListingStatus::OnHold];
        let listing = |at: usize| {
            let mut listing = Listing { id: at.to_string(), status: statuses[at % 3], ..Listing::default() };
            listing.goods.name = "千瓦武器箱".into();
            (listing.buyer_pays, listing.receive, listing.currency) = (115, 100, 1);
            listing.created_at = 1_766_000_000;
            listing
        };
        self.found.insert(account.to_owned(), (0..60).map(listing).collect());
        self.picked.insert("1".into());
    }

    fn load(&mut self, cx: &mut Cx<'_>, tools: &Tools<'_>) {
        self.found.clear();
        self.failures.clear();
        self.picked.clear();
        let seats: Vec<_> = tools.seats.iter().filter(|seat| self.accounts.contains(&seat.key)).collect();
        self.loading = seats.iter().map(|seat| seat.key.clone()).collect();
        cx.core.load_listings(seats.iter().map(|seat| seat.name.clone()).collect());
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, tools: &mut Tools<'_>) {
        self.accounts.retain(|key| tools.seat(key).is_some());
        if !self.started {
            self.started = true;
            self.accounts = tools.seats.iter().map(|seat| seat.key.clone()).collect();
            self.load(cx, tools);
        }
        panel(
            ui,
            "我的在售",
            self,
            |_, _| {},
            |ui, this| {
                this.sources(ui, cx, tools);
                if !this.failures.is_empty() && ui.alert(this.failures.join("\n")).warning().closable().closed() {
                    this.failures.clear();
                }
                this.list(ui, cx, tools);
                ui.text("「待确认」要在 Steam 手机 App 里确认后才会出现在市场上；「暂挂」是 Steam 的交易暂挂期，到期后自动在售。")
                .text_sm()
                .muted();
            },
        );
        self.dialog(ui, cx);
    }

    fn sources(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, tools: &Tools<'_>) {
        let options: Vec<(String, String)> =
            tools.seats.iter().map(|seat| (seat.key.clone(), seat.name.clone())).collect();
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.multi_combobox(&mut self.accounts, &options).placeholder("选账号").w_fill();
            if ui.button("全选").small().ghost().clicked() {
                self.accounts = tools.seats.iter().map(|seat| seat.key.clone()).collect();
            }
            let (busy, ready) = (!self.loading.is_empty(), !self.accounts.is_empty() && self.removing.is_empty());
            let button = ui.button("读取在售").primary().loading(busy).disabled(!ready);
            if button.clicked() && !busy {
                self.load(cx, tools);
            }
        });
    }

    fn list(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, tools: &mut Tools<'_>) {
        let name =
            |key: &str| cx.data.rows.iter().find(|row| row.key == key).map_or(key.to_owned(), |row| row.name.clone());
        let mut accounts = vec![(None, "全部账号".to_owned())];
        accounts.extend(self.found.keys().map(|key| (Some(key.clone()), name(key))));
        if self.account.as_ref().is_some_and(|key| !self.found.contains_key(key)) {
            self.account = None;
        }
        // 先复制出来,下面还要改勾选
        let shown: Vec<(String, Listing)> = self
            .found
            .iter()
            .filter(|(key, _)| self.account.as_ref().is_none_or(|account| account == *key))
            .flat_map(|(key, listings)| listings.iter().map(move |one| (name(key), one.clone())))
            .filter(|(_, one)| self.status.is_none_or(|status| one.status == status))
            .collect();
        self.picked.retain(|id| shown.iter().any(|(_, one)| one.id == *id));
        ui.flow().w_fill().gap(8).items_center().children(|ui| {
            ui.select(&mut self.account, &accounts).w(140);
            ui.select(&mut self.status, &STATUSES).w(120);
            let count = |status| shown.iter().filter(|(_, one)| one.status == status).count();
            let mut text = format!(
                "共 {} 件 · 在售 {} · 待确认 {} · 暂挂 {}",
                shown.len(),
                count(ListingStatus::Active),
                count(ListingStatus::ToConfirm),
                count(ListingStatus::OnHold)
            );
            for (currency, buyer, receive) in totals(shown.iter().map(|(_, one)| one)) {
                let (buyer, receive) = (price(buyer, currency), price(receive, currency));
                text.push_str(&format!(" · 买家付 {buyer}（到手 {receive}）"));
            }
            ui.text(text).text_sm().muted();
            let mut all = !shown.is_empty() && self.picked.len() == shown.len();
            let some = !all && !self.picked.is_empty();
            if ui.checkbox(&mut all, "全选").indeterminate(some).changed() {
                self.picked.clear();
                if all {
                    self.picked.extend(shown.iter().map(|(_, one)| one.id.clone()));
                }
            }
            let busy = !self.removing.is_empty();
            if busy {
                let done = self.batch - self.removing.len();
                ui.text(format_args!("正在下架 {done} / {}…", self.batch)).text_sm();
            }
            let label = match self.picked.len() {
                0 => "批量下架".to_owned(),
                count => format!("批量下架（{count}）"),
            };
            let button = ui.button(label).small().danger().loading(busy).disabled(self.picked.is_empty());
            if button.clicked() && !busy {
                let picked = shown.iter().filter(|(_, one)| self.picked.contains(&one.id));
                self.asking =
                    picked.map(|(name, one)| (name.clone(), one.id.clone(), one.goods.name.clone())).collect();
                ui.open_dialog("remove-listings");
            }
        });
        if shown.is_empty() {
            let text = match () {
                () if !self.loading.is_empty() => "正在读取在售…",
                () if self.found.is_empty() => "点「读取在售」",
                () => "没有在售的物品",
            };
            ui.text(text).muted();
            return;
        }
        let pages = shown.len().div_ceil(PAGE);
        self.page = self.page.min(pages - 1);
        let rows = &shown[self.page * PAGE..shown.len().min((self.page + 1) * PAGE)];
        tools.icons(cx, rows.iter().map(|(_, one)| one.goods.icon.as_str()));
        self.table(ui, tools, rows);
        if pages > 1 {
            ui.pagination(&mut self.page, pages);
        }
    }

    fn table(&mut self, ui: &mut Ui<'_>, tools: &Tools<'_>, rows: &[(String, Listing)]) {
        let columns = [
            TableColumn::new("").w(20),
            TableColumn::new("").w(40),
            TableColumn::new("物品").w_fill(),
            TableColumn::new("状态").w(72),
            TableColumn::new("买家付").w(88).align(Align::End),
            TableColumn::new("到手").w(88).align(Align::End),
            TableColumn::new("上架时间").w(136),
            TableColumn::new("账号").w(110),
            TableColumn::new("").w(36),
        ];
        let mut remove = None;
        let height = table_height(rows.len());
        ui.table(&columns, rows.len()).row_height(40).h(height).show(|line, at| {
            let (name, one) = &rows[at];
            line.cell(|ui| tick(ui, &mut self.picked, &one.id, ""));
            line.cell(|ui| thumb(ui, tools.icons, &one.goods.icon));
            line.text(&one.goods.name).truncate();
            line.cell(|ui| {
                match one.status {
                    ListingStatus::Active => ui.badge("在售").success(),
                    ListingStatus::ToConfirm => ui.badge("待确认").warning(),
                    ListingStatus::OnHold => ui.badge("暂挂"),
                };
            });
            line.text(price(one.buyer_pays, one.currency));
            line.text(price(one.receive, one.currency));
            line.text(minute(one.created_at)).muted();
            line.text(name).truncate();
            line.cell(|ui| {
                if icon_button(ui, IconName::Trash, "下架", self.removing.is_empty()) {
                    remove = Some((name.clone(), one.id.clone(), one.goods.name.clone()));
                }
            });
        });
        if let Some(one) = remove {
            self.asking = vec![one];
            ui.open_dialog("remove-listings");
        }
    }

    fn dialog(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let (title, text) = match &self.asking[..] {
            [] => return,
            [(name, _, item)] => ("下架这件？".to_owned(), format!("{name} 的「{item}」会从市场撤下，回到库存。")),
            many => (format!("下架 {} 件？", many.len()), "会一件件从市场撤下，回到各自的库存。".to_owned()),
        };
        let dialog = ui.alert_dialog("remove-listings", title).description(text);
        if dialog.confirm("下架").cancel("取消").danger().confirmed() {
            let asking = std::mem::take(&mut self.asking);
            self.failures.clear();
            self.batch = asking.len();
            self.removing = asking.iter().map(|(_, id, _)| id.clone()).collect();
            cx.core.remove_listings(asking.into_iter().map(|(name, id, _)| (name, id)).collect());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn currencies_are_not_mixed() {
        let listing = |currency, buyer_pays, receive| Listing { currency, buyer_pays, receive, ..Listing::default() };
        let all = [listing(1, 115, 100), listing(23, 23, 20), listing(1, 3, 1)];
        assert_eq!(totals(all.iter()), [(1, 118, 101), (23, 23, 20)]);
    }
}
