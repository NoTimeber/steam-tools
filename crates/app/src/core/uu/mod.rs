//! 悠悠发货:每个 Steam 账号绑一个悠悠 token,按开关定时发货(CS2、TF2)和上架(CS2)。软件开着才跑。

mod delivery;
mod listing;

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ops::AddAssign;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ::uu::login::{Login, Step};
use ::uu::{Client, Detail, Identity, OnSale, Order, Stock, Tally, UuError};
use chrono::{DateTime, Local};
use steam::market::CS2;
use steam::offer::{Accepted, Expected, OfferError, Offers};
use store::{UuBinding, UuToken, account_key};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

use super::{Core, Event, Shared, online, pool};
use crate::log::Level;
use delivery::{Desk, Ledger};
use listing::{Rules, Shop};

const TF2: u32 = 440;
const INTERVAL: Duration = Duration::from_secs(300);
pub const INTERVAL_MIN: Duration = Duration::from_secs(30);
pub const INTERVAL_MAX: Duration = Duration::from_secs(7200);
const LIST_INTERVAL: Duration = Duration::from_secs(1800);
/// 查市场价太快会被限流:每次之前等 4 到 9 秒
const QUOTE_WAIT_MS: (u64, u64) = (4000, 9000);
const LOGS: usize = 12;
const RECORDS: usize = 20;
/// 验证码发出后多久内有效
const LOGIN_KEPT: Duration = Duration::from_secs(600);
/// 刚打开软件时账号还在登录,最多等这么久
const LOGIN_WAIT: Duration = Duration::from_secs(90);
/// 手机确认的类型:交易报价
const KIND_TRADE: i64 = 2;
const CONFIRM_ROUNDS: u32 = 4;
const CONFIRM_GAP: Duration = Duration::from_secs(5);

/// 一个账号的三件自动活。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Job {
    Cs2,
    Tf2,
    List,
}

impl Job {
    pub const ALL: [Self; 3] = [Self::Cs2, Self::Tf2, Self::List];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cs2 => "CS2发货",
            Self::Tf2 => "TF2发货",
            Self::List => "CS2上架",
        }
    }

    fn app(self) -> u32 {
        if self == Self::Tf2 { TF2 } else { CS2 }
    }

    fn is_on(self, binding: &UuBinding) -> bool {
        if self == Self::List { binding.lists() } else { binding.delivers(self.app()) }
    }

    fn set(self, binding: &mut UuBinding, on: bool) {
        if self == Self::List { binding.set_lists(on) } else { binding.set_delivers(self.app(), on) }
    }
}

pub enum UuEvent {
    /// 开关、状态、统计或 token 变了,重新读 [`Core::uu`]
    Changed,
    /// 验证码发出去了,或要自己发短信
    Login(Result<Step, String>),
    /// 拿到、绑好了 token;内容是给用户看的话
    Got(Result<String, String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Failed,
    Skipped,
}

/// 处理过的一笔订单。
#[derive(Debug, Clone)]
pub struct Record {
    pub at: DateTime<Local>,
    pub order: String,
    pub item: String,
    pub outcome: Outcome,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListCounts {
    pub listed: u32,
    pub repriced: u32,
    pub failed: u32,
    pub skipped: u32,
    pub no_wear: u32,
}

impl AddAssign for ListCounts {
    fn add_assign(&mut self, other: Self) {
        self.listed += other.listed;
        self.repriced += other.repriced;
        self.failed += other.failed;
        self.skipped += other.skipped;
        self.no_wear += other.no_wear;
    }
}

/// 一件活现在怎么样。
#[derive(Debug, Clone, Default)]
pub struct JobView {
    pub on: bool,
    pub running: bool,
    pub error: String,
    pub last: Option<DateTime<Local>>,
    pub delivered: u32,
    pub failed: u32,
}

/// 绑了 token 的一个账号,不带 token。
#[derive(Debug, Clone, Default)]
pub struct Account {
    pub key: String,
    pub name: String,
    pub nickname: String,
    pub user_id: String,
    pub expires: Option<DateTime<Local>>,
    /// 顺序同 [`Job::ALL`]
    pub jobs: [JobView; 3],
    pub counts: ListCounts,
    /// 从新到旧
    pub records: VecDeque<Record>,
    /// 从新到旧
    pub logs: VecDeque<(DateTime<Local>, Level, String)>,
}

impl Account {
    pub fn job(&self, job: Job) -> &JobView {
        &self.jobs[job as usize]
    }
}

/// 拿到了、还没绑到账号的 token。
#[derive(Debug, Clone, Default)]
pub struct Loose {
    pub id: String,
    pub user_id: String,
    pub nickname: String,
    pub steam_id: String,
    /// 自动绑定没成的原因
    pub error: String,
}

#[derive(Default)]
pub struct View {
    pub accounts: Vec<Account>,
    pub loose: Vec<Loose>,
    pub interval: Duration,
}

struct Held {
    binding: UuBinding,
    view: Account,
    /// 解绑或换 token 时取消
    stop: CancellationToken,
    polls: [Option<CancellationToken>; 3],
    busy: Arc<[tokio::sync::Mutex<()>; 3]>,
}

impl Held {
    fn new(binding: UuBinding) -> Self {
        let mut held = Self {
            view: Account { key: account_key(&binding.account), ..Account::default() },
            binding,
            stop: CancellationToken::new(),
            polls: Default::default(),
            busy: Arc::default(),
        };
        held.refresh();
        held
    }

