//! 登录一个账号并守着这条连接。

use std::collections::VecDeque;
use std::io::{Cursor, Write};
use std::pin::Pin;
use std::time::Duration;

use bytes::BytesMut;
use futures_util::stream::BoxStream;
use futures_util::{Stream, StreamExt};
use steam_vent::auth::{
    AuthConfirmationHandler, ConfirmationAction, ConfirmationMethod, NullGuardDataStore,
    UserProvidedAuthConfirmationHandler,
};
use steam_vent::message::{EncodableMessage, MalformedBody, MessageBodyError};
use steam_vent::{
    Connection, ConnectionError, ConnectionTrait, EResult, LoginError, NetMessage, NetMessageHeader, NetworkError,
    ReadonlyConnection,
};
use steam_vent_proto::enums_clientserver::EMsg;
use steam_vent_proto::steammessages_auth_steamclient::{
    CAuthentication_AccessToken_GenerateForApp_Request, ETokenRenewalType,
};
use steam_vent_proto::steammessages_clientserver::cmsg_client_games_played::GamePlayed;
use steam_vent_proto::steammessages_clientserver::{CMsgClientGamesPlayed, CMsgClientWalletInfoUpdate};
use steam_vent_proto::steammessages_clientserver_login::{
    CMsgClientAccountInfo, CMsgClientLogOff, CMsgClientLoggedOff,
};
use tokio::time::{Instant, sleep_until, timeout};
use tokio_util::sync::CancellationToken;

use crate::cm;
use crate::cs2::{self, Change};
use crate::gc::{self, FromGc, Game, GcPacket, ToGc};
use crate::shop::major::Tokens;
use crate::shop::{AuthRequest, Line, REPLY_TIMEOUT, Wallet};
use crate::transport::{ConnectError, Link, Proxy, connect};

/// 登录时报给 Steam 的机器名(steam-vent 里写死的)
pub const DEVICE_NAME: &str = "DESKTOP-VENT";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(45);
/// 进游戏后等多久跟 GC 打招呼;没回应就再打,间隔翻倍
const HELLO_FIRST: Duration = Duration::from_millis(500);
const HELLO_GAP: Duration = Duration::from_secs(2);
const HELLO_GAP_MAX: Duration = Duration::from_secs(60);

