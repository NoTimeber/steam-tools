//! 购物车:每个账号一份,按余额封顶。提交前要确认。

use std::collections::{BTreeMap, HashSet};

use cpui::Ui;
use steam::gc::Game;
use steam::shop::items::Item;

use super::{ROW, Seat, arrow, at, head, line, list_height};
use crate::core::purchase::{Cart, Catalog, Goods, MAX_QUANTITY, Task, afford, cost, units};
use crate::log::Level;
use crate::money;
use crate::pages::Cx;

const CONFIRM: &str = "submit-purchase";
/// 确认框里最多列几个账号
const LISTED: usize = 8;

#[derive(Default)]
pub struct CartPanel {
    /// 每个游戏:账号键 → 商品
    carts: [BTreeMap<String, Vec<Goods>>; 2],
    expanded: HashSet<String>,
    /// 点了提交、等确认的,和说明
    pending: Option<(Vec<Cart>, String)>,
    /// 刚开始的任务
    pub submitted: Option<Task>,
}

/// 按账号币种的最新单价和余额整理:不卖了或没有价格的去掉。
fn settled(goods: &[Goods], seat: &Seat, catalog: &Catalog) -> Vec<Goods> {
    let priced = goods.iter().filter_map(|one| {
        let item = catalog.find(one.def_index)?;
        let price = item.prices.get(seat.currency).filter(|price| *price > 0)?;
        Some(Goods { name: item.name.clone(), price, ..one.clone() })
    });
    afford(&priced.collect::<Vec<_>>(), seat.balance.unwrap_or(i64::MAX))
}

/// 确认框里的话。
fn spell(carts: &[Cart], game: Game) -> String {
    let count: u32 = carts.iter().map(|cart| units(&cart.goods)).sum();
    let mut lines = vec![format!("{} 个账号在 {} 商店买 {count} 件：", carts.len(), game.label())];
    for cart in carts.iter().take(LISTED) {
        let total = money::cents(cost(&cart.goods), &cart.currency);
        lines.push(format!("· {}：{} 件，{total}", cart.name, units(&cart.goods)));
    }
    if carts.len() > LISTED {
        lines.push(format!("· …等 {} 个账号", carts.len()));
    }
    lines.push("会直接从 Steam 钱包扣款。涨价的商品不会买。".to_owned());
    lines.join("\n")
}

impl CartPanel {
    /// 价格、余额或在线账号变了之后重新整理。
    pub fn settle(&mut self, game: Game, seats: &[Seat], catalog: &Catalog) {
        self.carts[at(game)].retain(|key, goods| {
            let Some(seat) = seats.iter().find(|seat| seat.key == *key) else { return false };
            *goods = settled(goods, seat, catalog);
            !goods.is_empty()
        });
    }

