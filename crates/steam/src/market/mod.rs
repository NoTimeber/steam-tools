//! Steam 社区市场:行情、求购、上架、在售和成交记录。用账号自己的网页登录发网页上同样的请求。
//!
//! 这些接口都没有文档,写法照网页版。金额一律是账号钱包币种的分。
//! 会花钱或动物品的请求只发一次,出错也不自动重发:没收到回应时不知道 Steam 有没有收下。

mod deals;
pub mod fees;
pub mod names;
mod quote;
mod trade;

use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde_json::Value;
use url::form_urlencoded::Serializer;

use crate::transport::Proxy;
use crate::web;
pub use deals::{Deal, DealKind, DealPage};
pub use names::Product;
pub use quote::{Level, Point, Quote, Region};
pub use trade::{BuyOrder, Listing, ListingStatus, Placed, Sale, Sold};

pub const CS2: u32 = 730;
pub const TF2: u32 = 440;

const COMMUNITY: &str = "https://steamcommunity.com";
const ICONS: &str = "https://community.steamstatic.com/economy/image/";
/// 行情接口回 429 时等多久再试一次
const QUOTE_RETRY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MarketError {
    #[error("网页登录已失效")]
    NeedLogin,
    #[error("Steam 限流了这个出口 IP 的市场请求（HTTP 429），过一会再试，或给这个账号换个代理")]
    RateLimited,
    #[error("{0}")]
    Failed(String),
}

fn failed(text: impl Into<String>) -> MarketError {
    MarketError::Failed(text.into())
}

/// 用一个账号的网页登录访问市场。
pub struct Market {
    client: Client,
    base: String,
    steam_id: String,
    cookie: String,
    session_id: String,
    quote_retry: Duration,
}

struct Reply {
    status: StatusCode,
    text: String,
}

impl Reply {
    /// Steam 拒绝时也常用 4xx、5xx 带着 JSON 说明原因,所以先看内容。
    fn json(&self) -> Result<Value, MarketError> {
        if self.status == StatusCode::TOO_MANY_REQUESTS {
            return Err(MarketError::RateLimited);
        }
        if let Ok(json @ (Value::Object(_) | Value::Array(_))) = serde_json::from_str(&self.text) {
            return Ok(json);
        }
        let title = title(&self.text).map(|title| title.to_lowercase());
        let at_login =
            title.as_ref().is_some_and(|title| ["sign in", "login", "登录"].iter().any(|word| title.contains(word)));
        if at_login || self.status == StatusCode::UNAUTHORIZED {
            return Err(MarketError::NeedLogin);
        }
        Err(failed(format!("Steam 返回的内容看不懂（{}）", self.summary())))
    }

    /// 状态码,和网页标题或开头一段。
    fn summary(&self) -> String {
        let code = self.status.as_u16();
        let text = title(&self.text).map_or_else(
            || self.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect(),
            |title| format!("页面「{title}」"),
        );
        format!("HTTP {code} {text}").trim().to_owned()
    }
}