    /// 显示的资料跟着绑定走。
    fn refresh(&mut self) {
        let (binding, view) = (&self.binding, &mut self.view);
        view.name.clone_from(&binding.account);
        view.nickname = binding.nickname();
        view.user_id = binding.user_id();
        view.expires =
            binding.expires().and_then(|at| DateTime::from_timestamp(at, 0)).map(|at| at.with_timezone(&Local));
        for job in Job::ALL {
            view.jobs[job as usize].on = job.is_on(binding);
        }
    }

    /// 开始定时做这件活,原来的停掉;开关关着或已经解绑是 `None`。
    fn arm(&mut self, job: Job) -> Option<CancellationToken> {
        let poll = &mut self.polls[job as usize];
        if let Some(old) = poll.take() {
            old.cancel();
        }
        if !job.is_on(&self.binding) {
            return None;
        }
        let stop = self.stop.child_token();
        *poll = Some(stop.clone());
        Some(stop)
    }
}

#[derive(Default)]
struct State {
    held: BTreeMap<String, Held>,
    tokens: Vec<UuToken>,
    /// token 编号 → 自动绑定没成的原因
    errors: HashMap<String, String>,
    interval: Option<Duration>,
    login: Option<(Arc<Login>, Instant)>,
}

/// 所有账号的悠悠发货。
#[derive(Default)]
pub(crate) struct Board {
    state: Mutex<State>,
    ledger: Ledger,
    /// 一次只绑一个,免得同一个 token 绑两遍
    binding: tokio::sync::Mutex<()>,
}

type Answer<T> = Result<T, String>;

impl Board {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn interval(&self) -> Duration {
        self.state().interval.unwrap_or(INTERVAL)
    }
}

impl Core {
    /// 启动时:读绑定和 token,开着的开关接着跑。
    pub fn start_uu(&mut self) {
        let loaded = self.shared.load_uu();
        match loaded {
            Ok(jobs) => self.run_jobs(jobs),
            Err(error) => self.shared.log(Level::Error, format!("悠悠发货的数据没读出来：{error}")),
        }
    }

    fn run_jobs(&mut self, jobs: Vec<(String, Job, CancellationToken)>) {
        for (key, job, stop) in jobs {
            let shared = Arc::clone(&self.shared);
            self.spawn(async move { shared.poll_uu(key, job, stop).await });
        }
    }

    pub fn uu(&self) -> View {
        let state = self.shared.uu.state();
        let accounts: Vec<Account> = state.held.values().map(|held| held.view.clone()).collect();
        let taken = |token: &UuToken| {
            state.held.values().any(|held| {
                held.binding.token == token.token
                    || (!token.user_id.is_empty() && held.binding.user_id() == token.user_id)
            })
        };
        let loose = state.tokens.iter().filter(|token| !taken(token)).map(|token| Loose {
            id: token.id(),
            user_id: token.user_id.clone(),
            nickname: token.nickname.clone(),
            steam_id: token.linked_steam_id.clone(),
            error: state.errors.get(&token.id()).cloned().unwrap_or_default(),
        });
        let loose = loose.collect();
        View { accounts, loose, interval: state.interval.unwrap_or(INTERVAL) }
    }

