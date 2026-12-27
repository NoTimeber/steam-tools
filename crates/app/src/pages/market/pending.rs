//! 出售的计算部分:库存叠成一种一行、定价、展开成一件件、上架前后的价格比较。

use steam::inventory::Item;
use steam::market::{Quote, Sale, fees};

use super::book::{Position, Side, position};
use super::{maybe_price, parse_price, plain, price};
use crate::pages::stock;

/// 同名的一堆。
#[derive(Debug, Clone, PartialEq)]
pub struct Stack {
    pub app: u32,
    /// 英文市场名
    pub name: String,
    pub title: String,
    pub icon: String,
    pub exterior: String,
    pub rarity: String,
    pub rarity_rgb: Option<u32>,
    /// 能上架的:(物品编号, 数量),先入库的在前
    pub ready: Vec<(u64, u32)>,
    pub total: u32,
    /// 能上架的件数
    pub sellable: u32,
    pub cooling: u32,
    /// 最早什么时候解除冷却
    pub next: Option<i64>,
}

impl Stack {
    pub fn note(&self, now: i64) -> String {
        let mut parts = Vec::new();
        if self.cooling > 0 {
            let next = self.next.map_or(String::new(), |at| format!("，最早 {} 解除", stock::short_time(at, now)));
            parts.push(format!("冷却 {} 件{next}", self.cooling));
        }
        let blocked = self.total - self.sellable - self.cooling;
        if blocked > 0 {
            parts.push(format!("不可出售 {blocked} 件"));
        }
        parts.join("；")
    }
}

/// 顺序按第一次出现的。
pub fn stacks(items: &[Item], now: i64) -> Vec<Stack> {
    let mut stacks: Vec<Stack> = Vec::new();
    let mut places = std::collections::HashMap::new();
    for item in items {
        let about = &item.about;
        let at = *places.entry(item.stack_key()).or_insert_with(|| {
            stacks.push(Stack {
                app: item.app,
                name: about.market_name.clone(),
                title: about.name.clone(),
                icon: about.icon.clone(),
                exterior: about.exterior.clone(),
                rarity: about.rarity.clone(),
                rarity_rgb: stock::rarity_rgb(item),
                ready: Vec::new(),
                total: 0,
                sellable: 0,
                cooling: 0,
                next: None,
            });
            stacks.len() - 1
        });
        let stack = &mut stacks[at];
        let amount = item.amount.max(1);
        stack.total += amount;
        if item.can_sell(now) {
            stack.sellable += amount;
            stack.ready.push((item.asset_id, amount));
        } else if let Some(until) = item.tradable_after.filter(|at| *at > now) {
            stack.cooling += amount;
            stack.next = Some(stack.next.map_or(until, |next| next.min(until)));
        }
    }
    stacks.iter_mut().for_each(|stack| stack.ready.sort_unstable());
    stacks
}

/// 待上架的一种。价格都是单件的。
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub stack: Stack,
    pub quantity: String,
    pub buyer: String,
    pub receive: String,
    /// 到手多少分,提交的就是它
    pub cents: Option<i64>,
    /// 展开了盘口、走势
    pub open: bool,
    pub chart: bool,
    pub book: [bool; 2],
}

impl Pending {
    pub fn new(stack: Stack) -> Self {
        Self {
            stack,
            quantity: "1".to_owned(),
            buyer: String::new(),
            receive: String::new(),
            cents: None,
            open: false,
            chart: false,
            book: [false; 2],
        }
    }

    /// 要卖几件;填错是 `None`。
    pub fn count(&self) -> Option<u32> {
        self.quantity.trim().parse().ok().filter(|count| (1..=self.stack.sellable).contains(count))
    }

    /// 填了买家付:反推到手。
    pub fn typed_buyer(&mut self) {
        self.cents = parse_price(&self.buyer).and_then(fees::receive_from);
        self.receive = self.cents.map(plain).unwrap_or_default();
    }

    /// 填了到手:正算买家付。
    pub fn typed_receive(&mut self) {
        self.cents = parse_price(&self.receive);
        self.buyer = self.buyer_pays().map(plain).unwrap_or_default();
    }

    /// 按买家付定价;低于最低价的不动。
    pub fn set_buyer(&mut self, cents: i64) {
        if cents >= fees::MIN_BUYER {
            self.buyer = plain(cents);
            self.typed_buyer();
        }
    }

    /// 买家实际付多少:有的价凑不出来,会比填的少 1 分。
    pub fn buyer_pays(&self) -> Option<i64> {
        self.cents.map(fees::buyer_pays)
    }