    /// 给每个选中的账号加一件。
    pub fn add(&mut self, cx: &mut Cx<'_>, game: Game, picked: &[Seat], item: &Item) {
        let mut added = 0;
        for seat in picked {
            let Some(price) = item.prices.get(seat.currency).filter(|price| *price > 0) else {
                let text = format!("{}：{} 没有这个账号币种的价格，没有加入", seat.name, item.name);
                cx.log.push(Level::Warn, text);
                continue;
            };
            let goods = self.carts[at(game)].entry(seat.key.clone()).or_default();
            let mut next = goods.clone();
            match next.iter_mut().find(|one| one.def_index == item.def_index) {
                Some(one) => one.quantity += 1,
                None => next.push(Goods { def_index: item.def_index, name: item.name.clone(), quantity: 1, price }),
            }
            let kept = afford(&next, seat.balance.unwrap_or(i64::MAX));
            if units(&kept) == units(&next) {
                *goods = kept;
                added += 1;
            } else {
                let has = goods.iter().find(|one| one.def_index == item.def_index).map_or(0, |one| one.quantity);
                let text = format!("{}：{} 已经到余额能买的上限（{has} 件）", seat.name, item.name);
                cx.log.push(Level::Warn, text);
            }
        }
        if added > 0 {
            cx.log.push(Level::Success, format!("{}：已加入 {added} 个账号的购物车", item.name));
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui<'_>,
        cx: &mut Cx<'_>,
        game: Game,
        (seats, picked): (&[Seat], &[Seat]),
        selected: &mut Vec<String>,
    ) {
        let carts = &mut self.carts[at(game)];
        let filled: Vec<&Seat> = picked.iter().filter(|seat| carts.contains_key(&seat.key)).collect();
        ui.row().w_fill().gap(6).items_center().children(|ui| {
            ui.heading("购物车");
            ui.spacer();
            let none = filled.is_empty();
            let tip = "购物车里的每件都按余额买满，前面的先占余额";
            if ui.button("最大购买数量").small().outline().disabled(none).tooltip(tip).clicked() {
                for seat in &filled {
                    if let Some(goods) = carts.get_mut(&seat.key) {
                        goods.iter_mut().for_each(|one| one.quantity = MAX_QUANTITY);
                        *goods = afford(goods, seat.balance.unwrap_or(i64::MAX));
                    }
                }
                cx.log.push(Level::Success, "已按余额为购物车设置最大购买数量");
            }
            if ui.button("清空").small().outline().disabled(none).clicked() {
                filled.iter().for_each(|seat| drop(carts.remove(&seat.key)));
                cx.log.push(Level::Success, format!("{} 内购购物车已清空", game.label()));
            }
            if ui.button("提交任务").small().primary().disabled(none).clicked() {
                let cart = |seat: &&Seat| Cart {
                    name: seat.name.clone(),
                    currency: seat.currency.to_owned(),
                    goods: carts[&seat.key].clone(),
                };
                let carts: Vec<Cart> = filled.iter().map(cart).collect();
                let text = spell(&carts, game);
                self.pending = Some((carts, text));
                ui.open_dialog(CONFIRM);
            }
        });

        let options: Vec<(String, String)> = seats
            .iter()
            .map(|seat| (seat.key.clone(), format!("{} · 余额 {}", seat.name, seat.balance_text())))
            .collect();
        ui.row().w_fill().gap(6).items_center().children(|ui| {
            ui.text("购买账户").text_sm().muted();
            let hint = if seats.is_empty() {
                "没有在线账户，先到「账户管理」登录"
            } else {
                "请选择在线账户"
            };
            ui.multi_combobox(selected, &options).placeholder(hint).w_fill();
            if ui.button("全选").small().ghost().disabled(seats.is_empty()).clicked() {
                *selected = seats.iter().map(|seat| seat.key.clone()).collect();
            }
            if ui.button("清空选择").small().ghost().disabled(selected.is_empty()).clicked() {
                selected.clear();
            }
        });
        let count: u32 = picked.iter().filter_map(|seat| carts.get(&seat.key)).map(|goods| units(goods)).sum();
        ui.flow().w_fill().gap(12).children(|ui| {
            for text in [
                format!("游戏：{}", game.label()),
                format!("已选账号：{}", picked.len()),
                format!("含商品账号：{}", filled.len()),
                format!("商品件数：{count}"),
            ] {
                ui.text(text).text_sm().muted();
            }
        });
        if picked.is_empty() {
            ui.text("先选择购买账户，再从商品列表加入购物车").muted();
            return;
        }
        ui.column().w_fill().children(|ui| self.table(ui, cx, game, picked));
    }

    fn table(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, game: Game, picked: &[Seat]) {
        let carts = &mut self.carts[at(game)];
        // 账号一行,展开后每件商品一行
        let mut rows: Vec<(&Seat, Option<usize>)> = Vec::new();
        for seat in picked {
            rows.push((seat, None));
            if self.expanded.contains(&seat.key) {
                rows.extend((0..carts.get(&seat.key).map_or(0, Vec::len)).map(|one| (seat, Some(one))));
            }
        }
        head(ui, &[("账户名", 0.0), ("余额", 84.0), ("消耗余额", 84.0), ("件数", 36.0), ("", 52.0)]);
        let mut clear = None;
        let mut change = None;
        ui.list(rows.len()).row_height(ROW).h(list_height(rows.len(), 360.0)).show(|ui, at| {
            let (seat, one) = rows[at];
            let goods = carts.get(&seat.key).map_or(&[][..], Vec::as_slice);
            let Some(one) = one.and_then(|one| goods.get(one)) else {
                line(ui).children(|ui| {
                    let open = self.expanded.contains(&seat.key);
                    let name = ui.row().w_fill().gap(6).items_center().rounded_sm();
                    let (_, name) = name.children_with_response(|ui| {
                        if !goods.is_empty() {
                            arrow(ui, open);
                        }
                        ui.text(&seat.name).truncate().w_fill();
                    });
                    if name.clicked() {
                        if open {
                            self.expanded.remove(&seat.key);
                        } else {
                            self.expanded.insert(seat.key.clone());
                        }
                    }
                    ui.text(seat.balance_text()).w(84).truncate();
                    ui.text(money::cents(cost(goods), seat.currency)).w(84).truncate();
                    ui.text(units(goods)).w(36);
                    ui.row().w(52).children(|ui| {
                        if ui.button("清空").small().ghost().disabled(goods.is_empty()).clicked() {
                            clear = Some(seat.key.clone());
                        }
                    });
                });
                return;
            };
            ui.key((&seat.key, one.def_index), |ui| {
                line(ui).pl(30).children(|ui| {
                    ui.text(&one.name).text_sm().truncate().w_fill().tooltip(&one.name);
                    ui.text(money::cents(one.price, seat.currency)).text_sm().w(76).truncate();
                    let mut quantity = one.quantity;
                    if ui.number_input(&mut quantity, 0..=MAX_QUANTITY).small().w(60).changed() {
                        change = Some((seat, one.def_index, quantity));
                    }
                    ui.row().w(52).children(|ui| {
                        if ui.button("移除").small().ghost().clicked() {
                            change = Some((seat, one.def_index, 0));
                        }
                    });
                });
            });
        });
        if let Some(key) = clear {
            carts.remove(&key);
        }
        if let Some((seat, def_index, quantity)) = change
            && let Some(goods) = carts.get_mut(&seat.key)
            && let Some(one) = goods.iter_mut().find(|one| one.def_index == def_index)
        {
            one.quantity = quantity;
            let name = one.name.clone();
            *goods = afford(goods, seat.balance.unwrap_or(i64::MAX));
            let kept = goods.iter().find(|one| one.def_index == def_index).map_or(0, |one| one.quantity);
            if kept != quantity {
                cx.log.push(Level::Warn, format!("{}：{name} 按余额最多买 {kept} 件，数量已调整", seat.name));
            }
        }
    }

    /// 确认框。点了确认并且开始了返回 true,任务在 `submitted` 里。
    pub fn confirm(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, game: Game) -> bool {
        let Some((carts, text)) = &self.pending else { return false };
        let dialog = ui.alert_dialog(CONFIRM, "确认内购下单？").description(text);
        if !dialog.confirm("确认购买").cancel("取消").confirmed() {
            return false;
        }
        let names: Vec<String> = carts.iter().map(|cart| store::account_key(&cart.name)).collect();
        let result = cx.core.submit_purchase(game, carts.clone());
        self.pending = None;
        match result {
            Ok(task) => {
                self.carts[at(game)].retain(|key, _| !names.contains(key));
                let text =
                    format!("{} 内购任务已创建：{} 个账号，{} 件商品", game.label(), task.accounts.len(), task.units());
                cx.done(ui, text);
                self.submitted = Some(task);
                true
            }
            Err(error) => {
                cx.failed(ui, format!("{} 内购任务没提交：{error}", game.label()));
                false
            }
        }
    }

    #[cfg(test)]
    pub fn put(&mut self, game: Game, key: &str, goods: Vec<Goods>) {
        self.expanded.insert(key.to_owned());
        self.carts[at(game)].insert(key.to_owned(), goods);
    }

    #[cfg(test)]
    pub fn units(&self, game: Game) -> u32 {
        self.carts[at(game)].values().map(|goods| units(goods)).sum()
    }

    #[cfg(test)]
    pub fn asking(&self) -> bool {
        self.pending.is_some()
    }
}

#[cfg(test)]
mod tests {
    use steam::shop::sheet::Prices;

