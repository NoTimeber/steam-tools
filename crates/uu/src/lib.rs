//! 悠悠有品的接口:待发货订单、报价、CS2 上架和改价、短信登录。
//!
//! 没有公开文档,请求照网页版(安卓 App 抓包)。会改东西的请求只发一次,不自动重发。

mod crypt;
pub mod login;
pub mod pricing;

use std::io::Read;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::{Method, RequestBuilder};
use serde_json::{Value, json};
use steam::web;

use crypt::Crypt;

const CS2: u32 = 730;
const CS2_HOST: &str = "https://api.youpin898.com";
const TF2_HOST: &str = "https://g3-api.youpin898.com";
const APP_VERSION: &str = "5.45.4";
const USER_AGENT: &str = "Android/9 official com.uu898.uuhavequality/5.45.4 okhttp/4.9.3";
const LOGIN_EXPIRED: i64 = 84101;
/// 要先在 App 里手动确认一次「交易撤回须知」
const NEED_NOTICE: i64 = 7_000_002;
/// 「待您确认报价」
const WAIT_CONFIRM: i64 = 1103;
/// 报价已发出
const OFFER_SENT: i64 = 3;
const UK_KEPT: Duration = Duration::from_secs(30);
const SELL_BATCH: usize = 50;
const REPRICE_BATCH: usize = 500;
const LIST_PAGE: usize = 100;
const LIST_PAGES: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UuError {
    #[error("悠悠登录已失效，请重新获取 Token")]
    LoginExpired,
    #[error("{0}")]
    Failed(String),
}

fn failed(text: impl Into<String>) -> UuError {
    UuError::Failed(text.into())
}

type Result<T, E = UuError> = std::result::Result<T, E>;

/// token 里写着的身份(不验签)。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Identity {
    pub user_id: String,
    pub nickname: String,
    /// 到期时间,秒
    pub expires: Option<i64>,
}

impl Identity {
    /// 解不出用户编号就是 `None`。
    pub fn of(token: &str) -> Option<Self> {
        let part = token.trim().split('.').nth(1)?.trim_end_matches('=').replace('+', "-").replace('/', "_");
        let json: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).ok()?).ok()?;
        let user_id = text(&json["Id"]);
        (!user_id.is_empty()).then(|| Self {
            user_id,
            nickname: text(&json["Name"]),
            expires: json["exp"].as_f64().map(|at| at as i64),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Order {
    pub number: String,
    pub item: String,
    /// 子状态的名字
    pub state: String,
    state_code: i64,
}

impl Order {
    #[must_use]
    pub fn new(number: &str, item: &str, state_code: i64, state: &str) -> Self {
        Self { number: number.into(), item: item.into(), state: state.into(), state_code }
    }

    /// 要卖家先发出 Steam 报价。
    pub fn needs_offer(&self) -> bool {
        self.state.contains("发送报价") && !self.state.contains("确认")
    }

    /// 报价已经发出,等卖家确认。
    pub fn needs_confirm(&self) -> bool {
        self.state_code == WAIT_CONFIRM
    }
}

/// 订单里和 Steam 报价有关的部分。没有的是空的。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Detail {
    pub offer_id: String,
    pub buyer: String,
    pub asset_id: String,
}

/// 库存里能上架的一件。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stock {
    pub asset_id: String,
    pub template: String,
    pub name: String,
    pub wear: Option<f64>,
}

/// 正在卖的一件。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OnSale {
    pub id: String,
    pub template: String,
    pub name: String,
    pub wear: Option<f64>,
    /// 分
    pub price: Option<i64>,
}

/// 批量上架、改价的结果。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    pub done: u32,
    pub failed: u32,
}

/// 用一个 token 访问一个游戏的接口。
pub struct Client {
    http: reqwest::Client,
    token: String,
    user_id: String,
    app: u32,
    /// 这个客户端的设备编号
    device: String,
    /// 测试时换成本机
    base: Option<String>,
    uk: Mutex<Option<(String, Instant)>>,
}