    /// 这次运行里拿到过网页登录。
    pub fn has_web(&self, key: &str) -> bool {
        self.shared.facts().get(key).is_some_and(|facts| facts.web.is_some())
    }

    pub fn set_uu_job(&mut self, key: &str, job: Job, on: bool) -> Answer<()> {
        let armed = {
            let mut state = self.shared.uu.state();
            let held = state.held.get_mut(key).ok_or("这个账号还没绑定悠悠 Token")?;
            let mut binding = held.binding.clone();
            job.set(&mut binding, on);
            self.shared.store().save_uu_binding(&binding).map_err(|error| error.to_string())?;
            held.binding = binding;
            held.refresh();
            held.view.jobs[job as usize].error.clear();
            held.arm(job).map(|stop| (key.to_owned(), job, stop))
        };
        let verb = if on { "已开启" } else { "已关闭" };
        self.shared.note_uu(key, Level::Info, format!("{verb}自动{}", job.label()));
        self.run_jobs(armed.into_iter().collect());
        Ok(())
    }

    /// 马上上架一轮。
    pub fn list_now(&mut self, key: &str) {
        let Some(stop) = self.shared.uu.state().held.get(key).map(|held| held.stop.child_token()) else { return };
        let (shared, key) = (Arc::clone(&self.shared), key.to_owned());
        self.spawn(async move { shared.run_uu(&key, Job::List, &stop).await });
    }

    /// 改多久看一次订单,正在跑的马上按新的来。返回实际用的。
    pub fn set_uu_interval(&mut self, interval: Duration) -> Answer<Duration> {
        let interval = interval.clamp(INTERVAL_MIN, INTERVAL_MAX);
        self.shared.store().set_uu_interval(interval.as_millis() as u64).map_err(|error| error.to_string())?;
        let mut jobs = Vec::new();
        {
            let mut state = self.shared.uu.state();
            state.interval = Some(interval);
            for (key, held) in &mut state.held {
                for job in [Job::Cs2, Job::Tf2] {
                    jobs.extend(held.arm(job).map(|stop| (key.clone(), job, stop)));
                }
            }
        }
        self.run_jobs(jobs);
        Ok(interval)
    }

    /// 解绑并删掉 token,自动的都停下。
    pub fn remove_uu_account(&self, key: &str) -> Answer<()> {
        let mut state = self.shared.uu.state();
        let Some(held) = state.held.get(key) else { return Ok(()) };
        {
            let store = self.shared.store();
            store.remove_uu_binding(&held.binding).map_err(|error| error.to_string())?;
            state.tokens = store.uu_tokens().map_err(|error| error.to_string())?;
        }
        if let Some(held) = state.held.remove(key) {
            held.stop.cancel();
        }
        Ok(())
    }

    pub fn remove_uu_token(&self, id: &str) -> Answer<()> {
        self.shared.store().remove_uu_token(id).map_err(|error| error.to_string())?;
        let mut state = self.shared.uu.state();
        state.tokens.retain(|token| token.id() != id);
        state.errors.remove(id);
        Ok(())
    }

    /// 把 SteamID 对得上的 token 绑到账号。`again` 时上次没绑成的也再试。
    pub fn match_uu(&mut self, again: bool) {
        if again {
            self.shared.uu.state().errors.clear();
        }
        if self.shared.next_match().is_some() {
            let shared = Arc::clone(&self.shared);
            self.spawn(async move { shared.match_uu().await });
        }
    }

