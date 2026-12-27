//! 每个登录中的账号一个任务:登录、守着连接、掉线重连、定时换网页 cookie。

use std::sync::{Arc, PoisonError};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Local, TimeZone};
use serde::Deserialize;
use steam::cs2::{Change, Extras};
use steam::gc::Game;
use steam::session::{Credentials, Event as Remote, FailKind, Failure, Online, log_in};
use steam::totp;
use store::{Session, account_key};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Mutex, Notify};
use tokio::time::{Instant, sleep, sleep_until};
use tokio_util::sync::CancellationToken;

use super::inventory::Ask;
use super::{Event, Facts, Gc, Shared, Status, pool};
use crate::log::Level;
use crate::money;

/// 第一次登录碰到网络问题时再试几次
const FIRST_RETRIES: u32 = 2;
const FIRST_DELAY: Duration = Duration::from_millis(1500);
/// 掉线后马上重连一次,再失败就越等越久
const RECONNECT_FIRST: Duration = Duration::from_secs(5);
const RECONNECT_BASE: Duration = Duration::from_secs(60);
const RECONNECT_MAX: Duration = Duration::from_secs(600);
const RECONNECT_TRIES: u32 = 6;
const WEB_REFRESH: Duration = Duration::from_secs(12 * 3600);
const WEB_RETRY: Duration = Duration::from_secs(60);

/// 一个账号的登录任务。
pub struct Live {
    cancel: CancellationToken,
    refresh: Arc<Notify>,
    orders: UnboundedSender<Order>,
}

impl Live {
    pub fn orders(&self) -> UnboundedSender<Order> {
        self.orders.clone()
    }
}

/// `delay` 之后开始登录;已经在登录或在线就什么都不做。
pub fn start(shared: &Arc<Shared>, name: &str, code: String, delay: Duration) {
    let key = account_key(name);
    let (orders, ordered) = unbounded_channel();
    let live = Live { cancel: CancellationToken::new(), refresh: Arc::default(), orders };
    let task = Task {
        shared: Arc::clone(shared),
        name: name.to_owned(),
        key: key.clone(),
        cancel: live.cancel.clone(),
        refresh: Arc::clone(&live.refresh),
        orders: Mutex::new(ordered),
    };
    {
        let mut all = shared.live.lock().unwrap_or_else(PoisonError::into_inner);
        if all.contains_key(&key) {
            return;
        }
        all.insert(key, live);
    }
    tokio::spawn(task.run(code, delay));
}

/// 手动登出:不再自动重连,下次启动也不恢复。
pub fn stop(shared: &Shared, name: &str) {
    let key = account_key(name);
    let live = shared.live.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
    if let Some(live) = live {
        live.cancel.cancel();
    }
    if let Err(error) = shared.store().set_want_online(name, false) {
        shared.log(Level::Error, format!("{name}：{error}"));
    }
    shared.send(Event::Status(key, Status::Offline));
}

/// 让在线的账号马上换一次网页 cookie;不在线返回 false。
pub fn refresh_web(shared: &Shared, name: &str) -> bool {
    let all = shared.live.lock().unwrap_or_else(PoisonError::into_inner);
    all.get(&account_key(name)).is_some_and(|live| {
        live.refresh.notify_one();
        true
    })
}

/// 登录任务还在不在。
pub fn is_live(shared: &Shared, name: &str) -> bool {
    shared.live.lock().unwrap_or_else(PoisonError::into_inner).contains_key(&account_key(name))
}

/// 不在线返回 false。
pub fn connect_gc(shared: &Shared, name: &str, game: Option<Game>) -> bool {
    let all = shared.live.lock().unwrap_or_else(PoisonError::into_inner);
    all.get(&account_key(name)).is_some_and(|live| live.orders.send(Order::Connect(game)).is_ok())
}