/// 用什么登录。
pub enum Credentials {
    /// 上次登录留下的令牌
    Token(String),
    /// 密码,加上手机令牌 / 邮箱验证码(没有为空)
    Password { password: String, code: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailKind {
    /// 要验证码
    NeedCode,
    WrongCode,
    WrongPassword,
    /// 保存的令牌失效了,要改用密码
    TokenRejected,
    RateLimited,
    /// 账号被封、被锁、被顶下线等,重试也没用
    Account,
    /// 网络、代理、Steam 忙,过会可以再试
    Network,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{text}")]
pub struct Failure {
    pub kind: FailKind,
    pub text: String,
}

impl Failure {
    fn new(kind: FailKind, text: impl Into<String>) -> Self {
        Self { kind, text: text.into() }
    }
}

/// Steam 的结果码分类。`token`:是在用令牌登录。
pub fn classify(result: EResult, token: bool) -> Failure {
    use FailKind::*;
    let (kind, text) = match result {
        EResult::InvalidPassword | EResult::AccessDenied | EResult::Expired | EResult::Revoked if token => {
            (TokenRejected, "登录令牌已失效")
        }
        EResult::InvalidPassword | EResult::IllegalPassword => (WrongPassword, "账号或密码不对"),
        EResult::AccountLogonDenied
        | EResult::AccountLoginDeniedNeedTwoFactor
        | EResult::AccountLogonDeniedVerifiedEmailRequired => (NeedCode, "需要验证码"),
        EResult::TwoFactorCodeMismatch | EResult::InvalidLoginAuthCode | EResult::ExpiredLoginAuthCode => {
            (WrongCode, "验证码不对")
        }
        EResult::RateLimitExceeded
        | EResult::AccountLoginDeniedThrottle
        | EResult::LimitExceeded
        | EResult::AccountActivityLimitExceeded => (RateLimited, "登录太频繁，被 Steam 限制了"),
        EResult::LoggedInElsewhere | EResult::LogonSessionReplaced | EResult::AlreadyLoggedInElsewhere => {
            (Account, "账号在别处登录，这边被顶下线")
        }
        EResult::Banned | EResult::AccountDisabled | EResult::Suspended => (Account, "账号被封禁或停用"),
        EResult::AccountLockedDown => (Account, "账号被锁定"),
        EResult::AccountNotFound | EResult::AccountHasBeenDeleted => (Account, "账号不存在"),
        EResult::PasswordRequiredToKickSession => (Account, "账号正在别处使用"),
        _ => return Failure::new(Network, format!("Steam 返回 {result:?}")),
    };
    Failure::new(kind, text)
}

fn failure_of(error: ConnectionError, token: bool) -> Failure {
    match error {
        ConnectionError::Network(NetworkError::ApiError(result)) => classify(result, token),
        ConnectionError::LoginError(LoginError::Unknown(result)) => classify(result, token),
        // steam-vent 把密码错、停用、锁定合成了一种
        ConnectionError::LoginError(LoginError::InvalidCredentials) if !token => {
            Failure::new(FailKind::WrongPassword, "密码不对，或账号被停用、锁定")
        }
        ConnectionError::LoginError(LoginError::InvalidCredentials | LoginError::InvalidSteamId)
        | ConnectionError::AccessToken(_) => Failure::new(FailKind::TokenRejected, "登录令牌已失效"),
        ConnectionError::LoginError(LoginError::RateLimited) => classify(EResult::RateLimitExceeded, token),
        ConnectionError::LoginError(LoginError::SteamGuardRequired)
        | ConnectionError::UnsupportedConfirmationAction(_) => {
            classify(EResult::AccountLoginDeniedNeedTwoFactor, token)
        }
        other => Failure::new(FailKind::Network, format!("登录没完成：{other}")),
    }
}

impl From<ConnectError> for Failure {
    fn from(error: ConnectError) -> Self {
        Self::new(FailKind::Network, error.to_string())
    }
}

/// 没有验证码时用:什么都不处理,需要验证码的登录会马上失败。
struct NoCode;

impl AuthConfirmationHandler for NoCode {
    async fn handle_confirmation(self, _allowed: &[ConfirmationMethod]) -> Option<ConfirmationAction> {
        None
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Profile {
        persona: String,
        country: String,
    },
    Wallet {
        has_wallet: bool,
        balance: f64,
        currency: i64,
    },
    /// CS2 GC 来的变化
    Cs2(Change),
    /// TF2 GC 连上了 / 断了(会自己重连)
    Tf2(bool),
    /// Major 代币有变
    Tokens(Tokens),
    /// 被 Steam 登出
    LoggedOff(Failure),
    /// 连接断了
    Closed,
}

type Events<T> = Pin<Box<dyn Stream<Item = Result<T, NetworkError>> + Send>>;

/// 已登录的连接。丢掉它连接就关闭。
pub struct Online {
    connection: Connection,
    link: Link,
    profile: Events<CMsgClientAccountInfo>,
    wallet: Events<CMsgClientWalletInfoUpdate>,
    logged_off: Events<CMsgClientLoggedOff>,
    from_gc: Events<FromGc>,
    /// 正在哪个游戏里
    playing: Option<Game>,
    /// 还没连上 GC 时:下次什么时候打招呼、之后隔多久
    hello: Option<(Instant, Duration)>,
    tokens: Tokens,
    pending: VecDeque<Event>,
}

/// 网页登录状态。
pub struct WebLogin {
    pub cookie_header: String,
    /// Steam 顺便换了新的登录令牌时才有
    pub refresh_token: Option<String>,
}

pub async fn log_in(account: &str, credentials: Credentials, proxy: Option<&Proxy>) -> Result<Online, Failure> {
    let work = async {
        let server = cm::pick_server().await.map_err(|error| Failure::new(FailKind::Network, error.to_string()))?;
        let (connection, link) = connect(&server, proxy).await?;
        // 登录回复之后马上就会来这些消息,要先订阅
        let profile: Events<_> = Box::pin(connection.on::<CMsgClientAccountInfo>());
        let wallet: Events<_> = Box::pin(connection.on::<CMsgClientWalletInfoUpdate>());
        let logged_off: Events<_> = Box::pin(connection.on::<CMsgClientLoggedOff>());
        let from_gc: Events<_> = Box::pin(connection.on::<FromGc>());
        let closed = link.closed.clone();
        let login = async {
            match credentials {
                Credentials::Token(token) => {
                    connection.access(account, &token).await.map_err(|error| failure_of(error, true))
                }
                Credentials::Password { password, code } if code.is_empty() => connection
                    .login(account, &password, NullGuardDataStore, NoCode)
                    .await
                    .map_err(|error| failure_of(error, false)),
                Credentials::Password { password, code } => {
                    let input = Cursor::new(format!("{code}\n").into_bytes());
                    let handler = UserProvidedAuthConfirmationHandler::new(input, tokio::io::sink());
                    connection
                        .login(account, &password, NullGuardDataStore, handler)
                        .await
                        .map_err(|error| failure_of(error, false))
                }
            }
        };
        let connection = tokio::select! {
            result = login => result?,
            () = closed.cancelled() => return Err(Failure::new(FailKind::Network, "登录途中连接断了")),
        };
        let (hello, tokens, pending) = (None, Tokens::default(), VecDeque::new());
        Ok(Online { connection, link, profile, wallet, logged_off, from_gc, playing: None, hello, tokens, pending })
    };
    timeout(LOGIN_TIMEOUT, work).await.unwrap_or_else(|_| Err(Failure::new(FailKind::Network, "登录超时")))
}

impl Online {
    pub fn steam_id(&self) -> String {
        self.connection.steam_id().steam64().to_string()
    }

    /// Steam 看到的出口 IP。
    pub fn public_ip(&self) -> String {
        self.connection.public_ip().map(|ip| ip.to_string()).unwrap_or_default()
    }

    /// 下次免密码登录用的令牌。
    pub fn refresh_token(&self) -> String {
        self.connection.access_token().unwrap_or_default().to_owned()
    }

    /// 换网页 cookie;快过期的登录令牌 Steam 会顺便换新。
    pub async fn web_login(&mut self, refresh_token: &str) -> Result<WebLogin, Failure> {
        let steam_id = self.connection.steam_id().steam64();
        let mut request = CAuthentication_AccessToken_GenerateForApp_Request::new();
        request.set_refresh_token(refresh_token.to_owned());
        request.set_steamid(steam_id);
        request.set_renewal_type(ETokenRenewalType::k_ETokenRenewalType_Allow);
        let mut reply = self
            .connection
            .service_method(request)
            .await
            .map_err(|error| failure_of(ConnectionError::Network(error), true))?;
        let access = reply.take_access_token();
        if access.is_empty() {
            return Err(Failure::new(FailKind::Network, "Steam 没给网页登录令牌"));
        }
        let session_id: String = random_session_id();
        Ok(WebLogin {
            cookie_header: format!("steamLoginSecure={steam_id}%7C%7C{access}; sessionid={session_id}"),
            refresh_token: Some(reply.take_refresh_token()).filter(|token| !token.is_empty()),
        })
    }

    /// 进游戏(原来在别的游戏就换过去),然后跟它的 GC 打招呼,连上时会有
    /// [`Change::Connected`] 或 [`Event::Tf2`];`None` 是退出游戏。
    pub async fn play(&mut self, game: Option<Game>) -> Result<(), Failure> {
        self.connection
            .send_with_kind(games_played(game), EMsg::k_EMsgClientGamesPlayedWithDataBlob)
            .await
            .map_err(|error| failure_of(ConnectionError::Network(error), true))?;
        self.playing = game;
        self.hello = game.map(|_| (Instant::now() + HELLO_FIRST, HELLO_GAP));
        self.pending.clear();
        Ok(())
    }

    async fn say_hello(&mut self) {
        let Some(game) = self.playing else { return };
        let body = match game {
            Game::Cs2 => cs2::hello(),
            // TF2 的不用带内容
            Game::Tf2 => Ok(Vec::new()),
        };
        let Ok(message) =
            body.map_err(gc::GcError::from).and_then(|body| gc::encode(game.app_id(), cs2::HELLO, gc::JOB_NONE, &body))
        else {
            return;
        };
        // 发不出去说明连接断了,另外会知道
        let header = gc_header(header_of(&self.connection), game);
        let _ = self.connection.raw_send(header, ToGc(message)).await;
    }

    fn heard_from_gc(&mut self, message: &FromGc) {
        let Ok(packet) = gc::decode(&message.0) else { return };
        // 换游戏之后可能还会来前一个游戏的
        if self.playing.is_none_or(|game| game.app_id() != packet.app_id) {
            return;
        }
        if self.playing == Some(Game::Tf2) {
            return self.heard_from_tf2(&packet);
        }
        // 排在“连上了”前面:等 GC 的人一连上就能看到代币
        if self.tokens.follow(&packet) {
            self.pending.push_back(Event::Tokens(self.tokens.clone()));
        }
        // 解不开的消息当没收到:等不到回应的那边会超时
        for change in cs2::read(&packet).unwrap_or_default() {
            match change {
                Change::Connected(_) | Change::Refused(_) => self.hello = None,
                Change::Lost if self.hello.is_none() => self.hello = Some((Instant::now() + HELLO_FIRST, HELLO_GAP)),
                Change::Lost => continue,
                _ => {}
            }
            self.pending.push_back(Event::Cs2(change));
        }
    }

    fn heard_from_tf2(&mut self, packet: &GcPacket) {
        match packet.msg_type {
            cs2::WELCOME => self.hello = None,
            cs2::GOODBYE if self.hello.is_none() => self.hello = Some((Instant::now() + HELLO_FIRST, HELLO_GAP)),
            _ => return,
        }
        self.pending.push_back(Event::Tf2(self.hello.is_none()));
    }

    pub async fn next_event(&mut self) -> Event {
        loop {
            if let Some(event) = self.pending.pop_front() {
                return event;
            }
            let hello_at = self.hello.map(|(at, _)| at);
            tokio::select! {
                Some(message) = self.from_gc.next() => if let Ok(message) = message {
                    self.heard_from_gc(&message);
                },
                () = async { sleep_until(hello_at.unwrap_or_else(Instant::now)).await }, if hello_at.is_some() => {
                    if let Some((at, gap)) = &mut self.hello {
                        *at = Instant::now() + *gap;
                        *gap = (*gap * 2).min(HELLO_GAP_MAX);
                    }
                    self.say_hello().await;
                }
                Some(message) = self.profile.next() => if let Ok(info) = message {
                    return Event::Profile {
                        persona: info.persona_name().to_owned(),
                        country: info.ip_country().to_owned(),
                    };
                },
                Some(message) = self.wallet.next() => if let Ok(info) = message {
                    let cents = info.balance64.unwrap_or_else(|| i64::from(info.balance()));
                    return Event::Wallet {
                        has_wallet: info.has_wallet(),
                        balance: cents as f64 / 100.0,
                        currency: i64::from(info.currency()),
                    };
                },
                Some(message) = self.logged_off.next() => if let Ok(info) = message {
                    let result = EResult::try_from(info.eresult()).unwrap_or(EResult::Invalid);
                    return Event::LoggedOff(classify(result, true));
                },
                () = self.link.closed.cancelled() => return Event::Closed,
            }
        }
    }

    /// 给别的任务用的线路:能发 GC 消息、听回应、同意扣款。
    pub fn wire(&self) -> Wire {
        Wire { connection: self.connection.clone(), closed: self.link.closed.clone() }
    }

    pub async fn log_off(self) {
        // 连不上也无所谓,丢掉连接 Steam 过会自己会发现
        let _ = timeout(Duration::from_secs(3), self.connection.send(CMsgClientLogOff::new())).await;
    }
}

pub(crate) fn games_played(game: Option<Game>) -> CMsgClientGamesPlayed {
    let game_of = |game: Game| GamePlayed { game_id: Some(u64::from(game.app_id())), ..GamePlayed::default() };
    let games_played = game.into_iter().map(game_of).collect();
    CMsgClientGamesPlayed { games_played, ..CMsgClientGamesPlayed::default() }
}

/// 这个账号发消息用的头。
fn header_of(connection: &Connection) -> NetMessageHeader {
    NetMessageHeader {
        session_id: connection.session_id(),
        steam_id: connection.steam_id(),
        ..NetMessageHeader::default()
    }
}

pub(crate) fn gc_header(account: NetMessageHeader, game: Game) -> NetMessageHeader {
    NetMessageHeader { source_app_id: Some(game.app_id()), ..account }
}

/// 从在线账号分出来的线路,可以交给别的任务;账号登出或掉线后就不能用了。
#[derive(Clone)]
pub struct Wire {
    connection: Connection,
    closed: CancellationToken,
}

impl Wire {
    /// 从现在起收到的这种消息,断线时结束。
    fn listen<T: NetMessage + 'static, R: Send + 'static>(
        &self,
        pick: impl Fn(T) -> Option<R> + Send + Clone + 'static,
    ) -> BoxStream<'static, R> {
        let messages = self.connection.on::<T>();
        messages
            .filter_map(move |message| std::future::ready(message.ok().and_then(&pick)))
            .take_until(self.closed.clone().cancelled_owned())
            .boxed()
    }
}

impl Line for Wire {
    async fn send(&self, game: Game, kind: u32, job: u64, body: Vec<u8>) -> Result<(), String> {
        let message = gc::encode(game.app_id(), kind, job, &body).map_err(|error| error.to_string())?;
        let header = gc_header(header_of(&self.connection), game);
        let sent = self.connection.raw_send(header, ToGc(message)).await;
        sent.map_err(|error| format!("发给 GC 没成功：{error}"))
    }

    fn packets(&self) -> BoxStream<'static, GcPacket> {
        self.listen(|message: FromGc| gc::decode(&message.0).ok())
    }

    fn auth_requests(&self) -> BoxStream<'static, AuthRequest> {
        self.listen(|message: AuthRequestMessage| Some(message.0))
    }

    async fn authorize(&self, trans_id: u64) -> Result<u32, String> {
        // 默认只等 10 秒
        let mut connection = self.connection.clone();
        connection.set_timeout(REPLY_TIMEOUT);
        let reply: AuthorizeReply = connection.job(Authorize { trans_id }).await.map_err(|error| error.to_string())?;
        Ok(reply.0)
    }

    fn wallets(&self) -> BoxStream<'static, Wallet> {
        self.listen(|info: CMsgClientWalletInfoUpdate| {
            Some(Wallet {
                has_wallet: info.has_wallet(),
                cents: info.balance64.unwrap_or_else(|| i64::from(info.balance())),
                currency: i64::from(info.currency()),
            })
        })
    }
}

