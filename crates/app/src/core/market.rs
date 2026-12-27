//! 市场:查行情、挂求购、上架、下架和成交记录。会动钱和物品的步骤只由界面上点了确认才开始。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use steam::confirm::Confirmation;
use steam::cs2::Extras;
use steam::inventory::{self, InventoryError, Item};
use steam::market::names::{Link, Names, link, search_group};
use steam::market::{
    BuyOrder, DealPage, Goods, Listing, Market, MarketError, Placed, Point, Product, Quote, Region, Sale, Sold,
};
use store::account_key;
use tokio::sync::Semaphore;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

use super::{Core, Event, Shared, pool};
use crate::log::Level;

/// 词库用完再留一会,接着打字不用重新展开
const NAMES_KEPT: Duration = Duration::from_secs(30);
const READS_AT_ONCE: usize = 3;
/// 两件上架之间、两件下架之间隔多久
const SELL_GAP: Duration = Duration::from_millis(1500);
const REMOVE_GAP: Duration = Duration::from_millis(500);
/// 每上架这么多件就确认一次
const SELL_BATCH: usize = 50;
/// 找手机确认项最多找几轮,之间等多久
const CONFIRM_ROUNDS: usize = 4;
const CONFIRM_GAP: Duration = Duration::from_secs(3);
/// 求购确认后重新提交最多几次
const RESENDS: usize = 4;
const RESEND_GAP: Duration = Duration::from_millis(1500);
/// 手机确认的类型
const KIND_LISTING: i64 = 3;
const KIND_BUY_ORDER: i64 = 12;

/// 哪种钱包币种下的哪件商品。
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Topic {
    pub currency: i64,
    pub app: u32,
    pub name: String,
}

/// 要挂的求购。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bid {
    pub product: Product,
    /// 每件的价,分
    pub price: i64,
    /// 账号名、各要几件
    pub accounts: Vec<(String, u32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SellStatus {
    Listed,
    /// 还要手机或邮件确认
    Waiting,
    Failed,
}

/// 上架一件的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub status: SellStatus,
    pub note: String,
}

type Answer<T> = Result<T, String>;

/// 账号都用账号键。
pub enum MarketEvent {
    /// 搜的文字、找到的
    Found(String, Answer<Vec<Product>>),
    Quote(Topic, Answer<Quote>),
    Prices(Topic, Answer<Vec<Point>>),
    Orders(String, Answer<Vec<BuyOrder>>),
    Placed(String, Answer<()>),
    /// 账号、求购单编号
    Cancelled(String, String, Answer<()>),
    /// 能拿来卖的库存
    Stock(String, u32, Answer<Vec<Item>>),
    /// 一件上架有结果了;等确认的确认完再来一次
    Sent(u64, Outcome),
    /// 上架结束;出错或中途停了时带原因,后面的没有提交
    SellDone(Answer<()>),
    Listings(String, Answer<Vec<Listing>>),
    /// 账号、在售编号
    Removed(String, String, Answer<()>),
    /// 账号、从第几条起
    Deals(String, u32, Answer<DealPage>),
}