fn reconnect_delay(failures: u32) -> Duration {
    match failures {
        0 => RECONNECT_FIRST,
        _ => (RECONNECT_BASE * 2_u32.saturating_pow(failures - 1).min(64)).min(RECONNECT_MAX),
    }
}

/// 登录令牌里写的内容。
#[derive(Default, Deserialize)]
#[serde(default)]
struct Claims {
    iss: String,
    aud: Vec<String>,
    exp: i64,
}

impl Claims {
    fn of(token: &str) -> Option<Self> {
        let json = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
        serde_json::from_slice(&json).ok()
    }
}

/// 令牌什么时候过期。
pub fn expiry(token: &str) -> Option<DateTime<Local>> {
    let claims = Claims::of(token).filter(|claims| claims.exp > 0)?;
    Local.timestamp_opt(claims.exp, 0).single()
}

/// 令牌能不能拿来登录客户端(maFile 里的可能只能给手机 App 用)。
fn usable_token(token: &str) -> bool {
    Claims::of(token).is_some_and(|claims| {
        claims.iss == "steam" && claims.aud.iter().any(|aud| aud == "client") && claims.exp > totp::now()
    })
}

enum End {
    /// 用户登出
    Stopped,
    /// 不该再重连
    Fatal(Failure),
    /// 掉线
    Lost(String),
}

struct Task {
    shared: Arc<Shared>,
    name: String,
    key: String,
    cancel: CancellationToken,
    refresh: Arc<Notify>,
    orders: Mutex<UnboundedReceiver<Order>>,
}

/// 要在线的账号做的事。
pub enum Order {
    /// 连上 CS2 GC,把物品的磨损和冷却给我
    Extras(Ask),
    /// 进这个游戏、连它的 GC;`None` 是退出
    Connect(Option<Game>),
}

/// 一次在线期间和 GC 的往来。
#[derive(Default)]
struct Coordinator {
    state: Gc,
    /// 连上 CS2 之后是全部物品的磨损和冷却,跟着 GC 的消息更新
    extras: Option<Arc<Extras>>,
    waiting: Vec<Ask>,
}

impl Coordinator {
    /// 返回要进的游戏(里层 `None` 是退出游戏);外层 `None` 是不用动。
    fn order(&mut self, order: Order) -> Option<Option<Game>> {
        let game = match order {
            Order::Extras(ask) => {
                if let Some(extras) = &self.extras {
                    // 等的人已经走了就算了
                    let _ = ask.send(Ok(Arc::clone(extras)));
                    return None;
                }
                // 前面的人都等到超时了,说明上次没连上,重新进一次
                self.waiting.retain(|ask| !ask.is_closed());
                self.waiting.push(ask);
                if self.waiting.len() > 1 {
                    return None;
                }
                Some(Game::Cs2)
            }
            Order::Connect(Some(game)) if self.state == Gc::On(game) => return None,
            Order::Connect(None) if self.state == Gc::Off => return None,
            Order::Connect(game) => game,
        };
        if game != Some(Game::Cs2) {
            self.answer(&Err("GC 连接已断开或换到了别的游戏".to_owned()));
        }
        self.extras = None;
        self.state = game.map_or(Gc::Off, Gc::Connecting);
        Some(game)
    }

    fn answer(&mut self, answer: &Result<Arc<Extras>, String>) {
        for ask in self.waiting.drain(..) {
            let _ = ask.send(answer.clone());
        }
    }

    fn change(&mut self, change: Change) {
        match change {
            Change::Connected(extras) => {
                let extras = Arc::new(extras);
                self.answer(&Ok(Arc::clone(&extras)));
                self.extras = Some(extras);
                self.state = Gc::On(Game::Cs2);
            }
            Change::Refused(reason) => {
                self.answer(&Err(reason));
                self.extras = None;
                self.state = Gc::Off;
            }
            Change::Lost => {
                self.extras = None;
                self.state = Gc::Connecting(Game::Cs2);
            }
            Change::Put(id, extra) => {
                if let Some(extras) = &mut self.extras {
                    Arc::make_mut(extras).insert(id, extra);
                }
            }
            Change::Removed(id) => {
                if let Some(extras) = &mut self.extras {
                    Arc::make_mut(extras).remove(&id);
                }
            }
        }
    }
}