/// 校验参数怎么带。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Uk {
    Random,
    None,
    /// 先向悠悠换一个真的,只有查市场价要
    Real,
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_str()?.trim().parse().ok()).filter(|value| value.is_finite())
}

fn cents(value: &Value) -> Option<i64> {
    number(value).map(|yuan| (yuan * 100.0).round() as i64).filter(|cents| *cents > 0)
}

fn yuan(cents: i64) -> f64 {
    cents as f64 / 100.0
}

/// 编号在请求里是数字还是文字要和原来一样。
fn id_value(id: &str) -> Value {
    id.parse::<u64>().map_or_else(|_| id.into(), Value::from)
}

/// 两个网关的字段一个小写一个大写。
fn field<'v>(json: &'v Value, lower: &str, upper: &str) -> &'v Value {
    if json[lower].is_null() { &json[upper] } else { &json[lower] }
}

fn code(json: &Value) -> Option<i64> {
    number(field(json, "code", "Code")).map(|code| code as i64)
}

fn message(json: &Value) -> String {
    match text(field(json, "msg", "Msg")) {
        text if text.is_empty() => {
            format!("没说原因（{}）", code(json).map_or("没有代码".into(), |code| code.to_string()))
        }
        text => text,
    }
}

/// 不是成功就报错。
fn checked(json: Value, what: &str) -> Result<Value> {
    if code(&json) == Some(0) { Ok(json) } else { Err(failed(format!("{what}：{}", message(&json)))) }
}

/// 上架、改价专用:要先去 App 里确认须知时说清楚。
fn checked_sale(json: Value, what: &str) -> Result<Value> {
    let notice = &json["errorData"];
    if code(&json) == Some(NEED_NOTICE) || !notice["sceneCode"].is_null() {
        let name = [text(&notice["sceneName"]), text(&notice["sceneTitle"])].into_iter().find(|name| !name.is_empty());
        let name = name.unwrap_or_else(|| "交易合规确认".to_owned());
        return Err(failed(format!(
            "要先在悠悠有品 App 里手动上架一次，确认「{name}」（只用做一次），之后才能自动上架和改价"
        )));
    }
    checked(json, what)
}

const LETTERS: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

pub(crate) fn random(length: usize) -> String {
    let mut bytes = vec![0; length];
    getrandom::fill(&mut bytes).expect("系统随机数");
    bytes.iter().map(|byte| char::from(LETTERS[usize::from(*byte) % LETTERS.len()])).collect()
}

/// 发请求、读回 JSON。
pub(crate) async fn send(request: RequestBuilder) -> Result<Value> {
    let offline = |error: reqwest::Error| failed(format!("连不上悠悠有品：{}", web::explain(&error)));
    let reply = request.send().await.map_err(offline)?;
    let status = reply.status();
    let mut bytes = reply.bytes().await.map_err(offline)?.to_vec();
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut plain = Vec::new();
        if flate2::read::GzDecoder::new(&bytes[..]).read_to_end(&mut plain).is_ok() {
            bytes = plain;
        }
    }
    let body = String::from_utf8_lossy(&bytes);
    let json: Value = serde_json::from_str(&body).map_err(|_| {
        let start: String = body.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
        failed(format!("悠悠有品返回的内容看不懂（HTTP {} {start}）", status.as_u16()))
    })?;
    if code(&json) == Some(LOGIN_EXPIRED) {
        return Err(UuError::LoginExpired);
    }
    Ok(json)
}

pub(crate) fn http() -> Result<reqwest::Client> {
    web::client(None).map_err(|error| failed(web::explain(&error)))
}

