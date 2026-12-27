//! 界面背后的部分:数据、账号的登录任务、代理、手机确认。网络操作在 tokio 里跑,结果经通道送回界面。

pub mod art;
pub mod buygame;
mod chibi;
mod history;
pub mod inventory;
pub mod market;
pub mod names;
mod names_zh;
mod online;
pub mod pool;
pub mod profile;
pub mod purchase;
pub mod uu;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Local};
use cpui::{Bitmap, Waker};
use steam::confirm::{Confirmation, Confirmer};
use steam::gc::Game;
use steam::history::Entry;
use steam::inventory::Item;
use steam::{cm, totp, web};
use store::proxies::{Check, CheckStatus, Config, Kind, Proxy};
use store::{Group, Store, account_key};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::Semaphore;

use crate::log::Level;
use buygame::GameEvent;
use market::MarketEvent;
use online::Live;
use pool::Pool;
use profile::ProfileEvent;
use purchase::PurchaseEvent;
use uu::UuEvent;

/// 批量登录时账号之间隔多久
const LOGIN_GAP: Duration = Duration::from_millis(500);
const RESTORE_GAP: Duration = Duration::from_secs(3);
/// 轮换代理检测时采样几次
const ROTATING_SAMPLES: u32 = 3;
const CHECKS_AT_ONCE: usize = 4;
/// 同时查几件的行情,多了会被限流
const QUOTES_AT_ONCE: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    Offline,
    /// 代理限制了登录速度,在排队
    Queued,
    Connecting,
    Online,
    Reconnecting,
    NeedCode,
    Failed(String),
}

impl Status {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Offline => "离线",
            Self::Queued => "排队中",
            Self::Connecting => "登录中",
            Self::Online => "在线",
            Self::Reconnecting => "重连中",
            Self::NeedCode => "等验证码",
            Self::Failed(_) => "登录失败",
        }
    }

    /// 登录任务还在跑
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Queued | Self::Connecting | Self::Online | Self::Reconnecting)
    }
}

/// 在线账号的 GC 连接。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Gc {
    #[default]
    Off,
    Connecting(Game),
    On(Game),
}

pub enum Event {
    ProbeFinished(Result<cm::Probe, String>),
    Log(Level, String),
    /// 账号键、新状态
    Status(String, Status),
    /// 账号键、它的 GC 连接
    Gc(String, Gc),
    /// 名单、分组、钱包或代理有变,重新读
    Changed,
    Confirmations(String, Result<Vec<Confirmation>, String>),
    /// 确认或拒绝完了
    Responded(String, Result<String, String>),
    /// 一个代理检测完了
    Checked(String),
    /// 账号键、它的库存
    Inventory(String, Result<Vec<Item>, String>),
    /// 账号键、又读到的一页消费记录
    HistoryPage(String, Vec<Entry>),
    /// 账号键、消费记录读完了;true 是太多了没读全
    HistoryDone(String, Result<bool, String>),
    /// 有账号的登录令牌、网页登录或昵称变了
    Session,
    /// 小图地址、图;下载失败是 None
    Icon(String, Option<Bitmap>),
    Market(MarketEvent),
    Purchase(PurchaseEvent),
    Uu(UuEvent),
    BuyGame(GameEvent),
    Profile(ProfileEvent),
}

/// 名单里的一行,不带密码。
#[derive(Clone, Default)]
pub struct Row {
    pub key: String,
    pub name: String,
    pub group_id: String,
    pub steam_id: String,
    pub country: String,
    pub balance: Option<f64>,
    pub currency: Option<i64>,
    /// 导入过 maFile
    pub has_mafile: bool,
    /// 能手机确认
    pub can_confirm: bool,
    pub shared_secret: String,
}

/// 账号这次运行里从 Steam 知道的事,不存盘。
#[derive(Clone, Default)]
struct Facts {
    login_country: String,
    public_ip: String,
    /// 上次换网页 cookie、下次换的时间
    web: Option<(DateTime<Local>, DateTime<Local>)>,
}