fn malformed(kind: EMsg, text: &str) -> MalformedBody {
    MalformedBody::new(kind, MessageBodyError::Other(text.to_owned()))
}

/// ClientMicroTxnAuthRequest,不是 protobuf。
#[derive(Debug)]
pub(crate) struct AuthRequestMessage(pub(crate) AuthRequest);

impl EncodableMessage for AuthRequestMessage {
    fn read_body(data: BytesMut, _header: &NetMessageHeader) -> Result<Self, MalformedBody> {
        AuthRequest::parse(&data).map(Self).map_err(|error| malformed(Self::KIND, &error.to_string()))
    }
}

impl NetMessage for AuthRequestMessage {
    type KindEnum = EMsg;
    const KIND: EMsg = EMsg::k_EMsgClientMicroTxnAuthRequest;
}

/// ClientMicroTxnAuthorize:扣款编号 u64 + 同意 u32。
#[derive(Debug)]
pub(crate) struct Authorize {
    pub(crate) trans_id: u64,
}

impl EncodableMessage for Authorize {
    fn write_body<W: Write>(&self, mut writer: W) -> Result<(), std::io::Error> {
        writer.write_all(&self.trans_id.to_le_bytes())?;
        writer.write_all(&1_u32.to_le_bytes())
    }

    fn encode_size(&self) -> usize {
        12
    }
}

