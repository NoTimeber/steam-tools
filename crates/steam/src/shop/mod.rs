//! 游戏内商店(CS2、TF2 的 GC 商店):查价目表、用钱包余额下单。
//!
//! 下单三步:PurchaseInit → Steam 推来扣款请求(MicroTxn),同意扣款 → PurchaseFinalize。

pub mod items;
pub mod major;
pub mod sheet;

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use steam_vent_proto::csgo::base_gcmessages::{
    CGCStorePurchaseInit_LineItem, CMsgGCStorePurchaseFinalize, CMsgGCStorePurchaseFinalizeResponse,
    CMsgGCStorePurchaseInit, CMsgGCStorePurchaseInitResponse, CMsgStoreGetUserData, CMsgStoreGetUserDataResponse,
};
use steam_vent_proto::protobuf::Message;
use tokio::time::timeout;

use crate::gc::{Game, GcPacket};
use crate::kv;

const GET_USER_DATA: (u32, u32) = (2500, 2501);
const PURCHASE_INIT: (u32, u32) = (2510, 2511);
const FINALIZE_CS2: (u32, u32) = (2504, 2505);
const FINALIZE_TF2: (u32, u32) = (2512, 2513);
/// 简体中文
const LANGUAGE: i32 = 6;
const OK: u32 = 1;
pub(crate) const REPLY_TIMEOUT: Duration = Duration::from_secs(15);
/// 成交后等 Steam 推来新余额
const WALLET_TIMEOUT: Duration = Duration::from_secs(5);
/// GC 一笔订单最多几件,所有商品加起来;多了 PurchaseInit 会回 result=2
pub const MAX_UNITS_PER_ORDER: u32 = 20;

/// GC 商店自己的币种编号,和钱包的不是一套(CHF 在钱包里是 4,在这里是 24)。
const STORE_CURRENCIES: [&str; 43] = [
    "USD", "GBP", "EUR", "RUB", "BRL", "", "", "", "JPY", "NOK", "IDR", "MYR", "PHP", "SGD", "THB", "VND", "KRW",
    "TRY", "UAH", "MXN", "CAD", "AUD", "NZD", "PLN", "CHF", "CNY", "TWD", "HKD", "INR", "AED", "SAR", "ZAR", "COP",
    "PEN", "CLP", "ARS", "CRC", "ILS", "KWD", "QAR", "UYU", "KZT", "BYN",
];

fn store_currency(iso: &str) -> Option<i32> {
    let at = STORE_CURRENCIES.iter().position(|one| !iso.is_empty() && *one == iso)?;
    i32::try_from(at).ok()
}

/// Steam 问要不要从钱包扣款。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuthRequest {
    pub app_id: u32,
    /// GC 的交易编号
    pub order_id: u64,
    pub trans_id: u64,
}