impl Core {
    /// 搜商品:文字、商品链接或分组链接。
    pub fn find_products(&mut self, text: String) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let names = Names::load();
            let result = match link(&text) {
                Some(Link::Item(product)) => Ok(vec![product]),
                Some(Link::Group { app, id }) => search_group(app, &id).await.map_err(|error| error.to_string()),
                None => Ok(names.search(&text)),
            };
            shared.send(Event::Market(MarketEvent::Found(text, result)));
            sleep(NAMES_KEPT).await;
            drop(names);
        });
    }

    /// 用这个账号查几件的行情,每件发一次 [`MarketEvent::Quote`]。
    pub fn load_quotes(&mut self, name: String, topics: Vec<Topic>) {
        for topic in topics {
            let (shared, slots, name) = (Arc::clone(&self.shared), Arc::clone(&self.quotes), name.clone());
            self.spawn(async move {
                let _slot = slots.acquire_owned().await;
                let result = shared.quote(&name, &topic).await;
                shared.send(Event::Market(MarketEvent::Quote(topic, result)));
            });
        }
    }

    pub fn load_prices(&mut self, name: String, topic: Topic) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let work = async {
                let (market, country) = (shared.market(&name).await?, shared.wallet(&name).1);
                let region = Region { currency: topic.currency, country: &country };
                let result = market.price_history(topic.app, &topic.name, region).await;
                result.map_err(|error| shared.explain_market(&name, error))
            };
            let result = work.await;
            shared.send(Event::Market(MarketEvent::Prices(topic, result)));
        });
    }

    /// 这些账号在 Steam 上挂着的求购单。
    pub fn load_orders(&mut self, names: Vec<String>) {
        self.for_each(names, READS_AT_ONCE, async |shared, name| {
            let work = async {
                let mut orders = shared
                    .market(&name)
                    .await?
                    .buy_orders()
                    .await
                    .map_err(|error| shared.explain_market(&name, error))?;
                translate(orders.iter_mut().map(|order| &mut order.goods));
                Ok(orders)
            };
            let result = work.await;
            shared.send(Event::Market(MarketEvent::Orders(account_key(&name), result)));
        });
    }

    /// 每个账号挂一张求购单,同时最多 `threads` 个。
    pub fn place_orders(&mut self, bid: Bid, threads: usize) {
        let Bid { product, price, accounts } = bid;
        let orders = accounts.into_iter().map(|(name, count)| (name, product.clone(), (price, count))).collect();
        self.for_each(orders, threads, async |shared, (name, product, amount): (String, Product, _)| {
            let result = shared.place(&name, &product, amount).await;
            shared.send(Event::Market(MarketEvent::Placed(account_key(&name), result)));
        });
    }

    pub fn cancel_order(&mut self, name: String, id: String) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let work = async {
                let market = shared.market(&name).await?;
                market.cancel_order(&id).await.map_err(|error| shared.explain_market(&name, error))
            };
            let result = work.await;
            shared.send(Event::Market(MarketEvent::Cancelled(account_key(&name), id, result)));
        });
    }

    /// 读一个游戏的库存来卖:不进游戏、不连 GC,冷却只看 Steam 说能不能上架。
    pub fn load_stock(&mut self, name: String, app: u32) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let result = shared.stock(&name, app).await;
            shared.send(Event::Market(MarketEvent::Stock(account_key(&name), app, result)));
        });
    }

    /// 用一个账号一件件上架(都是同一个游戏的),每件发 [`MarketEvent::Sent`],最后发 [`MarketEvent::SellDone`]。
    pub fn sell(&mut self, name: String, sales: Vec<Sale>, stop: CancellationToken) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let result = shared.sell(&name, &sales, &stop).await;
            shared.send(Event::Market(MarketEvent::SellDone(result)));
        });
    }

    pub fn load_listings(&mut self, names: Vec<String>) {
        self.for_each(names, READS_AT_ONCE, async |shared, name| {
            let work = async {
                let mut listings = shared
                    .market(&name)
                    .await?
                    .listings()
                    .await
                    .map_err(|error| shared.explain_market(&name, error))?;
                translate(listings.iter_mut().map(|listing| &mut listing.goods));
                Ok(listings)
            };
            let result = work.await;
            shared.send(Event::Market(MarketEvent::Listings(account_key(&name), result)));
        });
    }

    /// 一件件下架:(账号名, 在售编号)。
    pub fn remove_listings(&mut self, listings: Vec<(String, String)>) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let mut markets: HashMap<String, Answer<Market>> = HashMap::new();
            for (at, (name, id)) in listings.into_iter().enumerate() {
                if at > 0 {
                    sleep(REMOVE_GAP).await;
                }
                if !markets.contains_key(&name) {
                    markets.insert(name.clone(), shared.market(&name).await);
                }
                let result = match &markets[&name] {
                    Ok(market) => market.remove_listing(&id).await.map_err(|error| shared.explain_market(&name, error)),
                    Err(error) => Err(error.clone()),
                };
                shared.send(Event::Market(MarketEvent::Removed(account_key(&name), id, result)));
            }
        });
    }

    pub fn load_deals(&mut self, name: String, start: u32, size: u32) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let work = async {
                let market = shared.market(&name).await?;
                let mut page = market.deals(start, size).await.map_err(|error| shared.explain_market(&name, error))?;
                translate(page.deals.iter_mut().map(|deal| &mut deal.goods));
                Ok(page)
            };
            let result = work.await;
            shared.send(Event::Market(MarketEvent::Deals(account_key(&name), start, result)));
        });
    }

    /// 每个账号做一遍,同时最多 `at_once` 个。
    pub(super) fn for_each<T, F, W>(&mut self, items: Vec<T>, at_once: usize, work: W)
    where
        T: Send + 'static,
        F: Future<Output = ()> + Send + 'static,
        W: Fn(Arc<Shared>, T) -> F + Clone + Send + 'static,
    {
        let slots = Arc::new(Semaphore::new(at_once));
        for item in items {
            let (shared, slots, work) = (Arc::clone(&self.shared), Arc::clone(&slots), work.clone());
            self.spawn(async move {
                let _slot = slots.acquire_owned().await;
                work(shared, item).await;
            });
        }
    }
}