    /// 给手机号发验证码,结果是 [`UuEvent::Login`]。
    pub fn start_uu_login(&mut self, phone: String) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let result = Login::start(&phone).await.map_err(|error| error.to_string()).map(|login| {
                let step = login.step.clone();
                shared.uu.state().login = Some((Arc::new(login), Instant::now()));
                step
            });
            shared.send(Event::Uu(UuEvent::Login(result)));
        });
    }

    /// 登录拿 token,再按 SteamID 绑到账号。结果是 [`UuEvent::Got`]。
    pub fn finish_uu_login(&mut self, code: String) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let work = async {
                let login = {
                    let state = shared.uu.state();
                    let fresh = state.login.as_ref().filter(|(_, at)| at.elapsed() < LOGIN_KEPT);
                    fresh.map(|(login, _)| Arc::clone(login)).ok_or("验证码过期了，重新发一次")?
                };
                let token = login.finish(&code).await.map_err(|error| error.to_string())?;
                shared.uu.state().login = None;
                shared.keep_uu(&token).await
            };
            let result = work.await;
            shared.send(Event::Uu(UuEvent::Got(result)));
        });
    }

    pub fn cancel_uu_login(&self) {
        self.shared.uu.state().login = None;
    }

    /// 存下粘贴的 token,再按 SteamID 绑到账号。结果是 [`UuEvent::Got`]。
    pub fn paste_uu(&mut self, token: String) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let result = shared.keep_uu(&token).await;
            shared.send(Event::Uu(UuEvent::Got(result)));
        });
    }
}

impl Shared {
    fn load_uu(&self) -> store::Result<Vec<(String, Job, CancellationToken)>> {
        let store = self.store();
        let stopped = store.adopt_uu()?;
        let (bindings, tokens, interval) = (store.uu_bindings()?, store.uu_tokens()?, store.uu_interval()?);
        drop(store);
        if stopped > 0 {
            let text = format!("{stopped} 个账号从网页版带来的悠悠自动开关先关掉了，免得两边同时发货，要用再打开");
            self.log(Level::Warn, text);
        }
        let mut state = self.uu.state();
        state.tokens = tokens;
        state.interval = interval.map(|ms| Duration::from_millis(ms).clamp(INTERVAL_MIN, INTERVAL_MAX));
        state.held = bindings.into_iter().map(Held::new).map(|held| (held.view.key.clone(), held)).collect();
        let mut jobs = Vec::new();
        for (key, held) in &mut state.held {
            for job in Job::ALL {
                jobs.extend(held.arm(job).map(|stop| (key.clone(), job, stop)));
            }
        }
        Ok(jobs)
    }

    /// 改这个账号的显示,并让页面更新;已经解绑就不管。
    fn show_uu(&self, key: &str, change: impl FnOnce(&mut Account)) {
        if let Some(held) = self.uu.state().held.get_mut(key) {
            change(&mut held.view);
        }
        self.send(Event::Uu(UuEvent::Changed));
    }

    /// 每个账号自己留最近几条;要紧的也写进运行日志。
    fn note_uu(&self, key: &str, level: Level, text: String) {
        let mut name = String::new();
        self.show_uu(key, |view| {
            name.clone_from(&view.name);
            view.logs.push_front((Local::now(), level, text.clone()));
            view.logs.truncate(LOGS);
        });
        if level != Level::Info && !name.is_empty() {
            self.log(level, format!("{name}：悠悠 {text}"));
        }
    }

    async fn poll_uu(self: Arc<Self>, key: String, job: Job, stop: CancellationToken) {
        if job != Job::List {
            self.wait_login(&key, &stop).await;
        }
        loop {
            self.run_uu(&key, job, &stop).await;
            let gap = if job == Job::List { LIST_INTERVAL } else { self.uu.interval() };
            tokio::select! {
                () = stop.cancelled() => return,
                () = sleep(gap) => {}
            }
        }
    }

    /// 账号正在登录就等它登好。
    async fn wait_login(&self, key: &str, stop: &CancellationToken) {
        let started = Instant::now();
        while started.elapsed() < LOGIN_WAIT && !stop.is_cancelled() {
            // 刚启动时恢复登录的任务可能还没建,先等一下再看
            sleep(Duration::from_secs(2)).await;
            let ready = self.facts().get(key).is_some_and(|facts| facts.web.is_some());
            if ready || !online::is_live(self, key) {
                return;
            }
        }
    }