    /// 展开成一件件:先入库的先卖,成叠的一次卖要的那么多。
    pub fn sales(&self) -> Vec<Sale> {
        let (Some(receive), Some(mut left)) = (self.cents, self.count()) else { return Vec::new() };
        let mut sales = Vec::new();
        for (asset_id, amount) in &self.stack.ready {
            if left == 0 {
                break;
            }
            let amount = left.min(*amount);
            sales.push(Sale { app: self.stack.app, asset_id: *asset_id, amount, receive });
            left -= amount;
        }
        sales
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub pieces: i64,
    pub priced: usize,
    pub buyer: i64,
    pub receive: i64,
}

pub fn totals(pending: &[Pending]) -> Totals {
    let mut totals = Totals::default();
    for one in pending {
        let count = i64::from(one.count().unwrap_or(0));
        totals.pieces += count;
        if let (Some(receive), Some(buyer)) = (one.cents, one.buyer_pays()) {
            totals.priced += 1;
            totals.receive += receive * count;
            totals.buyer += buyer * count;
        }
    }
    totals
}

/// 还不能提交的原因。
pub fn problem(pending: &[Pending]) -> Option<String> {
    if pending.is_empty() {
        return Some("先在库存里勾选要上架的物品".to_owned());
    }
    pending.iter().find_map(|one| {
        let title = &one.stack.title;
        if one.count().is_none() {
            return Some(format!("「{title}」的数量要在 1 到 {} 之间", one.stack.sellable));
        }
        one.cents.is_none().then(|| format!("「{title}」还没定价（买家付至少 0.03）"))
    })
}

/// 库存刷新后换成新的;没有能卖的了就拿掉,数量太多就收紧。
pub fn rebind(pending: &mut Vec<Pending>, stacks: &[Stack]) {
    pending.retain_mut(|one| {
        let Some(stack) = stacks.iter().find(|stack| stack.name == one.stack.name && stack.sellable > 0) else {
            return false;
        };
        one.stack = stack.clone();
        if one.quantity.trim().parse::<u32>().is_ok_and(|count| count > stack.sellable) {
            one.quantity = stack.sellable.to_string();
        }
        true
    });
}

/// 上架前重查后,一种和定价时比有什么变化。
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub name: String,
    pub title: String,
    /// 有这个就是没核对成
    pub error: String,
    /// 为什么算变了;空的是没变
    pub reasons: Vec<&'static str>,
    pub lines: Vec<String>,
    /// 「你的价低于最高求购」
    pub warning: String,
    /// 新最低在售 −0.01
    pub suggestion: Option<i64>,
}

fn rank_text(at: Position) -> String {
    let (least, after) = if at.beyond { ("至少", "之后") } else { ("", "") };
    if at.ahead == 0 && !at.beyond {
        return "第 1 档（最低价）".to_owned();
    }
    format!("前面{least}有 {} 件更便宜（第 {} 档{after}）", at.ahead, at.level)
}

/// `before` 是定价时看到的;`after` 是刚查的,没查到时是原因。
pub fn check(one: &Pending, before: Option<&Quote>, after: Result<&Quote, String>, currency: i64) -> Check {
    let mut check = Check {
        name: one.stack.name.clone(),
        title: one.stack.title.clone(),
        error: String::new(),
        reasons: Vec::new(),
        lines: Vec::new(),
        warning: String::new(),
        suggestion: None,
    };
    let after = match after {
        Ok(after) => after,
        Err(error) => {
            check.error = error;
            return check;
        }
    };
    let Some(mine) = one.buyer_pays() else { return check };
    let below = |quote: &Quote| quote.highest_buy.is_some_and(|best| mine < best);
    let rank = |quote: &Quote| position(&quote.sells, Side::Sell, mine);
    if below(after) {
        let best = maybe_price(after.highest_buy, currency);
        check.warning = format!("你的价低于最高求购 {best}，可能卖亏了");
    }
    let Some(before) = before else {
        // 定价时没看到过盘口,没得比;低于求购价还是要提醒
        if below(after) {
            check.reasons.push("你的价低于最高求购");
        }
        return check;
    };
    if before.lowest_sell != after.lowest_sell {
        check.reasons.push("最低在售变了");
    }
    if let (Some(old), Some(new)) = (before.lowest_sell, after.lowest_sell)
        && mine <= old
        && mine > new
    {
        check.reasons.push("你的价不再是最低");
    }
    let (old, new) = (rank(before), rank(after));
    if new.ahead > old.ahead || new.level > old.level {
        check.reasons.push("名次变差了");
    }
    if below(after) && !below(before) {
        check.reasons.push("你的价低于最高求购了");
    }
    if !check.reasons.is_empty() {
        let lowest = |quote: &Quote| maybe_price(quote.lowest_sell, currency);
        check.lines = vec![
            format!("最低在售：{} → {}", lowest(before), lowest(after)),
            format!("你的单价：{}", price(mine, currency)),
            format!("名次：{} → {}", rank_text(old), rank_text(new)),
        ];
        check.suggestion = after.lowest_sell.map(|cents| cents - 1).filter(|cents| *cents >= fees::MIN_BUYER);
    }
    check
}

#[cfg(test)]
pub mod tests {
    use std::sync::Arc;

    use steam::inventory::About;
    use steam::market::Level;

    use super::*;