/// 词库里有中文名的换成中文。
fn translate<'g>(goods: impl Iterator<Item = &'g mut Goods>) {
    let mut goods = goods.peekable();
    if goods.peek().is_none() {
        return;
    }
    let names = Names::load();
    for goods in goods {
        let zh = names.zh(goods.app, &goods.market_name);
        if !zh.is_empty() {
            goods.name = zh;
        }
    }
}

/// 这张求购单的确认项:编号对得上的;对不上时,挂单后新冒出来的求购确认只有一条才算。
fn own_confirmation<'c>(
    list: &'c [Confirmation],
    placed: &Placed,
    before: Option<&HashSet<String>>,
) -> Option<&'c Confirmation> {
    let same = |id: &str, wanted: &str| !wanted.is_empty() && id == wanted;
    let named = list.iter().find(|item| {
        same(&item.id, &placed.confirmation_id)
            || same(&item.creator, &placed.confirmation_id)
            || same(&item.creator, &placed.order_id)
    });
    named.or_else(|| {
        let before = before?;
        let mut fresh = list.iter().filter(|item| item.kind == KIND_BUY_ORDER && !before.contains(&item.id));
        fresh.next().filter(|_| fresh.next().is_none())
    })
}

/// 库存里现在能上架的那件;不能时说明原因。
fn check_sale(sale: &Sale, items: &[Item], now: i64) -> Answer<()> {
    let Some(item) = items.iter().find(|item| item.asset_id == sale.asset_id) else {
        return Err("库存里没有这件了（可能已上架或已交易）".to_owned());
    };
    if !item.can_sell(now) {
        return Err("这件现在不能上架（冷却中，或不能在市场出售）".to_owned());
    }
    if sale.amount > item.amount {
        return Err(format!("数量超出库存（只有 {} 个）", item.amount));
    }
    Ok(())
}

impl Shared {
    async fn market(&self, name: &str) -> Answer<Market> {
        let session = self.web_session(name).await?;
        let proxy = self.proxy_for(name)?.map(|(proxy, slot)| pool::endpoint(&proxy, slot.index));
        Market::new(proxy.as_ref(), &session.steam_id, &session.cookie_header)
            .map_err(|error| self.explain_market(name, error))
    }

    fn explain_market(&self, name: &str, error: MarketError) -> String {
        if error == MarketError::NeedLogin { self.web_expired(name) } else { error.to_string() }
    }

    /// 钱包币种(不知道是 0)和国家。
    fn wallet(&self, name: &str) -> (i64, String) {
        let accounts = self.store().accounts().unwrap_or_default();
        let account = accounts.into_iter().find(|account| account.key() == account_key(name));
        account.map(|account| (account.currency.unwrap_or(0), account.country)).unwrap_or_default()
    }