    /// 做一轮;同一件活正在做时,等它做完再做。
    async fn run_uu(&self, key: &str, job: Job, stop: &CancellationToken) {
        let Some((name, token, rules, busy)) = self.uu.state().held.get(key).map(|held| {
            let binding = &held.binding;
            (binding.account.clone(), binding.token.clone(), Rules::of(binding.list_config()), Arc::clone(&held.busy))
        }) else {
            return;
        };
        let _busy = tokio::select! {
            () = stop.cancelled() => return,
            guard = busy[job as usize].lock() => guard,
        };
        // 两边都好了时上面随便选一边,所以再看一次
        if stop.is_cancelled() {
            return;
        }
        let mut before = String::new();
        self.show_uu(key, |view| {
            before.clone_from(&view.job(job).error);
            let view = &mut view.jobs[job as usize];
            (view.running, view.last) = (true, Some(Local::now()));
        });
        let work = async {
            if job != Job::List {
                self.can_deliver(key, &name)?;
            }
            let client = Client::new(&token, job.app()).map_err(|error| error.to_string())?;
            let desk = Worker { shared: self, key, name: &name, job, client, stop };
            match job {
                Job::List => listing::pass(&desk, &rules).await,
                _ => delivery::pass(&desk, &self.uu.ledger, job.app()).await,
            }
            .map_err(|error| error.to_string())
        };
        let error = work.await.err().unwrap_or_default();
        self.show_uu(key, |view| {
            let view = &mut view.jobs[job as usize];
            (view.running, view.error) = (false, error.clone());
        });
        // 同一个原因只说一次,免得每轮都刷
        if !error.is_empty() && error != before {
            self.note_uu(key, Level::Warn, format!("{}：{error}", job.label()));
        }
    }

    /// 发货要 Steam 在线、有网页登录、能手机确认。
    fn can_deliver(&self, key: &str, name: &str) -> Answer<()> {
        if !online::is_live(self, key) {
            return Err("Steam 账号不在线，先登录这个账号".to_owned());
        }
        if self.facts().get(key).is_none_or(|facts| facts.web.is_none()) {
            return Err("Steam 网页登录还没好，下一轮再试".to_owned());
        }
        let secrets = self.store().mafile_secrets(name).map_err(|error| error.to_string())?.unwrap_or_default();
        if secrets.identity_secret.is_empty() {
            return Err("没有导入 maFile（identity_secret），不能手机确认，发不了货".to_owned());
        }
        Ok(())
    }

    /// 核对并接受报价,再手机确认这一笔。
    async fn accept_offer(&self, name: &str, expected: &Expected) -> Answer<()> {
        let session = self.web_session(name).await?;
        let proxy = self.proxy_for(name)?.map(|(proxy, slot)| pool::endpoint(&proxy, slot.index));
        // 接受之前先确定手机确认用得了
        let mut confirmer = self.confirmer(name)?;
        let explain = |error| match error {
            OfferError::NeedLogin => self.web_expired(name),
            error => error.to_string(),
        };
        let offers = Offers::new(proxy.as_ref(), &session.cookie_header).map_err(explain)?;
        match offers.accept(expected).await.map_err(explain)? {
            Accepted::Done => return Ok(()),
            Accepted::NeedEmail => return Err("已接受，还要在邮箱里确认（Steam 发了邮件）".to_owned()),
            Accepted::NeedMobile => {}
        }
        let by_hand = |reason: String| format!("已接受，但没能手机确认：{reason}（请在 Steam 手机 App 里确认）");
        for round in 0..CONFIRM_ROUNDS {
            if round > 0 {
                sleep(CONFIRM_GAP).await;
            }
            let list = confirmer.list().await.map_err(|error| by_hand(self.explain(name, &error)))?;
            // 只确认编号就是这笔报价的,别的一概不碰
            if let Some(own) = list.iter().find(|item| item.kind == KIND_TRADE && item.creator == expected.id) {
                let result = confirmer.respond(std::slice::from_ref(own), true).await;
                return result.map_err(|error| by_hand(self.explain(name, &error)));
            }
        }
        Err(by_hand("没找到这笔报价的确认项".to_owned()))
    }