/// 详情页要的、名单里没有的资料。不带密码、令牌和 cookie 本身。
#[derive(Clone, Default, PartialEq)]
pub struct Detail {
    pub persona: String,
    pub login_country: String,
    pub remember: bool,
    pub has_password: bool,
    pub has_refresh_token: bool,
    pub token_expires: Option<DateTime<Local>>,
    pub saved_at: Option<DateTime<Local>>,
    pub cookies: usize,
    pub web: Option<(DateTime<Local>, DateTime<Local>)>,
    pub public_ip: String,
}

#[derive(Default, Clone)]
pub struct Snapshot {
    pub rows: Vec<Row>,
    pub groups: Vec<Group>,
    pub proxies: Config,
}

/// 后台任务共用的部分。
pub(crate) struct Shared {
    store: Mutex<Store>,
    pool: Pool,
    live: Mutex<HashMap<String, Live>>,
    facts: Mutex<HashMap<String, Facts>>,
    purchase: Arc<purchase::State>,
    uu: uu::Board,
    sender: Sender<Event>,
    waker: OnceLock<Waker>,
}

impl Shared {
    pub(crate) fn store(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn facts(&self) -> MutexGuard<'_, HashMap<String, Facts>> {
        self.facts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, event: Event) {
        // 窗口已关时没人收,忽略
        let _ = self.sender.send(event);
        if let Some(waker) = self.waker.get() {
            waker.wake();
        }
    }

    fn log(&self, level: Level, text: impl Into<String>) {
        self.send(Event::Log(level, text.into()));
    }

    /// 这个账号现在该用的代理。
    fn proxy_for(&self, name: &str) -> Result<Option<(Proxy, pool::Slot)>, String> {
        let (config, group) = {
            let store = self.store();
            let config = store.proxies().map_err(|error| error.to_string())?;
            let mut members = store.group_members().map_err(|error| error.to_string())?;
            (config, members.remove(&account_key(name)).unwrap_or_default())
        };
        self.pool.resolve(&config, name, &group)
    }

    fn confirmer(&self, name: &str) -> Result<Confirmer, String> {
        let (secrets, session) = {
            let store = self.store();
            let secrets = store.mafile_secrets(name).map_err(|error| error.to_string())?.unwrap_or_default();
            (secrets, store.session(name).map_err(|error| error.to_string())?.unwrap_or_default())
        };
        let steam_id = if session.steam_id.is_empty() { &secrets.steam_id } else { &session.steam_id };
        let proxy = self.proxy_for(name)?.map(|(proxy, slot)| pool::endpoint(&proxy, slot.index));
        Confirmer::new(proxy.as_ref(), steam_id, &secrets.identity_secret, &secrets.device_id, &session.cookie_header)
            .map_err(|error| error.to_string())
    }
}

pub struct Core {
    shared: Arc<Shared>,
    receiver: Receiver<Event>,
    /// 用到网络时才创建
    runtime: Option<Runtime>,
    checks: Arc<Semaphore>,
    quotes: Arc<Semaphore>,
}

/// 数据放在哪:exe 旁边;开发和测试时可以用环境变量改。
pub fn home() -> PathBuf {
    if let Some(home) = std::env::var_os("STEAM_TOOLS_HOME") {
        return PathBuf::from(home);
    }
    let exe = std::env::current_exe().unwrap_or_default();
    exe.parent().map(Path::to_path_buf).unwrap_or_default()
}

impl Core {
    pub fn new(store: Store) -> Self {
        let (sender, receiver) = channel();
        let shared = Shared {
            store: Mutex::new(store),
            pool: Pool::default(),
            live: Mutex::default(),
            facts: Mutex::default(),
            purchase: Arc::default(),
            uu: uu::Board::default(),
            sender,
            waker: OnceLock::new(),
        };
        Self {
            shared: Arc::new(shared),
            receiver,
            runtime: None,
            checks: Arc::new(Semaphore::new(CHECKS_AT_ONCE)),
            quotes: Arc::new(Semaphore::new(QUOTES_AT_ONCE)),
        }
    }

