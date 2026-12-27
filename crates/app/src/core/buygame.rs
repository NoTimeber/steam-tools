//! 买游戏:查 subid、买之前按各账号的区域查价、逐个账号购买。
//! 真实购买只由界面上点了确认才开始,每个账号最多付一次款。

use std::sync::Arc;
use std::time::Duration;

use steam::checkout::{Checkout, Order, Package, Paid};
use store::{Paying, UnsurePayment, account_key};
use tokio::time::sleep;

use super::{Core, Event, Shared, online, pool};
use crate::log::Level;
use crate::money;

const READS_AT_ONCE: usize = 3;
/// 换新的网页登录最多等多久
const REFRESH_TRIES: u32 = 40;
const REFRESH_GAP: Duration = Duration::from_millis(500);

/// 商店国家和钱包币种都一样的账号,价格也一样。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region {
    pub country: String,
    /// 钱包币种编号
    pub currency: i64,
    /// 账号名
    pub names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Queued,
    Running,
    /// 试运行通过
    Verified,
    Bought,
    /// 没买成,没有扣款
    Failed(String),
    /// 付款发出去了,没等到结果
    Unsure(String),
}

/// 一个账号买到哪一步了。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub state: State,
    /// 最终价,分
    pub total: Option<i64>,
    pub transaction: String,
}

impl Progress {
    pub fn new(state: State) -> Self {
        Self { state, total: None, transaction: String::new() }
    }
}

pub enum GameEvent {
    /// 按谁的区域查的(账号键,没有为空)、subid、结果
    Found(String, u32, Result<Package, String>),
    /// 第几次查价;各区域买全部游戏的总价(分)
    Priced(u64, Vec<(Region, Result<i64, String>)>),
    /// 账号键、进度
    Progress(String, Progress),
    /// 交易号、再查一次的结果;没查成是错误
    Checked(String, Result<Paid, String>),
}

impl Core {
    /// 查这些 subid 是什么、卖多少;`viewer` 是账号名,没有就按美国查。
    pub fn find_games(&mut self, viewer: Option<String>, ids: Vec<u32>) {
        let items = ids.into_iter().map(|id| (viewer.clone(), id)).collect();
        self.for_each(items, READS_AT_ONCE, async |shared, (viewer, id): (Option<String>, u32)| {
            let key = viewer.as_deref().map(account_key).unwrap_or_default();
            let result = shared.package(viewer.as_deref(), id).await;
            shared.send(Event::BuyGame(GameEvent::Found(key, id, result)));
        });
    }

    /// 付款前按每个区域查一遍总价,给确认框用。
    pub fn price_games(&mut self, run: u64, names: Vec<String>, ids: Vec<u32>) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let mut prices = Vec::new();
            let located = names.into_iter().map(|name| (shared.store_region(&name), name));
            for region in regions(located) {
                let result = shared.total(&region, &ids).await;
                prices.push((region, result));
            }
            shared.send(Event::BuyGame(GameEvent::Priced(run, prices)));
        });
    }

    /// 每个账号(名字、同意的总价)买这些游戏,同时最多 `threads` 个。总价是 `None` 的只试运行,不扣款。
    pub fn buy_games(&mut self, accounts: Vec<(String, Option<i64>)>, ids: Vec<u32>, threads: usize) {
        let ids: Arc<[u32]> = ids.into();
        let items = accounts.into_iter().map(|(name, approved)| (name, approved, Arc::clone(&ids))).collect();
        self.for_each(items, threads, async |shared, (name, approved, ids): (String, Option<i64>, Arc<[u32]>)| {
            shared.progress(&name, Progress::new(State::Running));
            let progress = shared.buy(&name, approved, &ids).await;
            shared.progress(&name, progress);
        });
    }

    /// 再查一次没等到结果的交易,只读。
    pub fn check_purchase(&mut self, name: String, transaction: String) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let result = match shared.checkout(&name).await {
                Ok((checkout, _)) => Ok(checkout.check(&transaction).await),
                Err(error) => Err(error),
            };
            if let Ok(Paid::Done | Paid::Failed(_)) = result {
                shared.settled(&name, &transaction);
            }
            shared.send(Event::BuyGame(GameEvent::Checked(transaction, result)));
        });
    }

    /// 付款发出去了、还没核实结果的。
    pub fn unsure_payments(&self) -> Result<Vec<UnsurePayment>, String> {
        self.store().unsure_payments(Paying::Game).map_err(|error| error.to_string())
    }

    /// 用户说这笔已经核实过了。
    pub fn forget_payment(&self, transaction: &str) -> Result<(), String> {
        self.store().remove_unsure_payment(Paying::Game, transaction).map_err(|error| error.to_string())
    }
}

/// 国家和币种都一样的账号归到一起。
fn regions(accounts: impl Iterator<Item = ((i64, String), String)>) -> Vec<Region> {
    let mut regions: Vec<Region> = Vec::new();
    for ((currency, country), name) in accounts {
        match regions.iter_mut().find(|one| one.country == country && one.currency == currency) {
            Some(region) => region.names.push(name),
            None => regions.push(Region { country, currency, names: vec![name] }),
        }
    }
    regions
}