    /// 存下 token,再绑定。返回给用户看的话。
    async fn keep_uu(self: &Arc<Self>, token: &str) -> Answer<String> {
        let identity = Identity::of(token).ok_or("Token 不对，读不出里面的悠悠账号")?;
        let client = Client::new(token, CS2).map_err(|error| error.to_string())?;
        // 没绑 Steam 时查不到,不算错;token 失效就不存了
        let steam_id = match client.linked_steam_id().await {
            Err(UuError::LoginExpired) => return Err(UuError::LoginExpired.to_string()),
            result => result.unwrap_or_default(),
        };
        let token = UuToken::new(token.trim(), &identity.user_id, &identity.nickname, &steam_id, identity.expires);
        {
            // 两把锁都要时先拿 state,各处顺序一样才不会互相等
            let mut state = self.uu.state();
            let store = self.store();
            store.save_uu_token(&token).map_err(|error| error.to_string())?;
            state.tokens = store.uu_tokens().map_err(|error| error.to_string())?;
            state.errors.remove(&token.id());
        }
        self.send(Event::Uu(UuEvent::Changed));
        let who = if token.nickname.is_empty() { &token.user_id } else { &token.nickname };
        self.match_uu().await;
        let state = self.uu.state();
        let bound = state.held.values().find(|held| held.binding.token == token.token);
        Ok(match bound {
            Some(held) => format!("悠悠 Token（{who}）已绑定到 {}", held.binding.account),
            None if steam_id.is_empty() => format!("悠悠 Token（{who}）已保存，但它没绑定 Steam 账号，不能发货"),
            None => format!("悠悠 Token（{who}）已保存，还没绑到账号"),
        })
    }

    /// 下一个能自动绑的:(账号名, token)。
    fn next_match(&self) -> Option<(String, UuToken)> {
        let accounts = {
            let store = self.store();
            let accounts = store.accounts().unwrap_or_default();
            let with_id = accounts.into_iter().map(|account| {
                let id = if account.steam_id.is_empty() {
                    store.mafile_secrets(&account.name).ok().flatten().unwrap_or_default().steam_id
                } else {
                    account.steam_id
                };
                (account.name, id)
            });
            with_id.collect::<Vec<_>>()
        };
        let state = self.uu.state();
        state.tokens.iter().find_map(|token| {
            let id = &token.linked_steam_id;
            if id.is_empty() || state.errors.contains_key(&token.id()) {
                return None;
            }
            let (name, _) = accounts.iter().find(|(_, steam_id)| steam_id == id)?;
            (!state.held.contains_key(&account_key(name))).then(|| (name.clone(), token.clone()))
        })
    }

    async fn match_uu(self: &Arc<Self>) {
        let _one = self.uu.binding.lock().await;
        // 每次要么绑上,要么记下原因,所以会停
        while let Some((name, token)) = self.next_match() {
            match self.bind_uu(&name, &token).await {
                Ok(()) => self.log(Level::Success, format!("{name}：悠悠 Token 已自动绑定")),
                Err(error) => {
                    self.log(Level::Error, format!("{name}：悠悠 Token 没绑上：{error}"));
                    self.uu.state().errors.insert(token.id(), error);
                    self.send(Event::Uu(UuEvent::Changed));
                }
            }
        }
    }

    /// 先看 token 能不能用再绑;换 token 时开关照旧。
    async fn bind_uu(self: &Arc<Self>, name: &str, token: &UuToken) -> Answer<()> {
        let client = Client::new(&token.token, CS2).map_err(|error| error.to_string())?;
        client.orders().await.map_err(|error| error.to_string())?;
        let key = account_key(name);
        let mut binding = UuBinding::new(name, token);
        let mut jobs = Vec::new();
        {
            let mut state = self.uu.state();
            if let Some(old) = state.held.get(&key) {
                for job in Job::ALL {
                    job.set(&mut binding, job.is_on(&old.binding));
                }
                binding.config.insert("listConfig".into(), old.binding.list_config().clone());
                binding.account.clone_from(&old.binding.account);
            }
            self.store().save_uu_binding(&binding).map_err(|error| error.to_string())?;
            let mut held = Held::new(binding);
            if let Some(old) = state.held.remove(&key) {
                old.stop.cancel();
                held.view = old.view;
                held.view.jobs.iter_mut().for_each(|job| (job.running, job.error) = (false, String::new()));
                held.refresh();
            }
            for job in Job::ALL {
                jobs.extend(held.arm(job).map(|stop| (key.clone(), job, stop)));
            }
            state.held.insert(key.clone(), held);
        }
        for (key, job, stop) in jobs {
            tokio::spawn(Arc::clone(self).poll_uu(key, job, stop));
        }
        self.note_uu(&key, Level::Info, "已绑定 Token，要自动发货请打开开关".to_owned());
        Ok(())
    }
}