    async fn quote(&self, name: &str, topic: &Topic) -> Answer<Quote> {
        let market = self.market(name).await?;
        let country = self.wallet(name).1;
        Ok(market.quote(topic.app, &topic.name, Region { currency: topic.currency, country: &country }).await)
    }

    async fn place(&self, name: &str, product: &Product, amount: (i64, u32)) -> Answer<()> {
        let currency = self.wallet(name).0;
        let market = self.market(name).await?;
        let mut confirmer = self.confirmer(name).ok();
        // 挂单前先记下已有的确认项,挂单后新冒出来的就是这一单
        let mut before = None;
        if let Some(confirmer) = &mut confirmer {
            match confirmer.list().await {
                Ok(list) => before = Some(list.into_iter().map(|item| item.id).collect::<HashSet<_>>()),
                Err(error) => self.log(Level::Warn, format!("{name}：挂单前没读到确认列表：{error}")),
            }
        }
        let submit = async |confirmation: &str| {
            let result = market.place_order(product.app, &product.name, currency, amount, confirmation).await;
            result.map_err(|error| self.explain_market(name, error))
        };
        let placed = submit("").await?;
        if !placed.need_confirm {
            return Ok(());
        }
        let Some(mut confirmer) = confirmer else {
            return Err("已提交，还要在 Steam 手机 App 里确认（没有导入 maFile，不能自动确认）".to_owned());
        };
        let by_hand = |reason: String| format!("已提交，但没能自动确认：{reason}（请在 Steam 手机 App 里确认）");
        let mut confirmed = false;
        for round in 0..CONFIRM_ROUNDS {
            if round > 0 {
                sleep(CONFIRM_GAP).await;
            }
            let list = confirmer.list().await.map_err(|error| by_hand(self.explain(name, &error)))?;
            if let Some(own) = own_confirmation(&list, &placed, before.as_ref()) {
                let result = confirmer.respond(std::slice::from_ref(own), true).await;
                result.map_err(|error| by_hand(self.explain(name, &error)))?;
                confirmed = true;
                break;
            }
        }
        if !confirmed {
            return Err(by_hand("没找到这一单的确认项".to_owned()));
        }
        // 确认后要带着编号再提交一次,Steam 才真正挂上。没有编号时再提交会变成另一单
        let unsure = "已手机确认，但 Steam 没说挂上了，刷新「我的求购单」看看";
        if placed.confirmation_id.is_empty() {
            return Err(unsure.to_owned());
        }
        for round in 0..RESENDS {
            if round > 0 {
                sleep(RESEND_GAP).await;
            }
            let again = submit(&placed.confirmation_id).await?;
            if !again.order_id.is_empty() {
                return Ok(());
            }
            if !again.need_confirm {
                break;
            }
        }
        Err(unsure.to_owned())
    }

    async fn stock(&self, name: &str, app: u32) -> Answer<Vec<Item>> {
        let session = self.web_session(name).await?;
        let proxy = self.proxy_for(name)?.map(|(proxy, slot)| pool::endpoint(&proxy, slot.index));
        let (steam_id, cookie) = (&session.steam_id, &session.cookie_header);
        inventory::fetch(app, proxy.as_ref(), steam_id, cookie, &Extras::new()).await.map_err(|error| match error {
            InventoryError::NeedLogin => self.web_expired(name),
            error => error.to_string(),
        })
    }

    fn sent(&self, asset_id: u64, status: SellStatus, note: impl Into<String>) {
        self.send(Event::Market(MarketEvent::Sent(asset_id, Outcome { status, note: note.into() })));
    }