impl AuthRequest {
    /// 1 字节前缀,后面是 BinaryKV。
    pub fn parse(body: &[u8]) -> Result<Self, kv::BadKv> {
        let root = kv::parse(body.get(1..).ok_or(kv::BadKv)?)?;
        let table = root.table("MessageObject").unwrap_or(&root);
        let id = |key: &str| table.id(key).unwrap_or(0);
        Ok(Self { app_id: id("appid") as u32, order_id: id("orderid"), trans_id: id("transid") })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wallet {
    pub has_wallet: bool,
    /// 最小单位,如分
    pub cents: i64,
    /// 钱包币种编号
    pub currency: i64,
}

/// 一个账号到 GC 和 Steam 的线路。真的是 [`crate::session::Wire`],测试里用假的。
pub trait Line: Send + Sync {
    /// `job` 是请求编号,GC 回应时带上;不等回应的填 [`gc::JOB_NONE`]
    fn send(&self, game: Game, kind: u32, job: u64, body: Vec<u8>) -> impl Future<Output = Result<(), String>> + Send;
    /// 从现在起收到的 GC 消息;连接断了就结束
    fn packets(&self) -> BoxStream<'static, GcPacket>;
    fn auth_requests(&self) -> BoxStream<'static, AuthRequest>;
    /// 同意扣款,返回 Steam 的结果码
    fn authorize(&self, trans_id: u64) -> impl Future<Output = Result<u32, String>> + Send;
    fn wallets(&self) -> BoxStream<'static, Wallet>;
}

/// 等流里第一个合适的;断线和超时都是错误。
async fn wait_for<T, R>(
    stream: &mut BoxStream<'static, T>,
    what: &str,
    mut pick: impl FnMut(T) -> Option<R>,
) -> Result<R, String> {
    let found = async {
        while let Some(one) = stream.next().await {
            if let Some(found) = pick(one) {
                return Some(found);
            }
        }
        None
    };
    match timeout(REPLY_TIMEOUT, found).await {
        Ok(Some(found)) => Ok(found),
        Ok(None) => Err("和 Steam 的连接断了".to_owned()),
        Err(_) => Err(format!("等{what}超时")),
    }
}

/// 请求编号,每个请求不一样就行
static NEXT_JOB: AtomicU64 = AtomicU64::new(1);

/// 发一条 GC 请求,等对应的回应。
async fn ask<R: Message>(
    line: &impl Line,
    game: Game,
    (kind, reply): (u32, u32),
    body: &impl Message,
    what: &str,
) -> Result<R, String> {
    let body = body.write_to_bytes().map_err(|error| error.to_string())?;
    // 先订阅再发,回应来得再快也不会漏
    let mut packets = line.packets();
    line.send(game, kind, NEXT_JOB.fetch_add(1, Ordering::Relaxed), body).await?;
    let body = wait_for(&mut packets, what, |packet| {
        (packet.app_id == game.app_id() && packet.msg_type == reply).then_some(packet.body)
    })
    .await?;
    R::parse_from_bytes(&body).map_err(|error| format!("{what}解不开：{error}"))
}

/// GC 给的商店资料。
pub struct StoreData {
    /// GC 认为的国家,可能为空
    pub country: String,
    /// 商店币种的 ISO 代码,可能为空
    pub currency: &'static str,
    /// 原始的价目表,用 [`sheet::read`] 解
    pub sheet: Vec<u8>,
}

pub async fn store_data(line: &impl Line, game: Game) -> Result<StoreData, String> {
    let mut request = CMsgStoreGetUserData::new();
    // 0 是没有本地的价目表,要完整的
    request.set_price_sheet_version(0);
    let mut reply: CMsgStoreGetUserDataResponse = ask(line, game, GET_USER_DATA, &request, "GC 的价目表").await?;
    // 0 是没给,不当成美元
    let currency = usize::try_from(reply.currency_deprecated()).ok().filter(|id| *id > 0);
    Ok(StoreData {
        country: reply.country_deprecated().to_owned(),
        currency: currency.and_then(|id| STORE_CURRENCIES.get(id).copied()).unwrap_or_default(),
        sheet: reply.take_price_sheet(),
    })
}

/// 订单里的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderLine {
    pub def_index: u32,
    pub quantity: u32,
    /// 单价,最小单位
    pub price: i64,
}

/// 一笔订单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    pub game: Game,
    /// 两位国家代码
    pub country: String,
    /// 付款币种的 ISO 代码
    pub currency: String,
    pub lines: Vec<OrderLine>,
}