    pub fn store(&self) -> MutexGuard<'_, Store> {
        self.shared.store()
    }

    pub fn set_waker(&self, waker: impl FnOnce() -> Waker) {
        self.shared.waker.get_or_init(waker);
    }

    pub fn drain(&self) -> Vec<Event> {
        self.receiver.try_iter().collect()
    }

    /// 界面用的整份数据。maFile 坏了的账号照样列出来。
    pub fn snapshot(&self) -> store::Result<Snapshot> {
        let store = self.store();
        let mut members = store.group_members()?;
        let rows = store
            .accounts()?
            .into_iter()
            .map(|account| {
                let secrets = store.mafile_secrets(&account.name).ok().flatten().unwrap_or_default();
                let key = account.key();
                Row {
                    group_id: members.remove(&key).unwrap_or_default(),
                    key,
                    has_mafile: account.has_mafile,
                    can_confirm: !secrets.identity_secret.is_empty(),
                    shared_secret: if secrets.shared_secret.is_empty() {
                        account.shared_secret
                    } else {
                        secrets.shared_secret
                    },
                    steam_id: if account.steam_id.is_empty() { secrets.steam_id } else { account.steam_id },
                    name: account.name,
                    country: account.country,
                    balance: account.balance.filter(|_| account.has_wallet),
                    currency: account.currency,
                }
            })
            .collect();
        Ok(Snapshot { rows, groups: store.groups()?, proxies: store.proxies()? })
    }

    /// 名单里没有这个账号时是 `None`。
    pub fn detail(&self, key: &str) -> store::Result<Option<Detail>> {
        let store = self.store();
        let Some(account) = store.accounts()?.into_iter().find(|account| account.key() == key) else {
            return Ok(None);
        };
        let session = store.session(&account.name)?.unwrap_or_default();
        let token = if session.refresh_token.is_empty() {
            store.mafile_secrets(&account.name).ok().flatten().unwrap_or_default().refresh_token
        } else {
            session.refresh_token
        };
        let saved_at = store.session_saved_at(&account.name)?;
        let facts = self.shared.facts().get(key).cloned().unwrap_or_default();
        Ok(Some(Detail {
            persona: session.persona_name,
            login_country: facts.login_country,
            remember: account.remember,
            has_password: !account.password.is_empty(),
            has_refresh_token: !token.is_empty(),
            token_expires: online::expiry(&token),
            saved_at: saved_at.and_then(|text| Some(DateTime::parse_from_rfc3339(&text).ok()?.with_timezone(&Local))),
            cookies: session.cookie_header.split(';').filter(|pair| pair.contains('=')).count(),
            web: facts.web,
            public_ip: facts.public_ip,
        }))
    }

    pub fn slot(&self, key: &str) -> Option<pool::Slot> {
        self.shared.pool.slot(key)
    }

    pub fn slots(&self) -> HashMap<String, pool::Slot> {
        self.shared.pool.slots()
    }

    fn spawn(&mut self, work: impl Future<Output = ()> + Send + 'static) {
        if self.runtime.is_none() {
            match Builder::new_multi_thread().worker_threads(2).thread_name("net").enable_all().build() {
                Ok(runtime) => self.runtime = Some(runtime),
                Err(error) => return self.shared.log(Level::Error, format!("后台任务启动失败：{error}")),
            }
        }
        if let Some(runtime) = &self.runtime {
            runtime.spawn(work);
        }
    }

    pub fn probe(&mut self) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let result = cm::probe_anonymous().await.map_err(|error| error.to_string());
            shared.send(Event::ProbeFinished(result));
        });
    }

    /// 启动时:对一下 Steam 时间,把上次在线的账号一个个登回来。
    pub fn restore(&mut self) {
        let names = self.store().want_online().unwrap_or_default();
        let known = self.store().accounts().unwrap_or_default();
        if known.is_empty() {
            return;
        }
        let keys: Vec<String> = known.iter().map(store::Account::key).collect();
        let names: Vec<String> = names.into_iter().filter(|name| keys.contains(&account_key(name))).collect();
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            match web::sync_time().await {
                Some(offset) if offset.abs() >= 10 => {
                    shared.log(Level::Warn, format!("本机时间和 Steam 差了 {offset} 秒，验证码已按 Steam 时间算"));
                }
                Some(_) => {}
                None => shared.log(Level::Warn, "查不到 Steam 时间，验证码先按本机时间算"),
            }
            if !names.is_empty() {
                shared.log(Level::Info, format!("恢复上次在线的 {} 个账号", names.len()));
            }
            for (delay, name) in (0..).map(|index| RESTORE_GAP * index).zip(&names) {
                online::start(&shared, name, String::new(), delay);
            }
        });
    }

    pub fn log_in(&mut self, names: Vec<String>) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            for (delay, name) in (0..).map(|index| LOGIN_GAP * index).zip(&names) {
                online::start(&shared, name, String::new(), delay);
            }
        });
    }

    pub fn log_in_with_code(&mut self, name: String, code: String) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move { online::start(&shared, &name, code, Duration::ZERO) });
    }

    pub fn log_out(&self, name: &str) {
        online::stop(&self.shared, name);
    }

    /// 连这个游戏的 GC(原来连着别的就换过去);`None` 是断开。
    pub fn connect_gc(&self, name: &str, game: Option<Game>) {
        if !online::connect_gc(&self.shared, name, game) {
            self.shared.log(Level::Warn, format!("{name}：账号不在线，登录后才能连 GC"));
        }
    }

    pub fn load_confirmations(&mut self, name: String) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let result = match shared.confirmer(&name) {
                Ok(mut confirmer) => confirmer.list().await.map_err(|error| shared.explain(&name, &error)),
                Err(error) => Err(error),
            };
            shared.send(Event::Confirmations(account_key(&name), result));
        });
    }

    /// 只处理 `ids` 里、并且现在还在列表里的那些。
    pub fn respond(&mut self, name: String, ids: Vec<String>, accept: bool) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let key = account_key(&name);
            let verb = if accept { "确认" } else { "拒绝" };
            let work = async {
                let mut confirmer = shared.confirmer(&name)?;
                let list = confirmer.list().await.map_err(|error| shared.explain(&name, &error))?;
                let (wanted, rest): (Vec<_>, Vec<_>) = list.into_iter().partition(|item| ids.contains(&item.id));
                if wanted.is_empty() {
                    shared.send(Event::Confirmations(key.clone(), Ok(rest)));
                    return Err("选的确认项已经不在了".to_owned());
                }
                confirmer.respond(&wanted, accept).await.map_err(|error| shared.explain(&name, &error))?;
                shared.send(Event::Confirmations(key.clone(), Ok(rest)));
                Ok(format!("{name}：已{verb} {} 项", wanted.len()))
            };
            let result = work.await;
            shared.send(Event::Responded(key, result));
        });
    }

    /// 检测这些代理,结果存盘;每测完一个发一次 [`Event::Checked`]。
    pub fn check_proxies(&mut self, proxies: Vec<Proxy>) {
        for proxy in proxies {
            let (shared, checks) = (Arc::clone(&self.shared), Arc::clone(&self.checks));
            self.spawn(async move {
                let _permit = checks.acquire_owned().await;
                let samples = if proxy.kind == Kind::Rotating { ROTATING_SAMPLES } else { 1 };
                let targets: Vec<_> =
                    (0..samples).map(|sample| pool::endpoint(&proxy, 1 + sample % proxy.pool_size.max(1))).collect();
                let check = check_of(web::check_proxy(&targets).await);
                let saved = shared.save_check(&proxy, check);
                if let Err(error) = saved {
                    shared.log(Level::Error, format!("代理检测结果没存上：{error}"));
                }
                shared.send(Event::Checked(proxy.id));
            });
        }
    }
}