    async fn sell(&self, name: &str, sales: &[Sale], stop: &CancellationToken) -> Answer<()> {
        let Some(first) = sales.first() else { return Ok(()) };
        // 先拿最新的库存核对
        let items = self.stock(name, first.app).await?;
        let market = self.market(name).await?;
        let mut asked = false;
        for batch in sales.chunks(SELL_BATCH) {
            let mut waiting = Vec::new();
            let mut ended = Ok(());
            for sale in batch {
                if stop.is_cancelled() {
                    ended = Err("已停止".to_owned());
                    break;
                }
                if let Err(reason) = check_sale(sale, &items, Utc::now().timestamp()) {
                    self.sent(sale.asset_id, SellStatus::Failed, reason);
                    continue;
                }
                if asked {
                    sleep(SELL_GAP).await;
                }
                asked = true;
                match market.sell(sale).await {
                    Ok(Sold::Listed) => self.sent(sale.asset_id, SellStatus::Listed, "已上架"),
                    Ok(Sold::NeedEmail) => {
                        self.sent(sale.asset_id, SellStatus::Waiting, "要在邮箱里确认（Steam 已发邮件）");
                    }
                    Ok(Sold::NeedMobile) => {
                        self.sent(sale.asset_id, SellStatus::Waiting, "等手机确认");
                        waiting.push(sale);
                    }
                    Ok(Sold::Refused(reason)) => self.sent(sale.asset_id, SellStatus::Failed, reason),
                    // 登录失效或限流时再试别的也没用
                    Err(error @ (MarketError::NeedLogin | MarketError::RateLimited)) => {
                        let reason = self.explain_market(name, error);
                        self.sent(sale.asset_id, SellStatus::Failed, reason.clone());
                        ended = Err(reason);
                        break;
                    }
                    Err(error) => self.sent(sale.asset_id, SellStatus::Failed, error.to_string()),
                }
            }
            if !waiting.is_empty() {
                self.confirm_sales(name, &market, waiting).await;
            }
            ended?;
        }
        Ok(())
    }

    /// 手机确认刚上架的这几件;只确认编号对得上的,别的一概不碰。
    async fn confirm_sales(&self, name: &str, market: &Market, mut waiting: Vec<&Sale>) {
        let mut confirmer = match self.confirmer(name) {
            Ok(confirmer) => confirmer,
            Err(reason) => {
                for sale in waiting {
                    self.sent(sale.asset_id, SellStatus::Waiting, format!("要在 Steam 手机 App 里确认（{reason}）"));
                }
                return;
            }
        };
        let mut problem = String::new();
        for round in 0..CONFIRM_ROUNDS {
            if waiting.is_empty() {
                return;
            }
            if round > 0 {
                sleep(CONFIRM_GAP).await;
            }
            let work = async {
                let listings = market.to_confirm().await.map_err(|error| self.explain_market(name, error))?;
                let list = confirmer.list().await.map_err(|error| self.explain(name, &error))?;
                let found = match_sales(&waiting, &listings, &list);
                let own: Vec<Confirmation> = found.iter().map(|(_, item)| (*item).clone()).collect();
                confirmer.respond(&own, true).await.map_err(|error| self.explain(name, &error))?;
                Ok::<_, String>(found.iter().map(|(asset_id, _)| *asset_id).collect::<HashSet<u64>>())
            };
            match work.await {
                Ok(done) => {
                    problem.clear();
                    for asset_id in &done {
                        self.sent(*asset_id, SellStatus::Listed, "已上架（已自动手机确认）");
                    }
                    waiting.retain(|sale| !done.contains(&sale.asset_id));
                }
                Err(error) => problem = error,
            }
        }
        if problem.is_empty() {
            "没找到对应的确认项".clone_into(&mut problem);
        }
        for sale in waiting {
            let note = format!("已提交，但没能自动确认：{problem}（请在手机上确认）");
            self.sent(sale.asset_id, SellStatus::Waiting, note);
        }
    }
}