/// 向悠悠换一个真的校验参数;换不到是 `None`。
pub(crate) async fn real_uk(http: &reqwest::Client, base: &str) -> Option<String> {
    let crypt = Crypt::new(random(16).into_bytes().try_into().ok()?);
    let mut id = [0_u8; 16];
    getrandom::fill(&mut id).ok()?;
    (id[6], id[8]) = (id[6] & 0x0f | 0x40, id[8] & 0x3f | 0x80);
    let hex: String = id.iter().map(|byte| format!("{byte:02x}")).collect();
    let uuid = [&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-");
    let body = json!({
        "encryptedData": crypt.encrypt(&json!({"iud": uuid}).to_string()),
        "encryptedAesKey": crypt.sealed_key()?,
    });
    let reply = http.post(format!("{base}/api/deviceW2")).json(&body).send().await.ok()?;
    let plain = crypt.decrypt(&reply.error_for_status().ok()?.text().await.ok()?)?;
    let json: Value = serde_json::from_str(&plain).ok()?;
    Some(text(&json["u"])).filter(|uk| !uk.is_empty())
}

impl Client {
    pub fn new(token: &str, app: u32) -> Result<Self> {
        let identity = Identity::of(token).ok_or_else(|| failed("Token 不对，读不出里面的悠悠账号"))?;
        Ok(Self {
            http: http()?,
            token: token.trim().to_owned(),
            user_id: identity.user_id,
            app,
            device: random(24),
            base: None,
            uk: Mutex::default(),
        })
    }

    fn base(&self, app: u32) -> &str {
        self.base.as_deref().unwrap_or(if app == CS2 { CS2_HOST } else { TF2_HOST })
    }

    /// 用这个游戏的网关。
    async fn trade(&self, method: Method, path: &str, mut body: Value) -> Result<Value> {
        body["Sessionid"] = self.device.as_str().into();
        self.call(self.base(self.app), method, path, body, Uk::Random).await
    }

    async fn call(&self, base: &str, method: Method, path: &str, body: Value, uk: Uk) -> Result<Value> {
        let tag = random(32).to_uppercase();
        let info = json!({
            "deviceType": "Node", "systemName ": "Android", "hasSteamApp": 0,
            "deviceId": self.device, "requestTag": tag, "systemVersion": "9",
        });
        let mut request = self
            .http
            .request(method, format!("{base}{path}"))
            .json(&body)
            .header("authorization", format!("Bearer {}", self.token))
            .header("gameid", self.app.to_string())
            .header("apptype", "7")
            .header("platform", if uk == Uk::Real { "pc" } else { "android" })
            .header("devicetype", "1")
            .header("devicebrand", "xiaomi")
            .header("package-type", "uuyp")
            .header("app-version", APP_VERSION)
            .header("user-agent", USER_AGENT)
            .header("currenttheme", "Light")
            .header("deviceid", &self.device)
            .header("devicetoken", &self.device)
            .header("requesttag", tag)
            .header("deviceuk", random(65))
            .header("device-info", info.to_string());
        request = match uk {
            Uk::Random => request.header("uk", random(65)),
            Uk::None => request,
            Uk::Real => request.header("uk", self.uk().await),
        };
        send(request).await
    }

    /// 换来的参数用半分钟;换不到就用随机的试试。
    async fn uk(&self) -> String {
        let known = self.uk.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some((uk, _)) = known.filter(|(_, at)| at.elapsed() < UK_KEPT) {
            return uk;
        }
        let Some(uk) = real_uk(&self.http, self.base(CS2)).await else { return random(65) };
        *self.uk.lock().unwrap_or_else(PoisonError::into_inner) = Some((uk.clone(), Instant::now()));
        uk
    }

    /// 待发货的订单。也用来看 token 能不能用。
    pub async fn orders(&self) -> Result<Vec<Order>> {
        let path = "/api/youpin/bff/trade/sell/page/v1/waitDeliver/waitDeliverList";
        let json = self.trade(Method::POST, path, json!({"gameId": self.app, "pageIndex": 1, "pageSize": 100})).await?;
        let json = checked(json, "待发货订单没读到")?;
        let list = json["data"]["waitDeliverList"].as_array().map(Vec::as_slice).unwrap_or_default();
        let orders = list.iter().map(|one| {
            let (order, goods) = (&one["orderInfoVO"], &one["commodityInfoVO"]);
            let names = [text(&goods["commodityName"]), text(&goods["commodityHashName"])];
            Order {
                number: text(&order["orderNo"]),
                item: names.into_iter().find(|name| !name.is_empty()).unwrap_or_default(),
                state: text(&order["orderSubStatusName"]),
                state_code: number(&order["orderSubStatus"]).unwrap_or(0.0) as i64,
            }
        });
        Ok(orders.filter(|order| !order.number.is_empty()).collect())
    }

    pub async fn detail(&self, order: &str) -> Result<Detail> {
        let path = "/api/youpin/bff/trade/v1/order/query/detail";
        let body = json!({"orderNo": order, "userId": id_value(&self.user_id)});
        let json = checked(self.trade(Method::POST, path, body).await?, "订单详情没读到")?;
        let (data, goods) = (&json["data"], &json["data"]["commodity"]);
        let id = |value: &Value| Some(text(value)).filter(|id| !id.is_empty() && id != "0").unwrap_or_default();
        Ok(Detail {
            offer_id: id(&data["tradeOfferId"]),
            buyer: id(&data["buyer"]["steamId"]),
            // 接口里这个字段有时拼错
            asset_id: Some(id(&goods["assetId"])).filter(|id| !id.is_empty()).unwrap_or_else(|| id(&goods["assertId"])),
        })
    }

    /// 让悠悠发出 Steam 报价。
    pub async fn send_offer(&self, order: &str) -> Result<()> {
        let path = "/api/youpin/bff/trade/v1/order/sell/delivery/send-offer";
        checked(self.trade(Method::PUT, path, json!({"orderNo": order})).await?, "报价没发出").map(drop)
    }

    /// 报价发出去了没有。
    pub async fn offer_sent(&self, order: &str) -> Result<bool> {
        let path = "/api/youpin/bff/trade/v1/order/sell/delivery/get-offer-status";
        let json = checked(self.trade(Method::POST, path, json!({"orderNo": order})).await?, "报价状态没查到")?;
        Ok(number(&json["data"]["status"]) == Some(OFFER_SENT as f64))
    }

    /// 在悠悠这边确认报价;之后还要在 Steam 上接受。
    pub async fn confirm_offer(&self, order: &str, offer_id: &str) -> Result<()> {
        let path = "/api/youpin/bff/trade/v1/order/sell/delivery/confirmOffer";
        let body = json!({"confirmOrder": {"orderNo": order, "tradeOfferId": id_value(offer_id)}});
        let json = checked(self.trade(Method::POST, path, body).await?, "悠悠没接受确认")?;
        if json["data"]["success"].as_bool() == Some(true) { Ok(()) } else { Err(failed("悠悠没说确认成功")) }
    }

    /// 这个悠悠账号绑定的 Steam 账号(SteamID64);没绑是空的。
    pub async fn linked_steam_id(&self) -> Result<String> {
        let path = "/api/youpin/bff/steam/cookie/pull";
        let body = json!({"sceneCode": "1001", "Sessionid": self.device});
        let json = self.call(self.base(CS2), Method::POST, path, body, Uk::Random).await?;
        let json = checked(json, "绑定的 Steam 账号没查到")?;
        let steam: Value =
            json["data"]["steamCookie"].as_str().and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default();
        Ok(text(&steam["steamId"]))
    }

    /// CS2 库存里可交易、还没上架的皮肤。
    pub async fn stock(&self) -> Result<Vec<Stock>> {
        let path = "/api/commodity/Inventory/GetUserInventoryDataListV3";
        let body = json!({
            "pageIndex": 1, "pageSize": 1000, "AppType": 4, "IsMerge": 0, "Sessionid": self.device,
            "IsRefresh": true, "RefreshType": 2,
        });
        let json = checked(self.call(self.base(CS2), Method::POST, path, body, Uk::None).await?, "悠悠库存没读到")?;
        let list = field(&json, "Data", "data")["ItemsInfos"].as_array().map(Vec::as_slice).unwrap_or_default();
        let free = list.iter().filter(|item| {
            item["AssetInfo"].is_object() && item["Tradable"] == true && number(&item["AssetStatus"]) == Some(0.0)
        });
        let stock = free.map(|item| Stock {
            asset_id: text(&item["SteamAssetId"]),
            template: text(&item["TemplateInfo"]["Id"]),
            name: text(&item["TemplateInfo"]["CommodityName"]),
            wear: number(&item["AssetInfo"]["Abrade"]),
        });
        Ok(stock
            .filter(|item| ![&item.asset_id, &item.template, &item.name].iter().any(|text| text.is_empty()))
            .collect())
    }

    /// 市场上某个模板、某段磨损的在售价(分)。
    pub async fn market_prices(&self, template: &str, (from, to): (f64, f64)) -> Result<Vec<i64>> {
        let path = "/api/homepage/pc/goods/market/queryOnSaleCommodityList";
        let body = json!({
            "pageIndex": 1, "pageSize": 20, "templateId": template,
            "minAbrade": from.to_string(), "maxAbrade": to.to_string(),
        });
        let json = checked(self.call(self.base(CS2), Method::POST, path, body, Uk::Real).await?, "市场价没查到")?;
        let list = field(&json, "Data", "data").as_array().map(Vec::as_slice).unwrap_or_default();
        Ok(list.iter().filter_map(|sale| cents(&sale["price"])).collect())
    }

    /// 上架(只卖不租):(物品编号, 分)。
    pub async fn sell(&self, items: &[(String, i64)]) -> Result<Tally> {
        let mut tally = Tally::default();
        for batch in items.chunks(SELL_BATCH) {
            let list: Vec<Value> = batch
                .iter()
                .map(|(id, price)| {
                    json!({"AssetId": id_value(id), "IsCanLease": false, "IsCanSold": true, "Price": yuan(*price), "Remark": ""})
                })
                .collect();
            let body = json!({"GameId": CS2, "ItemInfos": list, "Sessionid": self.device});
            let path = "/api/commodity/Inventory/SellInventoryWithLeaseV2";
            let json = self.call(self.base(CS2), Method::POST, path, body, Uk::None).await?;
            let json = checked_sale(json, "上架失败")?;
            for one in field(&json, "Data", "data").as_array().into_iter().flatten() {
                if number(&one["Status"]) == Some(1.0) {
                    tally.done += 1;
                } else {
                    tally.failed += 1;
                }
            }
        }
        Ok(tally)
    }

    /// 改在售的价:(在售编号, 分)。
    pub async fn reprice(&self, items: &[(String, i64)]) -> Result<Tally> {
        let mut tally = Tally::default();
        for batch in items.chunks(REPRICE_BATCH) {
            let list: Vec<Value> = batch
                .iter()
                .map(|(id, price)| {
                    json!({"CommodityId": id_value(id), "IsCanLease": false, "IsCanSold": true, "Price": yuan(*price), "Remark": ""})
                })
                .collect();
            let body = json!({"Commoditys": list, "Sessionid": self.device});
            let path = "/api/commodity/Commodity/PriceChangeWithLeaseV2";
            let json = checked_sale(self.call(self.base(CS2), Method::PUT, path, body, Uk::None).await?, "改价失败")?;
            let data = field(&json, "Data", "data");
            let each = data["Commoditys"].as_array();
            let good = each
                .map_or(batch.len(), |each| each.iter().filter(|one| number(&one["IsSuccess"]) == Some(1.0)).count());
            let all = each.map_or(batch.len(), Vec::len);
            // 有汇总就用汇总的
            let sum = |field: &str| number(&data[field]).map(|count| count as u32);
            tally.done += sum("SuccessCount").unwrap_or(good as u32);
            tally.failed += sum("FailCount").unwrap_or((all - good) as u32);
        }
        Ok(tally)
    }

    /// 正在卖的 CS2 物品。
    pub async fn on_sale(&self) -> Result<Vec<OnSale>> {
        let mut found = Vec::new();
        for page in 1..=LIST_PAGES {
            let path = "/api/youpin/bff/new/commodity/v1/commodity/list/sell";
            let body = json!({"pageIndex": page, "pageSize": LIST_PAGE, "whetherMerge": 0});
            let json =
                checked(self.call(self.base(CS2), Method::POST, path, body, Uk::Random).await?, "在售列表没读到");
            // 后面几页读不到时,先用读到的
            let json = match json {
                Err(_) if page > 1 => break,
                json => json?,
            };
            let list = json["data"]["commodityInfoList"].as_array().map(Vec::as_slice).unwrap_or_default();
            found.extend(list.iter().filter(|one| one.get("steamAssetId").is_some()).map(|one| OnSale {
                id: text(&one["id"]),
                template: text(&one["templateId"]),
                name: text(&one["name"]),
                wear: number(&one["abrade"]),
                price: cents(&one["sellAmount"]),
            }));
            if list.len() < LIST_PAGE {
                break;
            }
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    use super::*;

    pub fn token(json: &Value) -> String {
        format!("h.{}.s", URL_SAFE_NO_PAD.encode(json.to_string()))
    }

    /// 本机假悠悠:按顺序给这些回复,返回收到的请求(头转成小写)。
    pub async fn server(replies: Vec<Value>) -> (String, JoinHandle<Vec<(String, Value)>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let mut seen = Vec::new();
            for reply in replies {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let (head, body) = loop {
                    let mut chunk = [0; 4096];
                    let size = stream.read(&mut chunk).await.unwrap();
                    request.extend_from_slice(&chunk[..size]);
                    let text = String::from_utf8_lossy(&request).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
                    let head = head.to_lowercase();
                    let length = head.lines().find_map(|line| line.strip_prefix("content-length: "));
                    if size == 0 || body.len() >= length.map_or(0, |length| length.trim().parse().unwrap()) {
                        break (head, body.to_owned());
                    }
                };
                let reply = match reply {
                    Value::String(text) => text,
                    json => json.to_string(),
                };
                let reply =
                    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
                stream.write_all(reply.as_bytes()).await.unwrap();
                seen.push((head, serde_json::from_str(&body).unwrap_or_default()));
            }
            seen
        });
        (base, task)
    }

    async fn client(app: u32, replies: Vec<Value>) -> (Client, JoinHandle<Vec<(String, Value)>>) {
        let (base, task) = server(replies).await;
        let mut client = Client::new(&token(&json!({"Id": 12345, "Name": "卖家"})), app).unwrap();
        (client.base, client.device) = (Some(base), "DEV".into());
        client.http = reqwest::Client::builder().no_proxy().build().unwrap();
        (client, task)
    }

    #[test]
    fn token_tells_who_it_is() {
        let identity = Identity::of(&token(&json!({"Id": 12345, "Name": "卖家", "exp": 2_000_000_000}))).unwrap();
        assert_eq!(
            identity,
            Identity { user_id: "12345".into(), nickname: "卖家".into(), expires: Some(2_000_000_000) }
        );
        assert_eq!(Identity::of("garbage"), None);
        assert_eq!(Identity::of(&token(&json!({"Name": "x"}))), None);
    }

    #[tokio::test]
    async fn orders_and_details() {
        let list = json!({"code": 0, "data": {"waitDeliverList": [{
            "orderInfoVO": {"orderNo": "O1", "orderSubStatus": 1103, "orderSubStatusName": "待您确认报价"},
            "commodityInfoVO": {"commodityName": "AK-47 | 红线"},
        }, {
            "orderInfoVO": {"orderNo": 22, "orderSubStatus": "1101", "orderSubStatusName": "待发送报价"},
            "commodityInfoVO": {"commodityHashName": "AWP"},
        }]}});
        let detail = json!({"code": 0, "data": {
            "tradeOfferId": 8_123_456_789_u64, "buyer": {"steamId": "76561198000000001"}, "commodity": {"assertId": 41_234_567_890_123_u64},
        }});
        let empty = json!({"code": 0, "data": {"tradeOfferId": 0}});
        let (client, task) = client(CS2, vec![list, detail, empty]).await;
        let orders = client.orders().await.unwrap();
        assert_eq!(orders[0], Order::new("O1", "AK-47 | 红线", 1103, "待您确认报价"));
        assert_eq!((orders[1].number.as_str(), orders[1].item.as_str()), ("22", "AWP"));
        assert_eq!(
            orders.iter().map(|one| (one.needs_offer(), one.needs_confirm())).collect::<Vec<_>>(),
            [(false, true), (true, false)]
        );
        let expected = Detail {
            offer_id: "8123456789".into(),
            buyer: "76561198000000001".into(),
            asset_id: "41234567890123".into(),
        };
        assert_eq!(client.detail("O1").await, Ok(expected));
        assert_eq!(client.detail("O1").await, Ok(Detail::default()));
        let seen = task.await.unwrap();
        for header in ["gameid: 730", "deviceid: dev", "platform: android", "authorization: bearer h."] {
            assert!(seen[0].0.contains(header), "{header}");
        }
        assert_eq!(seen[0].1, json!({"gameId": 730, "pageIndex": 1, "pageSize": 100, "Sessionid": "DEV"}));
        assert_eq!(seen[1].1, json!({"orderNo": "O1", "userId": 12345, "Sessionid": "DEV"}));
        assert!(!Order::new("1", "", 1, "待确认发送报价").needs_offer());
    }

    #[tokio::test]
    async fn offers_are_sent_and_confirmed() {
        let (client, task) = client(
            440,
            vec![
                json!({"code": 0}),
                json!({"code": 2, "msg": "已发送"}),
                json!({"code": 0, "data": {"status": 3}}),
                json!({"code": 0, "data": {"status": 1}}),
                json!({"code": 0, "data": {"success": true}}),
                json!({"code": 0, "data": {"success": false}}),
                json!({"Code": 84101}),
                json!("<html>bad"),
            ],
        )
        .await;
        assert_eq!(client.send_offer("O1").await, Ok(()));
        assert_eq!(client.send_offer("O1").await, Err(failed("报价没发出：已发送")));
        assert_eq!(client.offer_sent("O1").await, Ok(true));
        assert_eq!(client.offer_sent("O1").await, Ok(false));
        assert_eq!(client.confirm_offer("O1", "555").await, Ok(()));
        assert!(client.confirm_offer("O1", "555").await.is_err());
        assert_eq!(client.orders().await, Err(UuError::LoginExpired));
        assert_eq!(client.orders().await, Err(failed("悠悠有品返回的内容看不懂（HTTP 200 <html>bad）")));
        let seen = task.await.unwrap();
        assert!(seen[0].0.starts_with("put ") && seen[0].0.contains("gameid: 440"));
        assert_eq!(seen[4].1["confirmOrder"], json!({"orderNo": "O1", "tradeOfferId": 555}));
    }

    #[tokio::test]
    async fn selling_and_repricing() {
        let stock = json!({"Code": 0, "Data": {"ItemsInfos": [
            {"SteamAssetId": "9", "Tradable": true, "AssetStatus": 0, "TemplateInfo": {"Id": 7, "CommodityName": "AK"}, "AssetInfo": {"Abrade": "0.16"}},
            {"SteamAssetId": "8", "Tradable": true, "AssetStatus": 1, "TemplateInfo": {"Id": 7, "CommodityName": "AK"}, "AssetInfo": {}},
            {"SteamAssetId": "7", "Tradable": false, "AssetStatus": 0, "TemplateInfo": {"Id": 7, "CommodityName": "AK"}, "AssetInfo": {}},
            {"SteamAssetId": "6", "Tradable": true, "AssetStatus": 0, "TemplateInfo": {"Id": 7, "CommodityName": "箱子"}, "AssetInfo": null},
            {"SteamAssetId": "5", "Tradable": true, "AssetStatus": 0, "TemplateInfo": {"Id": 7, "CommodityName": "AK"}, "AssetInfo": {"Abrade": null}},
        ]}});
        let half = json!({"Code": 0, "Data": [{"Status": 1}, {"Status": 0}]});
        let (client, task) = client(
            CS2,
            vec![
                stock,
                half.clone(),
                half,
                json!({"Code": 7_000_002, "errorData": {"sceneName": "交易撤回须知"}}),
                json!({"Code": 0, "Data": {"Commoditys": [{"IsSuccess": 1}, {"IsSuccess": 0}]}}),
                json!({"Code": 0, "Data": {"Commoditys": [{"IsSuccess": 1}], "SuccessCount": 5, "FailCount": 2}}),
                json!({"Code": 0}),
                json!({"Code": 4, "Msg": "价格过低"}),
            ],
        )
        .await;
        let found = client.stock().await.unwrap();
        assert_eq!(
            found.iter().map(|item| (item.asset_id.as_str(), item.wear)).collect::<Vec<_>>(),
            [("9", Some(0.16)), ("5", None)]
        );
        let items: Vec<_> = (0..60).map(|id| (id.to_string(), 1999)).collect();
        assert_eq!(client.sell(&items).await, Ok(Tally { done: 2, failed: 2 }));
        assert!(client.sell(&items[..1]).await.unwrap_err().to_string().contains("交易撤回须知"));
        for expected in [(1, 1), (5, 2), (2, 0)] {
            assert_eq!(client.reprice(&items[..2]).await, Ok(Tally { done: expected.0, failed: expected.1 }));
        }
        assert_eq!(client.reprice(&items[..2]).await, Err(failed("改价失败：价格过低")));
        let seen = task.await.unwrap();
        assert!(!seen[1].0.contains("\r\nuk: "), "写接口不带 uk");
        assert_eq!(seen[1].1["ItemInfos"].as_array().unwrap().len(), 50);
        assert_eq!(
            seen[1].1["ItemInfos"][3],
            json!({"AssetId": 3, "IsCanLease": false, "IsCanSold": true, "Price": 19.99, "Remark": ""})
        );
    }

    #[tokio::test]
    async fn market_and_own_listings() {
        let sale = |id: usize| json!({"id": id, "templateId": 7, "name": "AK | 红线", "abrade": "0.2", "sellAmount": "12.5", "steamAssetId": "a"});
        let mut full: Vec<Value> = (0..LIST_PAGE).map(sale).collect();
        full[0] = json!({"id": 0});
        let (client, task) = client(
            CS2,
            vec![
                json!("server error"),
                json!({"Code": 0, "Data": [{"price": "12.5"}, {"price": 0}, {"price": 3.333}]}),
                json!({"code": 0, "data": {"commodityInfoList": full}}),
                json!({"code": 0, "data": {"commodityInfoList": [sale(999)]}}),
                json!({"code": 0, "data": {"steamCookie": "{\"steamId\":\"76561198000000001\"}"}}),
                json!({"code": 0, "data": {"steamCookie": "?"}}),
            ],
        )
        .await;
        assert_eq!(client.market_prices("7", (0.15, 1.0)).await, Ok(vec![1250, 333]));
        let found = client.on_sale().await.unwrap();
        assert_eq!((found.len(), found[0].price, found[0].wear), (LIST_PAGE, Some(1250), Some(0.2)));
        assert_eq!(client.linked_steam_id().await.unwrap(), "76561198000000001");
        assert_eq!(client.linked_steam_id().await.unwrap(), "");
        let seen = task.await.unwrap();
        assert!(
            seen[0].0.contains("/api/devicew2") && seen[1].0.contains("platform: pc") && seen[1].0.contains("\r\nuk: ")
        );
        assert_eq!((&seen[1].1["minAbrade"], &seen[1].1["maxAbrade"]), (&json!("0.15"), &json!("1")));
    }
}