/// 网页的标题;不是网页是 `None`。
fn title(html: &str) -> Option<String> {
    let start = html.find("<title")?;
    let (title, _) = html[start..].split_once('>')?.1.split_once("</title>")?;
    let plain = [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&#039;", "'"),
        ("&nbsp;", " "),
        ("&amp;", "&"),
    ];
    let title = plain.iter().fold(title.to_owned(), |title, (code, letter)| title.replace(code, letter));
    Some(title.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Steam 的数字有时是字符串。
fn number(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_f64().map(|value| value as i64)).or_else(|| value.as_str()?.trim().parse().ok())
}

/// 正整数;没有是 0。
fn count(value: &Value) -> u32 {
    number(value).and_then(|value| value.try_into().ok()).unwrap_or(0)
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

/// 有的字段是 true / false,有的是 1 / 0。
fn is_true(value: &Value) -> bool {
    value.as_bool().unwrap_or_else(|| number(value).is_some_and(|value| value != 0))
}

/// 市场里的 currencyid 是 2000 + 钱包币种
fn currency(value: &Value) -> i64 {
    let id = number(value).unwrap_or(0);
    if id > 2000 { id - 2000 } else { id }
}

/// 在售、成交里说的是哪件物品。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Goods {
    pub app: u32,
    pub asset_id: String,
    pub market_name: String,
    /// Steam 给的名字
    pub name: String,
    /// 小图地址,没有为空
    pub icon: String,
}

impl Goods {
    /// 描述有时在 `asset` 里,有时要去整页的 `assets` 里找。
    fn of(asset: &Value, assets: &Value) -> Self {
        let id = |field: &str| text(&asset[field]);
        let shared = &assets[id("appid")][id("contextid")][id("id")];
        let pick = |fields: &[&str]| {
            let found = fields.iter().flat_map(|field| [&asset[*field], &shared[*field]]).map(text);
            found.into_iter().find(|text| !text.is_empty()).unwrap_or_default()
        };
        let icon = pick(&["icon_url"]);
        Self {
            app: count(&asset["appid"]),
            asset_id: id("id"),
            market_name: pick(&["market_hash_name", "market_name", "name"]),
            name: pick(&["name", "market_name", "market_hash_name"]),
            icon: match icon.as_str() {
                "" => icon,
                url if url.starts_with("http") => icon,
                path => format!("{ICONS}{path}/96fx96f"),
            },
        }
    }
}

impl Market {
    pub fn new(proxy: Option<&Proxy>, steam_id: &str, cookie: &str) -> Result<Self, MarketError> {
        let session_id = cookie.split(';').find_map(|pair| pair.trim().strip_prefix("sessionid=")).unwrap_or_default();
        if steam_id.is_empty() || session_id.is_empty() {
            return Err(MarketError::NeedLogin);
        }
        Ok(Self {
            client: web::client(proxy).map_err(|error| failed(web::explain(&error)))?,
            base: COMMUNITY.to_owned(),
            steam_id: steam_id.to_owned(),
            cookie: cookie.to_owned(),
            session_id: session_id.to_owned(),
            quote_retry: QUOTE_RETRY,
        })
    }

    /// `path` 可以带参数。
    async fn get(&self, path: &str, query: &[(&str, &str)], referer: &str) -> Result<Reply, MarketError> {
        let query = Serializer::new(String::new()).extend_pairs(query).finish();
        let url = format!("{}{path}?{query}", self.base);
        self.send(self.client.get(url), referer).await.map_err(|error| failed(web::explain(&error)))?.settled()
    }

    /// 会改东西的请求。`sessionid` 自动带上。
    async fn post(&self, path: &str, form: &[(&str, &str)], referer: &str) -> Result<Reply, MarketError> {
        let form =
            Serializer::new(String::new()).append_pair("sessionid", &self.session_id).extend_pairs(form).finish();
        let request = self
            .client
            .post(format!("{}{path}", self.base))
            .header("Origin", COMMUNITY)
            .header("Content-Type", "application/x-www-form-urlencoded; charset=UTF-8")
            .body(form);
        let unknown = |error: reqwest::Error| {
            let reason = web::explain(&error);
            // 没连上就肯定没提交
            let more = if error.is_connect() {
                "，没有提交"
            } else {
                "。可能已经提交了，先刷新看看再决定要不要重试"
            };
            failed(format!("没收到 Steam 的回应（{reason}）{more}"))
        };
        self.send(request, referer).await.map_err(unknown)?.settled()
    }

    async fn send(&self, request: reqwest::RequestBuilder, referer: &str) -> reqwest::Result<Raw> {
        let request = request
            .header("Accept", "*/*")
            .header("Accept-Language", "zh-CN,zh;q=0.9")
            .header("Cookie", &self.cookie)
            .header("Referer", referer)
            .header("X-Requested-With", "XMLHttpRequest");
        let reply = request.send().await?;
        let to = reply.headers().get("Location").and_then(|to| to.to_str().ok()).unwrap_or_default().to_owned();
        Ok(Raw { status: reply.status(), to, text: reply.text().await? })
    }
}

struct Raw {
    status: StatusCode,
    to: String,
    text: String,
}

impl Raw {
    fn settled(self) -> Result<Reply, MarketError> {
        if self.status.is_redirection() {
            return Err(if self.to.contains("/login") {
                MarketError::NeedLogin
            } else {
                failed("被 Steam 带去了别的页面")
            });
        }
        Ok(Reply { status: self.status, text: self.text })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    use super::*;

    /// 本机假 Steam:按顺序给这些回复 (状态码, 内容),最后返回收到的请求。
    pub async fn serve(replies: Vec<(u16, String)>) -> (String, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let mut seen = Vec::new();
            for (status, body) in replies {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                loop {
                    let mut chunk = [0; 4096];
                    let size = stream.read(&mut chunk).await.unwrap();
                    request.extend_from_slice(&chunk[..size]);
                    let text = String::from_utf8_lossy(&request).to_lowercase();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
                    let length = head.lines().find_map(|line| line.strip_prefix("content-length: "));
                    if size == 0 || body.len() >= length.map_or(0, |length| length.trim().parse().unwrap()) {
                        break;
                    }
                }
                let to = if status == 302 { format!("Location: {body}\r\n") } else { String::new() };
                let reply = format!(
                    "HTTP/1.1 {status} X\r\n{to}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
                seen.push(String::from_utf8(request).unwrap());
            }
            seen
        });
        (base, task)
    }

    pub async fn steam(replies: Vec<(u16, String)>) -> (Market, JoinHandle<Vec<String>>) {
        let (base, task) = serve(replies).await;
        let mut market = Market::new(None, "76561190000000001", "steamLoginSecure=x; sessionid=sid").unwrap();
        market.client = Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        (market.base, market.quote_retry) = (base, Duration::ZERO);
        (market, task)
    }

    pub fn ok(value: Value) -> (u16, String) {
        (200, value.to_string())
    }

    #[tokio::test]
    async fn says_what_went_wrong() {
        let page = |title: &str| format!("<!DOCTYPE html><html><head><title>{title}</title></head><a>登录</a></html>");
        let cases = [
            ((429, String::new()), MarketError::RateLimited),
            ((302, "https://steamcommunity.com/login/home/?goto=market".into()), MarketError::NeedLogin),
            ((302, "https://example.com/".into()), failed("被 Steam 带去了别的页面")),
            ((200, page("Sign In")), MarketError::NeedLogin),
            // 完整的页面导航里都有「登录」,不能当成登录页
            (
                (200, page("Steam 社区 :: 错误")),
                failed("Steam 返回的内容看不懂（HTTP 200 页面「Steam 社区 :: 错误」）"),
            ),
            ((502, "Bad  Gateway".into()), failed("Steam 返回的内容看不懂（HTTP 502 Bad Gateway）")),
        ];
        for (reply, expected) in cases {
            let (market, _task) = steam(vec![reply]).await;
            assert_eq!(market.cancel_order("1").await, Err(expected));
        }
        let (mut market, _task) = steam(vec![]).await;
        market.base = "http://127.0.0.1:1".into();
        let error = market.cancel_order("1").await.unwrap_err().to_string();
        assert!(error.ends_with("没有提交"), "{error}");
        assert!(Market::new(None, "1", "steamLoginSecure=x").is_err(), "没有 sessionid 什么都做不了");
    }
}