/// 等确认的几件各自对应哪个确认项:先按上架前的物品编号找到在售,再按在售编号找确认项。
fn match_sales<'c>(sales: &[&Sale], listings: &[Listing], list: &'c [Confirmation]) -> Vec<(u64, &'c Confirmation)> {
    let find = |sale: &Sale| {
        let asset_id = sale.asset_id.to_string();
        let listing = listings.iter().find(|one| one.goods.app == sale.app && one.goods.asset_id == asset_id)?;
        list.iter().find(|item| item.kind == KIND_LISTING && item.creator == listing.id)
    };
    sales.iter().filter_map(|sale| Some((sale.asset_id, find(sale)?))).collect()
}

#[cfg(test)]
mod tests {
    use steam::inventory::About;
    use steam::market::{CS2, TF2};

    use super::*;

    fn confirmation(id: &str, creator: &str, kind: i64) -> Confirmation {
        let mut item = Confirmation::default();
        (item.id, item.creator, item.kind) = (id.into(), creator.into(), kind);
        item
    }

    #[test]
    fn only_the_new_order_is_confirmed() {
        let placed = |confirmation: &str, order: &str| Placed {
            confirmation_id: confirmation.into(),
            order_id: order.into(),
            need_confirm: true,
        };
        let list = [confirmation("1", "10", 12), confirmation("2", "20", 2), confirmation("3", "30", 12)];
        let found = |placed: &Placed, before: Option<&[&str]>| {
            let before = before.map(|ids| ids.iter().map(|id| (*id).to_owned()).collect());
            own_confirmation(&list, placed, before.as_ref()).map(|item| item.id.clone())
        };
        assert_eq!(found(&placed("3", ""), None).as_deref(), Some("3"));
        assert_eq!(found(&placed("30", ""), None).as_deref(), Some("3"));
        assert_eq!(found(&placed("99", "10"), None).as_deref(), Some("1"));
        assert_eq!(found(&placed("", ""), Some(&["1"])).as_deref(), Some("3"), "2 是交易报价,不算");
        assert_eq!(found(&placed("", ""), Some(&[])), None, "有两条新的,分不清");
        assert_eq!(found(&placed("", ""), Some(&["1", "3"])), None, "新的只有一条交易报价,不能碰");
        assert_eq!(found(&placed("", ""), None), None, "没有挂单前的列表,分不清");
    }

    #[test]
    fn only_these_sales_are_confirmed() {
        let sale = |asset_id| Sale { app: CS2, asset_id, amount: 1, receive: 1 };
        let listing = |id: &str, app, asset_id: &str| Listing {
            id: id.into(),
            goods: Goods { app, asset_id: asset_id.into(), ..Goods::default() },
            ..Listing::default()
        };
        let listings = [listing("L1", CS2, "1"), listing("L2", TF2, "2"), listing("L9", CS2, "9")];
        let list = [confirmation("a", "L9", 3), confirmation("b", "L1", 3), confirmation("c", "L2", 3)];
        let (one, two) = (sale(1), sale(2));
        let found = match_sales(&[&one, &two], &listings, &list);
        assert_eq!(found.iter().map(|(asset, item)| (*asset, item.id.as_str())).collect::<Vec<_>>(), [(1, "b")]);
        assert!(match_sales(&[&one], &listings, &[confirmation("b", "L1", 2)]).is_empty(), "类型不是上架");
    }

    #[test]
    fn sales_are_checked_against_the_inventory() {
        let about = About { market_name: "Case".into(), marketable: true, ..About::default() };
        let item = |asset_id, amount, tradable_after| Item {
            app: CS2,
            asset_id,
            about: Arc::new(about.clone()),
            amount,
            tradable_after,
            wear: None,
            seed: None,
        };
        let items = [item(1, 1, None), item(2, 5, None), item(3, 1, Some(200))];
        let check = |asset_id, amount| check_sale(&Sale { app: CS2, asset_id, amount, receive: 1 }, &items, 100);
        assert_eq!((check(1, 1), check(2, 5)), (Ok(()), Ok(())));
        assert!(check(2, 6).unwrap_err().contains("只有 5 个"));
        assert!(check(3, 1).unwrap_err().contains("冷却"));
        assert!(check(4, 1).unwrap_err().contains("没有这件"));
    }
}