fn check_of(result: Result<web::ExitCheck, String>) -> Check {
    let checked_at = chrono::Utc::now().timestamp_millis();
    let (status, found, error) = match result {
        Ok(found) => (CheckStatus::Healthy, found, String::new()),
        Err(error) => (CheckStatus::Unreachable, web::ExitCheck::default(), error),
    };
    Check {
        status,
        latency_ms: found.latency.as_millis() as u64,
        ip: found.ip,
        country: found.country,
        ips: found.ips,
        samples: found.samples,
        error,
        checked_at,
    }
}

impl Shared {
    /// 检测期间代理可能被改过或删了:连接方式没变才存。
    fn save_check(&self, tested: &Proxy, check: Check) -> store::Result<()> {
        let store = self.store();
        let mut config = store.proxies()?;
        let current = config.proxies.iter_mut().find(|proxy| proxy.id == tested.id);
        match current {
            Some(proxy) if proxy.endpoint(1) == tested.endpoint(1) => proxy.check = Some(check),
            _ => return Ok(()),
        }
        store.set_proxies(&config)
    }

    fn explain(&self, name: &str, error: &steam::confirm::ConfirmError) -> String {
        let expired = matches!(error, steam::confirm::ConfirmError::NeedLogin);
        if expired { self.web_expired(name) } else { error.to_string() }
    }