fn failed(reason: impl Into<String>) -> Progress {
    Progress::new(State::Failed(reason.into()))
}

impl Shared {
    fn progress(&self, name: &str, progress: Progress) {
        self.send(Event::BuyGame(GameEvent::Progress(account_key(name), progress)));
    }

    /// 用账号的网页登录和代理结算;另外返回用的 cookie。
    async fn checkout(&self, name: &str) -> Result<(Checkout, String), String> {
        let session = self.web_session(name).await?;
        let proxy = self.proxy_for(name)?.map(|(proxy, slot)| pool::endpoint(&proxy, slot.index));
        Ok((Checkout::new(proxy.as_ref(), &session.cookie_header)?, session.cookie_header))
    }

    /// 钱包币种和商店国家;国家不知道就用登录时的,再没有按美国。
    fn store_region(&self, name: &str) -> (i64, String) {
        let accounts = self.store().accounts().unwrap_or_default();
        let key = account_key(name);
        let account = accounts.into_iter().find(|account| account.key() == key);
        let (currency, country) =
            account.map(|account| (account.currency.unwrap_or(0), account.country)).unwrap_or_default();
        let login = self.facts().get(&key).map(|facts| facts.login_country.clone()).unwrap_or_default();
        let known = [country, login].into_iter().map(|country| country.trim().to_uppercase());
        let usable = |country: &String| country.len() == 2 && country.bytes().all(|byte| byte.is_ascii_uppercase());
        (currency, known.into_iter().find(usable).unwrap_or_else(|| "US".to_owned()))
    }

    async fn package(&self, viewer: Option<&str>, id: u32) -> Result<Package, String> {
        match viewer {
            Some(name) => {
                let country = self.store_region(name).1;
                self.checkout(name).await?.0.package(id, &country).await
            }
            None => Checkout::new(None, "")?.package(id, "US").await,
        }
    }

    async fn total(&self, region: &Region, ids: &[u32]) -> Result<i64, String> {
        let name = region.names.first().ok_or("没有账号")?;
        let (checkout, _) = self.checkout(name).await?;
        let mut total = 0;
        for id in ids {
            let package =
                checkout.package(*id, &region.country).await.map_err(|error| format!("subid {id}：{error}"))?;
            total += price_in(&package, region.currency)?;
        }
        Ok(total)
    }

    async fn buy(&self, name: &str, approved: Option<i64>, ids: &[u32]) -> Progress {
        if approved.is_some() {
            match self.store().has_unsure_payment(Paying::Game, name) {
                Ok(false) => {}
                Ok(true) => return failed("上次付款的结果还没核实"),
                Err(error) => return failed(format!("读不出有没有待核实的付款：{error}")),
            }
        }
        let (checkout, token) = match self.sign_in(name).await {
            Ok(ready) => ready,
            Err(error) => return failed(error),
        };
        let (currency, country) = self.store_region(name);
        let order = Order { packages: ids, country: &country, currency, approved };
        let prepared = match checkout.prepare(&token, &order).await {
            Ok(prepared) => prepared,
            Err(error) => return failed(error),
        };
        let (total, transaction) = (Some(prepared.total), prepared.transaction.clone());
        let state = if approved.is_none() {
            State::Verified
        } else {
            // 先记下交易号,万一中途出事也能对账
            self.log(Level::Info, format!("{name}：核对无误，开始付款，交易号 {transaction}"));
            self.pay_once(name, &transaction, checkout.pay(prepared)).await
        };
        Progress { state, total, transaction }
    }

    /// 先把这笔记成待核实再付款,有明确结果才划掉:付到一半软件关了,重开后也不会再买一次。
    async fn pay_once(&self, name: &str, transaction: &str, pay: impl Future<Output = Paid>) -> State {
        let unsure = |reason: &str| UnsurePayment {
            name: name.to_owned(),
            transaction: transaction.to_owned(),
            reason: reason.to_owned(),
        };
        let saved = self.store().save_unsure_payment(Paying::Game, unsure("付款时软件关了"));
        if let Err(error) = saved {
            return State::Failed(format!("存不下交易记录，没有付款：{error}"));
        }
        match pay.await {
            Paid::Done => {
                self.settled(name, transaction);
                State::Bought
            }
            Paid::Failed(reason) => {
                self.settled(name, transaction);
                State::Failed(reason)
            }
            Paid::Unsure(reason) => {
                // 存不上也不要紧,前面那条还在
                let _ = self.store().save_unsure_payment(Paying::Game, unsure(&reason));
                State::Unsure(reason)
            }
        }
    }

    fn settled(&self, name: &str, transaction: &str) {
        let removed = self.store().remove_unsure_payment(Paying::Game, transaction);
        if let Err(error) = removed {
            self.log(Level::Warn, format!("{name}：交易 {transaction} 有结果了，但待核实的记录没删掉：{error}"));
        }
    }