/// 真的去做:悠悠接口加 Steam。
struct Worker<'s> {
    shared: &'s Shared,
    key: &'s str,
    name: &'s str,
    job: Job,
    client: Client,
    stop: &'s CancellationToken,
}

impl Worker<'_> {
    fn say(&self, level: Level, text: &str) {
        self.shared.note_uu(self.key, level, format!("{}：{text}", self.job.label()));
    }
}

impl Desk for Worker<'_> {
    async fn orders(&self) -> Result<Vec<Order>, UuError> {
        self.client.orders().await
    }

    async fn detail(&self, order: &str) -> Result<Detail, UuError> {
        self.client.detail(order).await
    }

    async fn send_offer(&self, order: &str) -> Result<(), UuError> {
        self.client.send_offer(order).await
    }

    async fn offer_sent(&self, order: &str) -> Result<bool, UuError> {
        self.client.offer_sent(order).await
    }

    async fn confirm_offer(&self, order: &str, offer: &str) -> Result<(), UuError> {
        self.client.confirm_offer(order, offer).await
    }

    async fn accept(&self, expected: &Expected) -> Result<(), String> {
        self.shared.accept_offer(self.name, expected).await
    }

    async fn wait(&self, time: Duration) {
        sleep(time).await;
    }

    fn stopped(&self) -> bool {
        self.stop.is_cancelled()
    }

    fn note(&self, level: Level, text: String) {
        self.say(level, &text);
    }

    fn record(&self, record: Record) {
        self.shared.show_uu(self.key, |view| {
            let job = &mut view.jobs[self.job as usize];
            match record.outcome {
                Outcome::Done => job.delivered += 1,
                Outcome::Failed => job.failed += 1,
                Outcome::Skipped => {}
            }
            view.records.push_front(record);
            view.records.truncate(RECORDS);
        });
    }
}

impl Shop for Worker<'_> {
    async fn stock(&self) -> Result<Vec<Stock>, UuError> {
        self.client.stock().await
    }

    async fn market_prices(&self, template: &str, range: (f64, f64)) -> Result<Vec<i64>, UuError> {
        let mut random = [0; 2];
        let _ = getrandom::fill(&mut random);
        let (least, most) = QUOTE_WAIT_MS;
        let time = least + (most - least) * u64::from(u16::from_le_bytes(random)) / u64::from(u16::MAX);
        tokio::select! {
            () = self.stop.cancelled() => return Err(UuError::Failed("已停止".to_owned())),
            () = sleep(Duration::from_millis(time)) => {}
        }
        self.client.market_prices(template, range).await
    }

    async fn sell(&self, items: &[(String, i64)]) -> Result<Tally, UuError> {
        self.client.sell(items).await
    }

    async fn on_sale(&self) -> Result<Vec<OnSale>, UuError> {
        self.client.on_sale().await
    }

    async fn reprice(&self, items: &[(String, i64)]) -> Result<Tally, UuError> {
        self.client.reprice(items).await
    }

    fn stopped(&self) -> bool {
        self.stop.is_cancelled()
    }

    fn note(&self, level: Level, text: String) {
        self.say(level, &text);
    }

    fn count(&self, counts: ListCounts) {
        self.shared.show_uu(self.key, |view| view.counts += counts);
    }
}

#[cfg(test)]
mod tests {
    use store::{NewAccount, Store};

    use super::*;