    /// 网页登录失效了:在线的账号顺便换一次。返回给用户看的说明。
    fn web_expired(&self, name: &str) -> String {
        let text = if online::refresh_web(self, name) {
            "网页登录过期了，正在自动刷新，过几秒再试"
        } else {
            "网页登录已失效，请重新登录这个账号"
        };
        text.to_owned()
    }
}

/// 现在的验证码和它还能用几秒。
pub fn guard_code(shared_secret: &str) -> Option<(String, i64)> {
    let now = totp::now();
    Some((totp::auth_code(shared_secret, now)?, totp::PERIOD - now % totp::PERIOD))
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use store::NewAccount;
    use store::proxies::Binding;

    use super::*;

    /// 等到有一个事件符合;前面的丢掉。
    fn wait(core: &Core, mut found: impl FnMut(&Event) -> bool) -> Event {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(20) {
            if let Some(event) = core.drain().into_iter().find(&mut found) {
                return event;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("没等到事件");
    }

    /// 一个账号绑定一个停用的代理,代理地址没人监听。都不会连到外网。
    fn core() -> Core {
        let store = Store::in_memory().unwrap();
        let account = NewAccount { name: "Fake".into(), password: "x".into(), shared_secret: String::new() };
        store.import_accounts(&[account], "test").unwrap();
        let mut config = Config::default();
        let proxy = Proxy { host: "127.0.0.1".into(), port: 1, enabled: false, ..Proxy::default() };
        config.save_proxy(proxy).unwrap();
        let id = config.proxies[0].id.clone();
        config.bind(&["Fake".into()], Some(&Binding::Bind { proxy_ids: vec![id], group_ids: vec![] }));
        store.set_proxies(&config).unwrap();
        Core::new(store)
    }

    #[test]
    fn disabled_proxy_refuses_login_and_allows_a_new_try() {
        let mut core = core();
        for _ in 0..2 {
            core.log_in(vec!["fake".into()]);
            let event = wait(&core, |event| matches!(event, Event::Status(_, Status::Failed(_))));
            let Event::Status(key, Status::Failed(reason)) = event else { unreachable!() };
            assert_eq!(key, "fake");
            assert!(reason.contains("停用"));
        }
    }

    #[test]
    fn unreachable_proxy_is_saved_as_such() {
        let mut core = core();
        let proxies = core.snapshot().unwrap().proxies.proxies;
        core.check_proxies(proxies);
        wait(&core, |event| matches!(event, Event::Checked(_)));
        let check = core.snapshot().unwrap().proxies.proxies[0].check.clone().unwrap();
        assert_eq!(check.status, CheckStatus::Unreachable);
        assert!(!check.error.is_empty());
    }

    #[test]
    fn logging_out_cancels_a_waiting_login() {
        let mut core = core();
        core.log_in(vec!["other".into(), "Fake".into()]);
        wait(&core, |event| matches!(event, Event::Status(key, Status::Queued) if key == "fake"));
        core.log_out("Fake");
        std::thread::sleep(LOGIN_GAP * 2);
        let last = core.drain().into_iter().rfind(|event| matches!(event, Event::Status(key, _) if key == "fake"));
        assert!(matches!(last, Some(Event::Status(_, Status::Offline))));
    }
}