impl Task {
    fn log(&self, level: Level, text: impl std::fmt::Display) {
        self.shared.log(level, format!("{}：{text}", self.name));
    }

    /// 已经登出的任务不能再改状态。
    fn status(&self, status: Status) {
        if !self.cancel.is_cancelled() {
            self.shared.send(Event::Status(self.key.clone(), status));
        }
    }

    fn gc(&self, gc: Gc) {
        if !self.cancel.is_cancelled() {
            self.shared.send(Event::Gc(self.key.clone(), gc));
        }
    }

    async fn run(self, code: String, delay: Duration) {
        let cancel = self.cancel.clone();
        let last = tokio::select! {
            // 在线时由 hold 自己处理登出(要给 Steam 发登出消息),这里管的是登录途中和等重连时
            () = async { cancel.cancelled().await; sleep(Duration::from_secs(5)).await } => None,
            last = async {
                if !delay.is_zero() {
                    self.status(Status::Queued);
                    self.wait(delay).await?;
                }
                self.keep_online(code).await
            } => last,
        };
        if self.cancel.is_cancelled() {
            return;
        }
        self.shared.live.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.key);
        if let Some(status) = last {
            self.status(status);
        }
    }

    /// 返回最后停在什么状态。
    async fn keep_online(&self, mut code: String) -> Option<Status> {
        let mut been_online = false;
        let mut failures = 0;
        loop {
            self.status(if been_online { Status::Reconnecting } else { Status::Connecting });
            let result = tokio::select! {
                () = self.cancel.cancelled() => return None,
                result = self.attempt(std::mem::take(&mut code)) => result,
            };
            let failure = match result {
                Ok(online) => {
                    failures = 0;
                    been_online = true;
                    match self.hold(online).await {
                        End::Stopped => return None,
                        End::Fatal(failure) => failure,
                        End::Lost(reason) => {
                            self.status(Status::Reconnecting);
                            self.log(Level::Warn, format!("{reason}，稍后自动重连"));
                            self.wait(reconnect_delay(0)).await?;
                            continue;
                        }
                    }
                }
                Err(failure) => failure,
            };
            let retry = match failure.kind {
                FailKind::Network => true,
                // 刚开始就被限制的,马上再试只会更糟
                FailKind::RateLimited => been_online,
                FailKind::NeedCode => {
                    self.log(Level::Warn, "登录需要验证码");
                    return Some(Status::NeedCode);
                }
                _ => false,
            };
            failures += 1;
            let tries = if been_online { RECONNECT_TRIES } else { FIRST_RETRIES };
            if !retry || failures > tries {
                self.log(Level::Error, &failure);
                if matches!(failure.kind, FailKind::WrongPassword | FailKind::Account) {
                    // 下次启动也别再试了
                    let _ = self.shared.store().set_want_online(&self.name, false);
                }
                return Some(Status::Failed(failure.text));
            }
            let delay = if been_online { reconnect_delay(failures) } else { FIRST_DELAY };
            self.log(Level::Warn, format!("{failure}，{} 后重试", spoken(delay)));
            self.wait(delay).await?;
        }
    }

    /// 等一会;期间登出返回 None。
    async fn wait(&self, delay: Duration) -> Option<()> {
        tokio::select! {
            () = self.cancel.cancelled() => None,
            () = sleep(delay) => Some(()),
        }
    }

    /// 登录一次:先用保存的令牌,失效了再用密码。
    async fn attempt(&self, code: String) -> Result<Online, Failure> {
        let refuse = |text: String| Failure { kind: FailKind::Account, text };
        let proxy = self.shared.proxy_for(&self.name).map_err(refuse)?;
        if let Some((proxy, _)) = &proxy {
            let limit = || {
                let config = self.shared.store().proxies().ok();
                config.and_then(|config| Some(config.find(&proxy.id)?.logins_per_minute)).unwrap_or(0)
            };
            self.shared.pool.login_turn(&proxy.id, limit, || self.status(Status::Queued)).await;
        }
        let proxy = proxy.map(|(proxy, slot)| pool::endpoint(&proxy, slot.index));

        let (password, shared_secret, token) = {
            let store = self.shared.store();
            let broken = |error: store::Error| refuse(error.to_string());
            let account = store.accounts().map_err(broken)?.into_iter().find(|account| account.key() == self.key);
            let account = account.ok_or_else(|| refuse("账号不在名单里了".to_owned()))?;
            let secrets = store.mafile_secrets(&self.name).map_err(broken)?.unwrap_or_default();
            let saved = store.session(&self.name).map_err(broken)?.unwrap_or_default().refresh_token;
            let token = [saved, secrets.refresh_token].into_iter().find(|token| usable_token(token));
            let secret = if secrets.shared_secret.is_empty() { account.shared_secret } else { secrets.shared_secret };
            (account.password, secret, token)
        };
        if let Some(token) = token.filter(|_| code.is_empty()) {
            match log_in(&self.name, Credentials::Token(token), proxy.as_ref()).await {
                Err(failure) if failure.kind == FailKind::TokenRejected && !password.is_empty() => {
                    self.log(Level::Info, "登录令牌已失效，改用密码登录");
                }
                other => return other,
            }
        }
        if password.is_empty() {
            return Err(refuse("没有密码，也没有能用的登录令牌".to_owned()));
        }
        let given = !code.is_empty();
        let code = if given { code } else { totp::auth_code(&shared_secret, totp::now()).unwrap_or_default() };
        let generated = !given && !code.is_empty();
        let credentials = |code| Credentials::Password { password: password.clone(), code };
        match log_in(&self.name, credentials(code), proxy.as_ref()).await {
            Err(failure) if failure.kind == FailKind::WrongCode && generated => {
                // 刚好换码,或这个码刚用过:等下一个再试一次
                let left = totp::PERIOD - totp::now() % totp::PERIOD + 1;
                sleep(Duration::from_secs(left as u64)).await;
                let next = totp::auth_code(&shared_secret, totp::now()).unwrap_or_default();
                log_in(&self.name, credentials(next), proxy.as_ref()).await
            }
            other => other,
        }
    }

    async fn hold(&self, mut online: Online) -> End {
        let mut token = online.refresh_token();
        let steam_id = online.steam_id();
        self.learn(|facts| facts.public_ip = online.public_ip());
        self.save(|session| {
            session.steam_id.clone_from(&steam_id);
            session.refresh_token.clone_from(&token);
        });
        {
            let store = self.shared.store();
            let saved =
                store.set_want_online(&self.name, true).and_then(|()| store.update_profile(&self.name, &steam_id, ""));
            if let Err(error) = saved {
                self.log(Level::Error, error);
            }
        }
        self.log(Level::Success, "登录成功");
        self.status(Status::Online);
        self.shared.send(Event::Changed);

        let mut gc = Coordinator::default();
        let mut orders = self.orders.lock().await;
        let mut web_at = Instant::now();
        let mut web_failures = 0;
        loop {
            tokio::select! {
                () = self.cancel.cancelled() => {
                    online.log_off().await;
                    return End::Stopped;
                }
                Some(order) = orders.recv() => {
                    if let Order::Connect(game) = &order {
                        self.log(Level::Info, match game {
                            Some(game) => format!("正在连接 {} GC", game.label()),
                            None => "已断开 GC".to_owned(),
                        });
                    }
                    if let Some(game) = gc.order(order) {
                        self.gc(gc.state);
                        if let Err(failure) = online.play(game).await {
                            return End::Lost(failure.text);
                        }
                    }
                }
                event = online.next_event() => match event {
                    Remote::Cs2(change) => {
                        match &change {
                            Change::Connected(_) => self.log(Level::Success, "已连上 CS2 GC"),
                            Change::Refused(reason) => self.log(Level::Error, format!("CS2 GC 不让连：{reason}")),
                            Change::Lost => self.log(Level::Warn, "CS2 GC 断了，正在重连"),
                            Change::Put(..) | Change::Removed(_) => {}
                        }
                        let before = gc.state;
                        gc.change(change);
                        if gc.state != before {
                            self.gc(gc.state);
                        }
                    }
                    Remote::Tf2(connected) => {
                        gc.state = if connected { Gc::On(Game::Tf2) } else { Gc::Connecting(Game::Tf2) };
                        self.gc(gc.state);
                        if connected {
                            self.log(Level::Success, "已连上 TF2 GC");
                        } else {
                            self.log(Level::Warn, "TF2 GC 断了，正在重连");
                        }
                    }
                    Remote::Profile { persona, country } => {
                        self.learn(|facts| facts.login_country = country);
                        self.save(|session| session.persona_name = persona);
                    }
                    Remote::Wallet { has_wallet, balance, currency } => {
                        let balance = has_wallet.then_some(balance);
                        let currency = Some(currency).filter(|id| *id > 0);
                        let country = currency.map_or("", money::country);
                        let saved = {
                            let store = self.shared.store();
                            store
                                .update_wallet(&self.name, has_wallet, balance, currency)
                                .and_then(|()| store.guess_country(&self.name, country))
                        };
                        if let Err(error) = saved {
                            self.log(Level::Error, error);
                        }
                        self.shared.send(Event::Changed);
                    }
                    Remote::LoggedOff(failure) if failure.kind == FailKind::Account => return End::Fatal(failure),
                    Remote::LoggedOff(failure) => return End::Lost(failure.text),
                    Remote::Closed => return End::Lost("和 Steam 的连接断了".to_owned()),
                },
                () = sleep_until(web_at) => web_at = self.renew_web(&mut online, &mut token, &mut web_failures).await,
                () = self.refresh.notified() => {
                    web_at = self.renew_web(&mut online, &mut token, &mut web_failures).await;
                }
            }
        }
    }

    /// 换网页 cookie,返回下次什么时候换。
    async fn renew_web(&self, online: &mut Online, token: &mut String, failures: &mut u32) -> Instant {
        match online.web_login(token).await {
            Ok(login) => {
                *failures = 0;
                if let Some(fresh) = login.refresh_token {
                    *token = fresh;
                }
                self.save(|session| {
                    session.refresh_token.clone_from(token);
                    session.cookie_header = login.cookie_header;
                });
                let now = Local::now();
                let first = self.learn(|facts| facts.web.replace((now, now + WEB_REFRESH)).is_none());
                if first {
                    // 不耽误登录,查不到也没关系
                    tokio::spawn(super::history::learn_country(Arc::clone(&self.shared), self.name.clone()));
                }
                Instant::now() + WEB_REFRESH
            }
            Err(failure) => {
                *failures += 1;
                if *failures == 1 {
                    self.log(Level::Warn, format!("网页登录没成功（手机确认要用）：{failure}"));
                }
                Instant::now() + (WEB_RETRY * *failures).min(Duration::from_secs(1800))
            }
        }
    }

    /// 记下只在这次运行里有用的事,并让详情页更新。
    fn learn<T>(&self, change: impl FnOnce(&mut Facts) -> T) -> T {
        let value = change(self.shared.facts().entry(self.key.clone()).or_default());
        self.shared.send(Event::Session);
        value
    }

    fn save(&self, change: impl FnOnce(&mut Session)) {
        let store = self.shared.store();
        let result = store.session(&self.name).and_then(|session| {
            let mut session = session.unwrap_or_default();
            session.account_name.clone_from(&self.name);
            change(&mut session);
            store.put_session(&session)
        });
        if let Err(error) = result {
            self.log(Level::Error, format!("登录状态没存上：{error}"));
        }
        self.shared.send(Event::Session);
    }
}