    pub fn item(asset_id: u64, name: &str, amount: u32, marketable: bool, tradable_after: Option<i64>) -> Item {
        let about = About { name: format!("{name}中"), market_name: name.into(), marketable, ..About::default() };
        Item { app: 730, asset_id, about: Arc::new(about), amount, tradable_after, wear: None, seed: None }
    }

    fn pending() -> Pending {
        let items = [item(9, "A", 1, true, None), item(3, "A", 5, true, None), item(4, "A", 1, true, None)];
        Pending::new(stacks(&items, 0).remove(0))
    }

    #[test]
    fn stacks_count_what_can_be_sold() {
        let items = [
            item(9, "A", 1, true, None),
            item(8, "B", 1, false, None),
            item(3, "A", 1, true, Some(500)),
            item(2, "A", 1, true, Some(300)),
            item(1, "A", 2, true, Some(50)),
        ];
        let stacks = stacks(&items, 100);
        assert_eq!(stacks.iter().map(|stack| stack.name.as_str()).collect::<Vec<_>>(), ["A", "B"]);
        let a = &stacks[0];
        assert_eq!((a.total, a.sellable, a.cooling, a.next), (5, 3, 2, Some(300)));
        assert_eq!(a.ready, [(1, 2), (9, 1)]);
        assert_eq!(stacks[1].note(100), "不可出售 1 件");
        assert!(a.note(100).starts_with("冷却 2 件，最早"));
    }

    #[test]
    fn both_prices_follow_each_other() {
        let mut one = pending();
        one.buyer = "1.00".into();
        one.typed_buyer();
        assert_eq!((one.receive.as_str(), one.cents, one.buyer_pays()), ("0.88", Some(88), Some(100)));
        one.receive = "1".into();
        one.typed_receive();
        assert_eq!((one.buyer.as_str(), one.cents), ("1.15", Some(100)));
        one.set_buyer(22);
        assert_eq!((one.buyer.as_str(), one.receive.as_str(), one.buyer_pays()), ("0.22", "0.19", Some(21)));
        one.set_buyer(2);
        assert_eq!(one.buyer, "0.22", "低于最低价的不填");
        one.buyer = "0.02".into();
        one.typed_buyer();
        assert_eq!((one.receive.as_str(), one.cents), ("", None));
    }

    #[test]
    fn older_items_are_sold_first() {
        let mut one = pending();
        assert!(one.sales().is_empty(), "没定价不提交");
        one.set_buyer(100);
        one.quantity = "6".into();
        let sales: Vec<_> = one.sales().iter().map(|sale| (sale.asset_id, sale.amount, sale.receive)).collect();
        assert_eq!(sales, [(3, 5, 88), (4, 1, 88)]);
        let sums = totals(&[one.clone(), pending()]);
        assert_eq!(sums, Totals { pieces: 7, priced: 1, buyer: 600, receive: 528 });
        for wrong in ["8", "0", "", "1.5"] {
            one.quantity = wrong.into();
            assert!(problem(std::slice::from_ref(&one)).unwrap().contains("1 到 7"), "{wrong}");
        }
        assert!(problem(&[pending()]).unwrap().contains("还没定价"));
        one.quantity = "7".into();
        assert_eq!(problem(&[one]), None);
    }

    #[test]
    fn a_new_inventory_replaces_the_old_one() {
        let (mut kept, mut gone) = (pending(), pending());
        kept.quantity = "7".into();
        gone.stack.name = "gone".into();
        let mut list = vec![kept, gone];
        rebind(&mut list, &stacks(&[item(4, "A", 2, true, None), item(5, "gone", 1, false, None)], 0));
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].quantity.as_str(), &list[0].stack.ready[..]), ("2", &[(4, 2)][..]));
    }

    fn quote(lowest: i64, quantity: i64, highest_buy: i64) -> Quote {
        let sells = vec![Level { price: lowest, quantity, total: quantity }];
        Quote { lowest_sell: Some(lowest), highest_buy: Some(highest_buy), sells, has_book: true, ..Quote::default() }
    }

    #[test]
    fn price_changes_are_noticed() {
        let mut one = pending();
        one.set_buyer(115);
        let before = quote(116, 3, 100);
        let reasons = |after: &Quote| check(&one, Some(&before), Ok(after), 23).reasons;
        assert!(reasons(&quote(116, 9, 90)).is_empty(), "只有求购价降了不算");
        let lower = check(&one, Some(&before), Ok(&quote(110, 3, 100)), 23);
        assert_eq!(lower.reasons, ["最低在售变了", "你的价不再是最低", "名次变差了"]);
        assert_eq!(lower.lines[0], "最低在售：¥1.16 → ¥1.10");
        assert_eq!(lower.suggestion, Some(109));
        let above = check(&one, Some(&before), Ok(&quote(116, 3, 120)), 23);
        assert_eq!(above.reasons, ["你的价低于最高求购了"]);
        assert!(above.warning.contains("¥1.20"));
        assert_eq!(check(&one, None, Ok(&quote(116, 3, 120)), 23).reasons, ["你的价低于最高求购"]);
        assert_eq!(check(&one, Some(&before), Err("限流".into()), 23).error, "限流");
    }
}