impl Order {
    /// 规则都是网页版实测出来的,不照做会回 result=8:美元是价目表的基准币种,不能带 currency;
    /// 别的带商店编号;purchase_type 不能带;每行的钱是单价乘数量。
    fn init(&self) -> Result<CMsgGCStorePurchaseInit, String> {
        let mut init = CMsgGCStorePurchaseInit::new();
        init.set_country(self.country.clone());
        init.set_language(LANGUAGE);
        if self.currency != "USD" {
            let id = store_currency(&self.currency).ok_or_else(|| format!("游戏商店不收 {}", self.currency))?;
            init.set_currency(id);
        }
        for line in &self.lines {
            let cost = u32::try_from(line.price * i64::from(line.quantity)).ok().filter(|cost| *cost > 0);
            let mut item = CGCStorePurchaseInit_LineItem::new();
            item.set_item_def_id(line.def_index);
            item.set_quantity(line.quantity);
            item.set_cost_in_local_currency(cost.ok_or("订单金额不对")?);
            init.line_items.push(item);
        }
        Ok(init)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuyError {
    pub text: String,
    /// 已经同意扣款了才出的错:钱可能扣了
    pub maybe_paid: bool,
}

impl BuyError {
    fn before(text: impl Into<String>) -> Self {
        Self { text: text.into(), maybe_paid: false }
    }

    fn after(text: impl std::fmt::Display) -> Self {
        Self { text: text.to_string(), maybe_paid: true }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bought {
    pub transaction: u64,
    /// 新物品的编号
    pub items: Vec<u64>,
    /// 成交后的钱包;Steam 没及时推来是 `None`
    pub wallet: Option<Wallet>,
}

/// 真的下一笔单,会扣钱包余额。出错后不会、调用方也不该自动重试。
pub async fn buy(line: &impl Line, order: &Order) -> Result<Bought, BuyError> {
    let init = order.init().map_err(BuyError::before)?;
    let mut requests = line.auth_requests();
    let reply: CMsgGCStorePurchaseInitResponse =
        ask(line, order.game, PURCHASE_INIT, &init, "下单回应").await.map_err(BuyError::before)?;
    if reply.result() != OK as i32 {
        let costs: Vec<String> = init.line_items.iter().map(|item| item.cost_in_local_currency().to_string()).collect();
        let currency = init.currency.map_or("省略".to_owned(), |id| id.to_string());
        let detail = format!("country={} currency={currency} cost={}", order.country, costs.join("/"));
        return Err(BuyError::before(format!("GC 不接受订单 result={}（{detail}）", reply.result())));
    }
    let transaction = reply.txn_id();
    if transaction == 0 {
        return Err(BuyError::before("GC 没给交易编号"));
    }

    // 只同意对得上这笔订单的扣款
    let wanted = |request: AuthRequest| {
        let same = request.order_id == transaction && [0, order.game.app_id()].contains(&request.app_id);
        (same && request.trans_id != 0).then_some(request.trans_id)
    };
    let trans_id = wait_for(&mut requests, " Steam 的扣款请求", wanted).await.map_err(BuyError::before)?;
    let mut wallets = line.wallets();
    let result = line.authorize(trans_id).await.map_err(|error| BuyError::after(format!("同意扣款没成功：{error}")))?;
    if result != OK {
        return Err(BuyError::before(format!("Steam 没有扣款 result={result}")));
    }

    let mut finalize = CMsgGCStorePurchaseFinalize::new();
    finalize.set_txn_id(transaction);
    let kinds = if order.game == Game::Cs2 { FINALIZE_CS2 } else { FINALIZE_TF2 };
    let reply: CMsgGCStorePurchaseFinalizeResponse =
        ask(line, order.game, kinds, &finalize, "成交回应").await.map_err(BuyError::after)?;
    if reply.result() != OK {
        return Err(BuyError::after(format!("GC 没有完成交易 result={}", reply.result())));
    }
    let wallet = timeout(WALLET_TIMEOUT, wallets.next()).await.ok().flatten();
    Ok(Bought { transaction, items: reply.item_ids, wallet })
}

/// 件数太多的拆成几笔,每笔不超过 [`MAX_UNITS_PER_ORDER`] 件。
pub fn split(lines: &[OrderLine]) -> Vec<Vec<OrderLine>> {
    let mut orders: Vec<Vec<OrderLine>> = Vec::new();
    let mut room = 0;
    for line in lines {
        let mut left = line.quantity;
        while left > 0 {
            if room == 0 {
                orders.push(Vec::new());
                room = MAX_UNITS_PER_ORDER;
            }
            let quantity = left.min(room);
            if let Some(order) = orders.last_mut() {
                order.push(OrderLine { quantity, ..line.clone() });
            }
            left -= quantity;
            room -= quantity;
        }
    }
    orders
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Mutex;

    use futures_util::stream;
    use serde_json::Value;
    use steam_vent::{NetMessageHeader, RawNetMessage};
    use steam_vent_proto::enums_clientserver::EMsg;
    use steam_vent_proto::steammessages_clientserver_2::CMsgGCClient;
    use tokio::sync::broadcast;
    use tokio::sync::broadcast::error::RecvError;

    use super::*;
    use crate::cs2;
    use crate::gc::{self, ToGc};
    use crate::session::{AuthRequestMessage, Authorize, games_played, gc_header};
    use crate::transport::fix_header;

    type Answer = Box<dyn Fn(&Fake, u32, &[u8]) + Send + Sync>;

    /// 假线路:发什么都记下来,由 `answer` 决定回什么。
    pub struct Fake {
        pub sent: Mutex<Vec<(u32, Vec<u8>)>>,
        jobs: Mutex<Vec<u64>>,
        pub authorized: Mutex<Vec<u64>>,
        pub authorize_result: Result<u32, String>,
        packets: broadcast::Sender<GcPacket>,
        requests: broadcast::Sender<AuthRequest>,
        wallets: broadcast::Sender<Wallet>,
        answer: Answer,
    }

    impl Fake {
        pub fn new(answer: impl Fn(&Self, u32, &[u8]) + Send + Sync + 'static) -> Self {
            Self {
                sent: Mutex::default(),
                jobs: Mutex::default(),
                authorized: Mutex::default(),
                authorize_result: Ok(1),
                packets: broadcast::channel(16).0,
                requests: broadcast::channel(16).0,
                wallets: broadcast::channel(16).0,
                answer: Box::new(answer),
            }
        }

        pub fn reply(&self, app_id: u32, msg_type: u32, message: &impl Message) {
            self.push(app_id, msg_type, message.write_to_bytes().unwrap());
        }

        pub fn push(&self, app_id: u32, msg_type: u32, body: Vec<u8>) {
            let _ = self.packets.send(GcPacket { app_id, msg_type, job_target: 0, body });
        }

        fn kinds(&self) -> Vec<u32> {
            self.sent.lock().unwrap().iter().map(|(kind, _)| *kind).collect()
        }
    }

    fn follow<T: Clone + Send + 'static>(sender: &broadcast::Sender<T>) -> BoxStream<'static, T> {
        stream::unfold(sender.subscribe(), |mut receiver| async move {
            loop {
                match receiver.recv().await {
                    Ok(one) => return Some((one, receiver)),
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return None,
                }
            }
        })
        .boxed()
    }

    impl Line for Fake {
        async fn send(&self, _game: Game, kind: u32, job: u64, body: Vec<u8>) -> Result<(), String> {
            self.jobs.lock().unwrap().push(job);
            self.sent.lock().unwrap().push((kind, body.clone()));
            (self.answer)(self, kind, &body);
            Ok(())
        }

        fn packets(&self) -> BoxStream<'static, GcPacket> {
            follow(&self.packets)
        }

        fn auth_requests(&self) -> BoxStream<'static, AuthRequest> {
            follow(&self.requests)
        }

        async fn authorize(&self, trans_id: u64) -> Result<u32, String> {
            self.authorized.lock().unwrap().push(trans_id);
            self.authorize_result.clone()
        }

        fn wallets(&self) -> BoxStream<'static, Wallet> {
            follow(&self.wallets)
        }
    }

    fn line(def_index: u32, quantity: u32, price: i64) -> OrderLine {
        OrderLine { def_index, quantity, price }
    }

    fn order(game: Game, currency: &str, lines: Vec<OrderLine>) -> Order {
        Order { game, country: "CN".into(), currency: currency.into(), lines }
    }

    /// 一切正常的商店;扣款请求的订单编号由参数定。
    fn shop(game: Game, asked_order: u64) -> Fake {
        Fake::new(move |fake, kind, _| match kind {
            2510 => {
                let mut reply = CMsgGCStorePurchaseInitResponse::new();
                reply.set_result(1);
                reply.set_txn_id(77);
                // 扣款请求可能比回应先到
                let stranger = AuthRequest { app_id: game.app_id(), order_id: 5, trans_id: 1 };
                let _ = fake.requests.send(stranger);
                let _ = fake.requests.send(AuthRequest { app_id: 0, order_id: asked_order, trans_id: 900 });
                fake.reply(game.app_id(), 2511, &reply);
            }
            2504 | 2512 => {
                let mut reply = CMsgGCStorePurchaseFinalizeResponse::new();
                reply.set_result(1);
                reply.item_ids = vec![1, 2];
                // 另一个游戏的消息不算
                fake.push(1, kind + 1, vec![8, 9]);
                fake.reply(game.app_id(), kind + 1, &reply);
                let _ = fake.wallets.send(Wallet { has_wallet: true, cents: 123, currency: 23 });
            }
            _ => {}
        })
    }

    #[test]
    fn currency_numbers_are_the_store_ones() {
        for (iso, id) in [("GBP", 1), ("EUR", 2), ("CHF", 24), ("CNY", 25), ("UYU", 40), ("BYN", 42)] {
            assert_eq!(store_currency(iso), Some(id), "{iso}");
        }
        assert_eq!((store_currency(""), store_currency("CZK")), (None, None));
    }

    #[test]
    fn init_follows_the_rules() {
        let init = order(Game::Cs2, "CHF", vec![line(1200, 3, 155)]).init().unwrap();
        assert_eq!((init.currency, init.language(), init.country()), (Some(24), 6, "CN"));
        let item = &init.line_items[0];
        assert_eq!((item.item_def_id(), item.quantity(), item.cost_in_local_currency()), (1200, 3, 465));
        assert_eq!(item.purchase_type, None);
        assert_eq!(order(Game::Tf2, "USD", vec![line(5021, 1, 249)]).init().unwrap().currency, None);
        assert!(order(Game::Cs2, "CZK", vec![line(1, 1, 1)]).init().is_err());
        assert!(order(Game::Cs2, "USD", vec![line(1, 1, 0)]).init().is_err());
        assert!(order(Game::Cs2, "USD", vec![line(1, 20, i64::from(u32::MAX))]).init().is_err());
    }

    #[tokio::test]
    async fn buying_authorizes_only_its_own_order() {
        for (game, finalize) in [(Game::Cs2, 2504), (Game::Tf2, 2512)] {
            let fake = shop(game, 77);
            let bought = buy(&fake, &order(game, "CNY", vec![line(1, 1, 100)])).await.unwrap();
            assert_eq!((bought.transaction, bought.items.len(), bought.wallet.unwrap().cents), (77, 2, 123));
            assert_eq!(fake.kinds(), [2510, finalize]);
            assert_eq!(*fake.authorized.lock().unwrap(), [900]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn unknown_payments_are_never_authorized() {
        let fake = shop(Game::Cs2, 78);
        let error = buy(&fake, &order(Game::Cs2, "CNY", vec![line(1, 1, 100)])).await.unwrap_err();
        assert!(!error.maybe_paid && error.text.contains("扣款请求"), "{error:?}");
        assert!(fake.authorized.lock().unwrap().is_empty());
        assert_eq!(fake.kinds(), [2510]);
    }

    #[tokio::test(start_paused = true)]
    async fn failures_say_whether_money_may_be_gone() {
        let one = order(Game::Cs2, "CNY", vec![line(1, 1, 100)]);
        let refused = Fake::new(|fake, _, _| {
            let mut reply = CMsgGCStorePurchaseInitResponse::new();
            reply.set_result(8);
            fake.reply(730, 2511, &reply);
        });
        let error = buy(&refused, &one).await.unwrap_err();
        assert!(!error.maybe_paid && error.text.contains("result=8（country=CN currency=25 cost=100）"), "{error:?}");

        let mut fake = shop(Game::Cs2, 77);
        fake.authorize_result = Ok(2);
        assert!(!buy(&fake, &one).await.unwrap_err().maybe_paid);
        fake.authorize_result = Err("超时".into());
        assert!(buy(&fake, &one).await.unwrap_err().maybe_paid);
        assert_eq!(fake.kinds(), [2510, 2510], "没同意扣款就不能去成交");

        // 扣款后没等到成交回应
        let inner = shop(Game::Cs2, 77);
        let silent = Fake::new(move |fake, kind, body| {
            if kind == 2510 {
                (inner.answer)(fake, kind, body);
            }
        });
        assert!(buy(&silent, &one).await.unwrap_err().maybe_paid);
        assert_eq!(silent.kinds(), [2510, 2504], "不能重试");
    }

    #[test]
    fn auth_requests_are_read() {
        let mut body = b"\x01\0MessageObject\0\x07orderid\0".to_vec();
        body.extend(77_u64.to_le_bytes());
        body.extend(b"\x01transid\x00900\0\x02AppID\0");
        body.extend(730_i32.to_le_bytes());
        body.extend([8, 8]);
        let request = AuthRequest { app_id: 730, order_id: 77, trans_id: 900 };
        assert_eq!(AuthRequest::parse(&body), Ok(request));
        assert!(AuthRequest::parse(&[]).is_err());
    }

    /// 网页版在同样的输入下发出的东西(data/test/record-web-requests.mjs 录的)。
    fn web() -> Value {
        serde_json::from_str(include_str!("../../data/test/web-requests.json")).unwrap()
    }

    fn frames(web: &Value) -> Vec<Vec<u8>> {
        web["frames"].as_array().unwrap().iter().map(bytes).collect()
    }

    fn bytes(hex: &Value) -> Vec<u8> {
        let hex = hex.as_str().unwrap();
        (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap()).collect()
    }

    /// 录的时候用的假账号
    fn account() -> NetMessageHeader {
        let steam_id = 76_561_197_960_265_729_u64.try_into().unwrap();
        NetMessageHeader { session_id: 4242, steam_id, ..NetMessageHeader::default() }
    }

    /// 线路上的一帧对不对得上网页版的。请求编号只看有没有,其余一个字节都不能差。
    fn same_frame(web: &[u8], game: Game, kind: u32, job: u64, body: &[u8]) {
        let web = RawNetMessage::read(web.to_vec()).unwrap();
        let web_message = CMsgGCClient::parse_from_bytes(&web.data).unwrap();
        let web_job = web_message.payload()[9..17].try_into().map(u64::from_le_bytes).unwrap();
        assert_eq!(job == gc::JOB_NONE, web_job == gc::JOB_NONE, "{kind}");

        let header = gc_header(account(), game);
        let message = ToGc(gc::encode(game.app_id(), kind, web_job, body).unwrap());
        let ours = RawNetMessage::from_message(header, message).unwrap().into_bytes();
        let ours = RawNetMessage::read(ours).unwrap();
        assert_eq!(ours.data, web.data, "{kind}");
        assert_eq!((ours.kind, ours.is_protobuf), (web.kind, web.is_protobuf));
        assert_eq!(format!("{:?}", ours.header), format!("{:?}", web.header));
    }

    fn game_of(web: &Value) -> Game {
        if web["game"] == "cs2" { Game::Cs2 } else { Game::Tf2 }
    }

    #[tokio::test]
    async fn purchases_are_sent_like_the_web_version() {
        const TRANS: u64 = 18_446_744_073_709_551_000;
        let web = web();
        for name in ["cs2_usd", "cs2_chf", "cs2_uyu", "tf2_cny", "tf2_usd", "tf2_uyu"] {
            let case = &web["gc"][name];
            let game = game_of(case);
            let asked = RawNetMessage::read(bytes(&web["incoming"][name])).unwrap();
            let asked = asked.into_message::<AuthRequestMessage>().unwrap().0;
            assert_eq!(asked, AuthRequest { app_id: game.app_id(), order_id: 77, trans_id: TRANS }, "{name}");

            let inner = shop(game, 77);
            let fake = Fake::new(move |fake, kind, body| match kind {
                2500 => fake.reply(game.app_id(), 2501, &CMsgStoreGetUserDataResponse::new()),
                2510 => {
                    let _ = fake.requests.send(asked.clone());
                    let mut reply = CMsgGCStorePurchaseInitResponse::new();
                    reply.set_result(1);
                    reply.set_txn_id(77);
                    fake.reply(game.app_id(), 2511, &reply);
                }
                _ => (inner.answer)(fake, kind, body),
            });
            let number = |value: &Value| value.as_u64().unwrap() as u32;
            let items = case["items"].as_array().unwrap().iter();
            let order = Order {
                game,
                country: case["country"].as_str().unwrap().into(),
                currency: case["iso"].as_str().unwrap().into(),
                lines: items.map(|item| line(number(&item[0]), number(&item[1]), number(&item[2]).into())).collect(),
            };
            store_data(&fake, game).await.unwrap();
            buy(&fake, &order).await.unwrap();

            // 查目录、下单、同意扣款、成交
            let frames = frames(case);
            assert_eq!(frames.len(), 4);
            let (sent, jobs) = (fake.sent.lock().unwrap(), fake.jobs.lock().unwrap());
            assert_eq!(sent.len(), 3);
            for (((kind, body), job), frame) in sent.iter().zip(jobs.iter()).zip([&frames[0], &frames[1], &frames[3]]) {
                same_frame(frame, game, *kind, *job, body);
            }

            assert_eq!(*fake.authorized.lock().unwrap(), [TRANS]);
            let header = account();
            let mut ours = RawNetMessage::from_message(header, Authorize { trans_id: TRANS }).unwrap().into_bytes();
            fix_header(&mut ours);
            // 请求编号由连接分配,网页版这里是 1
            ours[15..23].copy_from_slice(&1_u64.to_le_bytes());
            assert_eq!(ours.as_ref(), frames[2], "{name}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn other_messages_are_sent_like_the_web_version() {
        let frames = frames(&web()["gc"]["other"]);
        let fake = Fake::new(|_, _, _| {});
        let item = 123_456_789_012;
        let tokens = major::Tokens { balance: Some(0), unused: [(item, 100)].into() };
        major::activate(&fake, tokens, item).await.unwrap();
        major::sticker_prices(&fake).await.unwrap_err();
        let (sent, jobs) = (fake.sent.lock().unwrap(), fake.jobs.lock().unwrap());
        for (((kind, body), job), frame) in sent.iter().zip(jobs.iter()).zip(&frames[..3]) {
            same_frame(frame, Game::Cs2, *kind, *job, body);
        }
        assert_eq!(sent.len(), 3);

        let playing = RawNetMessage::read(frames[3].clone()).unwrap();
        assert_eq!(playing.kind, EMsg::k_EMsgClientGamesPlayedWithDataBlob);
        assert_eq!(games_played(Some(Game::Tf2)).write_to_bytes().unwrap(), playing.data);
        same_frame(&frames[4], Game::Tf2, cs2::HELLO, gc::JOB_NONE, &[]);
        same_frame(&frames[5], Game::Cs2, cs2::HELLO, gc::JOB_NONE, &cs2::hello().unwrap());
    }

    #[test]
    fn big_orders_are_split() {
        let orders = split(&[line(1, 15, 5), line(2, 30, 7), line(3, 1, 9)]);
        let units: Vec<Vec<(u32, u32)>> =
            orders.iter().map(|order| order.iter().map(|line| (line.def_index, line.quantity)).collect()).collect();
        assert_eq!(units, [vec![(1, 15), (2, 5)], vec![(2, 20)], vec![(2, 5), (3, 1)]]);
        assert!(split(&[line(1, 0, 5)]).is_empty());
    }

    #[tokio::test]
    async fn store_data_reads_the_reply() {
        let fake = Fake::new(|fake, kind, body| {
            let request = CMsgStoreGetUserData::parse_from_bytes(body).unwrap();
            assert_eq!((kind, request.price_sheet_version, request.currency), (2500, Some(0), None));
            let mut reply = CMsgStoreGetUserDataResponse::new();
            reply.set_currency_deprecated(24);
            reply.set_country_deprecated("CH".into());
            reply.set_price_sheet(vec![0, 8]);
            fake.reply(730, 2501, &reply);
        });
        let data = store_data(&fake, Game::Cs2).await.unwrap();
        assert_eq!((data.country.as_str(), data.currency, data.sheet), ("CH", "CHF", vec![0, 8]));
    }
}