    use super::super::tests::seat;
    use super::*;

    fn goods(def_index: u32, quantity: u32, price: i64) -> Goods {
        Goods { def_index, name: format!("商品{def_index}"), quantity, price }
    }

    #[test]
    fn carts_follow_prices_and_balances() {
        let item = |def_index, cny| Item {
            def_index,
            name: format!("新{def_index}"),
            category: "工具".into(),
            prices: Prices([("CNY".to_owned(), cny), ("USD".to_owned(), 1)].into()),
        };
        let catalog = Catalog { items: vec![item(1, 300), item(2, 100)], fetched_at: 0 };
        let cart = [goods(1, 2, 1), goods(2, 9, 1), goods(3, 1, 1)];
        let kept = settled(&cart, &seat("a", "CNY", Some(1000)), &catalog);
        let kept: Vec<(u32, u32, i64)> = kept.iter().map(|one| (one.def_index, one.quantity, one.price)).collect();
        assert_eq!(kept, [(1, 2, 300), (2, 4, 100)], "下架的去掉,后面的按剩下的余额");
        assert!(settled(&cart, &seat("a", "EUR", Some(1000)), &catalog).is_empty(), "不能拿美元价充数");
        assert_eq!(settled(&cart, &seat("a", "CNY", None), &catalog).len(), 2);

        let mut panel = CartPanel::default();
        panel.put(Game::Cs2, "a", cart.to_vec());
        panel.settle(Game::Cs2, &[], &catalog);
        assert_eq!(panel.units(Game::Cs2), 0, "下线的账号不留");
    }

    #[test]
    fn confirmation_lists_the_cost() {
        let cart = |name: &str| Cart { name: name.into(), currency: "CNY".into(), goods: vec![goods(1, 2, 300)] };
        let text = spell(&[cart("a"), cart("b")], Game::Cs2);
        assert!(text.contains("2 个账号在 CS2 商店买 4 件") && text.contains("· a：2 件，¥6.00"), "{text}");
    }
}