    /// 登录好、拿到令牌的结算;商店不认旧的网页登录时换一次新的。
    async fn sign_in(&self, name: &str) -> Result<(Checkout, String), String> {
        let (checkout, cookie) = self.checkout(name).await?;
        let renew = async |error: String| {
            self.log(Level::Warn, format!("{name}：没取到商店令牌（{error}），换一次网页登录再试"));
            if self.fresh_login(name, &cookie).await { Some(self.checkout(name).await.ok()?.0) } else { None }
        };
        checkout.sign_in(renew).await
    }

    /// 让在线账号换新的网页 cookie,等到真的换了。
    pub(super) async fn fresh_login(&self, name: &str, old: &str) -> bool {
        if !online::refresh_web(self, name) {
            return false;
        }
        for _ in 0..REFRESH_TRIES {
            sleep(REFRESH_GAP).await;
            let session = self.store().session(name).ok().flatten().unwrap_or_default();
            if !session.cookie_header.is_empty() && session.cookie_header != old {
                return true;
            }
        }
        false
    }
}

/// 这个钱包买它要多少;币种对不上时不能拿来核对。
fn price_in(package: &Package, currency: i64) -> Result<i64, String> {
    let name = &package.name;
    if !package.available {
        return Err(format!("「{name}」现在不能买（没有价格）"));
    }
    if package.price > 0 && package.currency != money::iso(currency) {
        let wallet = match money::iso(currency) {
            "" => "未知币种",
            iso => iso,
        };
        return Err(format!("「{name}」在商店按 {} 卖，钱包是 {wallet}", package.currency));
    }
    Ok(package.price)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use store::{NewAccount, Store};

    use super::*;

    #[test]
    fn prices_must_be_in_the_wallet_currency() {
        let package =
            |price, currency: &str| Package { price, currency: currency.into(), available: true, ..Package::default() };
        assert_eq!(price_in(&package(1499, "USD"), 1), Ok(1499));
        assert_eq!(price_in(&package(0, ""), 1), Ok(0));
        assert!(price_in(&package(1499, "USD"), 3).unwrap_err().contains("EUR"));
        assert!(price_in(&package(1499, "USD"), 0).unwrap_err().contains("未知币种"));
        assert!(price_in(&Package::default(), 1).is_err());
    }

    #[test]
    fn accounts_with_the_same_prices_are_grouped() {
        let account = |name: &str, country: &str, currency| ((currency, country.to_owned()), name.to_owned());
        let accounts = [account("a", "US", 1), account("b", "CN", 23), account("c", "US", 1), account("d", "AR", 1)];
        let names: Vec<_> = regions(accounts.into_iter()).into_iter().map(|region| region.names).collect();
        assert_eq!(names, [vec!["a", "c"], vec!["b"], vec!["d"]]);
    }

    /// 付款发出前就要记下;有明确结果才删,没核实之前不能再买。
    #[test]
    fn payments_are_written_down_before_they_are_sent() {
        let core = Core::new(Store::in_memory().unwrap());
        let shared = &core.shared;
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for (paid, kept) in [(Paid::Done, 0), (Paid::Failed("余额不足".into()), 0), (Paid::Unsure("超时".into()), 1)]
        {
            runtime.block_on(shared.pay_once("Fake", "9001", async {
                assert_eq!(shared.store().unsure_payments(Paying::Game).unwrap()[0].transaction, "9001");
                paid
            }));
            assert_eq!(core.unsure_payments().unwrap().len(), kept);
        }
        assert_eq!(core.unsure_payments().unwrap()[0].reason, "超时");
        let again = runtime.block_on(shared.buy("fake", Some(1), &[10]));
        assert_eq!(again.state, State::Failed("上次付款的结果还没核实".into()));
        core.forget_payment("9001").unwrap();
        let again = runtime.block_on(shared.buy("fake", Some(1), &[10]));
        assert!(!matches!(again.state, State::Failed(reason) if reason.contains("核实")));

        // 记不下来就不付款
        core.store().set_setting("desktop.buygame.unsure", &"坏的").unwrap();
        let state = runtime.block_on(shared.pay_once("Fake", "9002", async { panic!("不该付款") }));
        assert!(matches!(state, State::Failed(reason) if reason.contains("没有付款")));
    }

    /// 没有网页登录的账号买不了,也不会卡住。
    #[test]
    fn accounts_without_a_login_fail() {
        let store = Store::in_memory().unwrap();
        let account = NewAccount { name: "Fake".into(), password: "x".into(), shared_secret: String::new() };
        store.import_accounts(&[account], "test").unwrap();
        let mut core = Core::new(store);
        core.buy_games(vec![("Fake".into(), Some(1))], vec![10], 1);
        let (started, mut states) = (Instant::now(), Vec::new());
        while states.len() < 2 && started.elapsed() < Duration::from_secs(20) {
            for event in core.drain() {
                if let Event::BuyGame(GameEvent::Progress(key, progress)) = event {
                    assert_eq!(key, "fake");
                    states.push(progress.state);
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(matches!(&states[..], [State::Running, State::Failed(_)]));
    }
}
