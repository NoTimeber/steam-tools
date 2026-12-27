//! 成交记录:一个账号的市场历史,一页 50 条。

use cpui::{Align, TableColumn, Ui};
use steam::market::{DealKind, DealPage};

use super::{Tools, maybe_price, minute, panel, table_height, thumb};
use crate::log::Level;
use crate::pages::Cx;

const PAGE: u32 = 50;
const KINDS: [(Option<DealKind>, &str); 5] = [
    (None, "全部类型"),
    (Some(DealKind::Sold), "卖出"),
    (Some(DealKind::Bought), "买入"),
    (Some(DealKind::Listed), "上架"),
    (Some(DealKind::Cancelled), "下架"),
];

#[derive(Default)]
pub struct DealsTab {
    /// 账号键
    account: String,
    kind: Option<DealKind>,
    page: usize,
    loading: bool,
    error: String,
    found: Option<DealPage>,
}

impl DealsTab {
    pub fn put(&mut self, key: &str, start: u32, result: Result<DealPage, String>, cx: &mut Cx<'_>) {
        if key != self.account || start != self.start() {
            return;
        }
        self.loading = false;
        match result {
            Ok(found) => self.found = Some(found),
            Err(error) => {
                cx.log.push(Level::Error, format!("成交记录没读到：{error}"));
                self.error = error;
            }
        }
    }

    #[cfg(test)]
    pub fn put_sample(&mut self, account: &str) {
        account.clone_into(&mut self.account);
        let kinds = [DealKind::Sold, DealKind::Bought, DealKind::Listed, DealKind::Cancelled, DealKind::Other];
        let deal = |at: usize| {
            let mut deal = steam::market::Deal { kind: kinds[at % 5], ..steam::market::Deal::default() };
            deal.goods.name = "千瓦武器箱".into();
            (deal.time, deal.price, deal.currency) = (1_766_000_000 - at as i64 * 7000, Some(262 + at as i64), 1);
            if at % 5 < 2 {
                deal.partner = "某个玩家".into();
            }
            deal
        };
        self.found = Some(DealPage { total: 321, deals: (0..50).map(deal).collect() });
    }

    fn start(&self) -> u32 {
        self.page as u32 * PAGE
    }

    fn load(&mut self, cx: &mut Cx<'_>, name: &str) {
        (self.loading, self.error) = (true, String::new());
        cx.core.load_deals(name.to_owned(), self.start(), PAGE);
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, tools: &mut Tools<'_>) {
        if tools.seat(&self.account).is_none() {
            let account = tools.seats.first().map(|seat| seat.key.clone()).unwrap_or_default();
            *self = Self { account, kind: self.kind, ..Self::default() };
        }
        let Some(seat) = tools.seat(&self.account).cloned() else { return };
        if self.found.is_none() && !self.loading && self.error.is_empty() {
            self.load(cx, &seat.name);
        }
        panel(
            ui,
            "成交记录",
            self,
            |_, _| {},
            |ui, this| {
                this.toolbar(ui, cx, tools, &seat.name);
                if !this.error.is_empty() {
                    ui.alert(format_args!("成交记录没读到：{}", this.error)).danger();
                }
                this.table(ui, cx, tools, seat.currency);
                ui.text("类型只在当前这一页里筛；卖出显示到手价，买入显示实付，上架和下架显示挂的买家价。")
                    .text_sm()
                    .muted();
            },
        );
    }

    fn toolbar(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, tools: &Tools<'_>, name: &str) {
        let options: Vec<(String, String)> = tools.seats.iter().map(|seat| (seat.key.clone(), seat.label())).collect();
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            let mut key = self.account.clone();
            if ui.combobox(&mut key, &options).w(260).changed() && key != self.account {
                *self = Self { account: key, kind: self.kind, ..Self::default() };
            }
            ui.select(&mut self.kind, &KINDS).w(120);
            if ui.button("刷新").outline().loading(self.loading).clicked() && !self.loading {
                self.load(cx, name);
            }
            ui.spacer();
            if let Some(found) = &self.found {
                let pages = found.total.div_ceil(PAGE).max(1) as usize;
                ui.text(format_args!("共 {} 条", found.total)).text_sm().muted();
                let mut page = self.page;
                if ui.pagination(&mut page, pages).simple().disabled(self.loading).changed() {
                    self.page = page;
                    self.load(cx, name);
                }
            }
        });
    }

    fn table(&self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, tools: &mut Tools<'_>, wallet: i64) {
        let Some(found) = &self.found else {
            if self.loading {
                ui.row().h(60).gap(10).items_center().children(|ui| {
                    ui.spinner();
                    ui.text("正在读取成交记录…").muted();
                });
            }
            return;
        };
        let deals: Vec<_> = found.deals.iter().filter(|deal| self.kind.is_none_or(|kind| deal.kind == kind)).collect();
        if deals.is_empty() {
            ui.text(if found.deals.is_empty() { "没有记录" } else { "本页没有这种类型的记录" }).muted();
            return;
        }
        tools.icons(cx, deals.iter().map(|deal| deal.goods.icon.as_str()));
        let columns = [
            TableColumn::new("时间").w(140),
            TableColumn::new("类型").w(64),
            TableColumn::new("").w(40),
            TableColumn::new("物品").w_fill(),
            TableColumn::new("价格").w(104).align(Align::End),
            TableColumn::new("对方").w(150),
        ];
        let height = table_height(deals.len());
        ui.table(&columns, deals.len()).row_height(40).h(height).show(|line, at| {
            let deal = deals[at];
            line.text(minute(deal.time)).muted();
            line.cell(|ui| {
                match deal.kind {
                    DealKind::Sold => ui.badge("卖出").success(),
                    DealKind::Bought => ui.badge("买入").primary(),
                    DealKind::Listed => ui.badge("上架"),
                    DealKind::Cancelled => ui.badge("下架"),
                    DealKind::Other => ui.badge("其它"),
                };
            });
            line.cell(|ui| thumb(ui, tools.icons, &deal.goods.icon));
            line.text(if deal.goods.name.is_empty() { "—" } else { &deal.goods.name }).truncate();
            line.text(maybe_price(deal.price, if deal.currency > 0 { deal.currency } else { wallet }));
            line.text(if deal.partner.is_empty() { "—" } else { &deal.partner }).muted().truncate();
        });
    }
}