fn spoken(delay: Duration) -> String {
    match delay.as_secs() {
        seconds if seconds >= 60 => format!("{} 分钟", seconds / 60),
        seconds => format!("{} 秒", seconds.max(1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_then_stays() {
        let seconds: Vec<u64> = (0..=6).map(|failures| reconnect_delay(failures).as_secs()).collect();
        assert_eq!(seconds, [5, 60, 120, 240, 480, 600, 600]);
    }

    #[test]
    fn everyone_waiting_for_the_gc_gets_an_answer() {
        use tokio::sync::oneshot::channel;

        let mut gc = Coordinator::default();
        let ((first, one), (second, two)) = (channel(), channel());
        assert_eq!(gc.order(Order::Extras(first)), Some(Some(Game::Cs2)), "第一个来问的要进游戏");
        assert_eq!(gc.order(Order::Extras(second)), None);
        gc.change(Change::Refused("维护".into()));
        assert_eq!(one.blocking_recv().unwrap(), Err("维护".to_owned()));
        assert!(two.blocking_recv().unwrap().is_err());
        assert_eq!(gc.state, Gc::Off);

        let (gone, _) = channel();
        assert!(gc.order(Order::Extras(gone)).is_some());
        let (third, three) = channel();
        assert!(gc.order(Order::Extras(third)).is_some(), "前一个没等到就走了,要重新进");
        gc.change(Change::Connected(Extras::new()));
        assert!(three.blocking_recv().unwrap().unwrap().is_empty());

        gc.change(Change::Put(5, steam::cs2::Extra { seed: Some(1), ..Default::default() }));
        let (fourth, four) = channel();
        assert_eq!(gc.order(Order::Extras(fourth)), None);
        assert_eq!(four.blocking_recv().unwrap().unwrap()[&5].seed, Some(1));
    }

    #[test]
    fn switching_games_drops_the_old_connection() {
        let mut gc = Coordinator::default();
        assert_eq!(gc.order(Order::Connect(None)), None);
        assert_eq!(gc.order(Order::Connect(Some(Game::Cs2))), Some(Some(Game::Cs2)));
        gc.change(Change::Connected(Extras::new()));
        assert_eq!(gc.order(Order::Connect(Some(Game::Cs2))), None, "已经连着");
        assert_eq!(gc.order(Order::Connect(Some(Game::Tf2))), Some(Some(Game::Tf2)));
        assert_eq!((gc.state, gc.extras.is_none()), (Gc::Connecting(Game::Tf2), true));

        let (ask, answer) = tokio::sync::oneshot::channel();
        assert_eq!(gc.order(Order::Extras(ask)), Some(Some(Game::Cs2)), "看库存要换回 CS2");
        assert_eq!(gc.order(Order::Connect(None)), Some(None));
        assert!(answer.blocking_recv().unwrap().is_err());
        assert_eq!(gc.state, Gc::Off);
    }

    #[test]
    fn only_client_tokens_are_used() {
        let token = |json: &str| format!("x.{}.y", URL_SAFE_NO_PAD.encode(json));
        let later = totp::now() + 100;
        assert!(usable_token(&token(&format!(r#"{{"iss":"steam","aud":["client","web"],"exp":{later}}}"#))));
        assert!(!usable_token(&token(&format!(r#"{{"iss":"steam","aud":["mobile"],"exp":{later}}}"#))));
        assert!(!usable_token(&token(r#"{"iss":"steam","aud":["client"],"exp":1}"#)));
        assert!(!usable_token(""));
    }
}