    /// 一个账号,网页版里开着 CS2 发货;还有一个没绑的 token。都不会连到外网。
    fn core() -> Core {
        let store = Store::in_memory().unwrap();
        let account = NewAccount { name: "Fake".into(), password: "x".into(), shared_secret: String::new() };
        store.import_accounts(&[account], "test").unwrap();
        let token = UuToken::new("t", "7", "卖家", "", None);
        let mut binding = UuBinding::new("Fake", &token);
        binding.set_delivers(CS2, true);
        store.save_uu_binding(&binding).unwrap();
        store.save_uu_token(&token).unwrap();
        store.save_uu_token(&UuToken::new("u", "8", "", "765", None)).unwrap();
        let mut core = Core::new(store);
        core.start_uu();
        core
    }

    #[test]
    fn starts_with_the_switches_off() {
        let core = core();
        let view = core.uu();
        assert_eq!((view.accounts[0].name.as_str(), view.accounts[0].nickname.as_str()), ("Fake", "卖家"));
        assert!(view.accounts[0].jobs.iter().all(|job| !job.on) && core.runtime.is_none());
        assert_eq!(view.loose.iter().map(|token| token.id.as_str()).collect::<Vec<_>>(), ["8"]);
        assert_eq!(view.interval, INTERVAL);
        assert!(
            core.drain()
                .iter()
                .any(|event| matches!(event, Event::Log(Level::Warn, text) if text.contains("先关掉了")))
        );
    }

    #[test]
    fn an_offline_account_only_says_so() {
        let mut core = core();
        assert!(core.set_uu_job("nobody", Job::Cs2, true).is_err());
        core.set_uu_job("fake", Job::Tf2, true).unwrap();
        assert!(core.store().uu_bindings().unwrap()[0].delivers(TF2));
        let started = Instant::now();
        while core.uu().accounts[0].job(Job::Tf2).error.is_empty() {
            assert!(started.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(20));
        }
        let job = core.uu().accounts[0].job(Job::Tf2).clone();
        assert!(job.on && job.error.contains("不在线") && job.last.is_some());
        // 刚开就关:还没轮到的那一轮不能再跑
        core.set_uu_job("fake", Job::Cs2, true).unwrap();
        core.set_uu_job("fake", Job::Cs2, false).unwrap();
        std::thread::sleep(Duration::from_secs(3));
        assert!(core.uu().accounts[0].job(Job::Cs2).last.is_none());
        core.set_uu_job("fake", Job::Tf2, false).unwrap();
        assert!(core.uu().accounts[0].job(Job::Tf2).error.is_empty());
        assert!(core.shared.uu.state().held["fake"].polls[Job::Tf2 as usize].is_none());
    }

    #[test]
    fn interval_and_removal_are_saved() {
        let mut core = core();
        assert_eq!(core.set_uu_interval(Duration::from_secs(1)), Ok(INTERVAL_MIN));
        assert_eq!(core.store().uu_interval().unwrap(), Some(30_000));
        core.set_uu_job("fake", Job::Cs2, true).unwrap();
        let stop = core.shared.uu.state().held["fake"].stop.clone();
        core.remove_uu_account("fake").unwrap();
        assert!(stop.is_cancelled() && core.uu().accounts.is_empty());
        core.remove_uu_token("8").unwrap();
        assert!(core.uu().loose.is_empty() && core.store().uu_tokens().unwrap().is_empty());
    }

    #[test]
    fn tokens_find_their_account_by_steam_id() {
        let core = core();
        assert!(core.shared.next_match().is_none());
        let account = NewAccount { name: "Two".into(), password: "x".into(), shared_secret: String::new() };
        core.store().import_accounts(&[account], "test").unwrap();
        core.store()
            .import_mafile("Two", &serde_json::json!({"account_name": "Two", "Session": {"SteamID": "765"}}))
            .unwrap();
        assert_eq!(core.shared.next_match().map(|(name, _)| name).as_deref(), Some("Two"));
        core.shared.uu.state().errors.insert("8".into(), "登录过期".into());
        assert!(core.shared.next_match().is_none(), "没绑成的不反复试");
    }
}