impl NetMessage for Authorize {
    type KindEnum = EMsg;
    const KIND: EMsg = EMsg::k_EMsgClientMicroTxnAuthorize;
}

/// ClientMicroTxnAuthorizeResponse 开头的结果码。
#[derive(Debug)]
struct AuthorizeReply(u32);

impl EncodableMessage for AuthorizeReply {
    fn read_body(data: BytesMut, _header: &NetMessageHeader) -> Result<Self, MalformedBody> {
        let result = data.first_chunk().ok_or_else(|| malformed(Self::KIND, "太短"))?;
        Ok(Self(u32::from_le_bytes(*result)))
    }
}

impl NetMessage for AuthorizeReply {
    type KindEnum = EMsg;
    const KIND: EMsg = EMsg::k_EMsgClientMicroTxnAuthorizeResponse;
}

/// 24 位十六进制的随机 sessionid。
fn random_session_id() -> String {
    let mut bytes = [0_u8; 12];
    // 系统随机数几乎不会失败;真失败了全 0 也只是一个弱的防跨站串
    let _ = getrandom::fill(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_account_problems_stop_retrying() {
        assert_eq!(classify(EResult::InvalidPassword, true).kind, FailKind::TokenRejected);
        assert_eq!(classify(EResult::InvalidPassword, false).kind, FailKind::WrongPassword);
        assert_eq!(classify(EResult::LogonSessionReplaced, true).kind, FailKind::Account);
        assert_eq!(classify(EResult::TryAnotherCM, false).kind, FailKind::Network);
        assert_eq!(classify(EResult::RateLimitExceeded, false).kind, FailKind::RateLimited);
    }

    #[test]
    fn session_ids_are_random_hex() {
        let (one, two) = (random_session_id(), random_session_id());
        assert_eq!(one.len(), 24);
        assert_ne!(one, two);
    }
}
