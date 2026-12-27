//! 接受别人发来的 Steam 交易报价(只给不收)。接受前逐项核对,有一项对不上就不接受。

use reqwest::{Client, RequestBuilder, StatusCode};
use serde_json::Value;
use url::form_urlencoded::Serializer;

use crate::transport::Proxy;
use crate::web;

const COMMUNITY: &str = "https://steamcommunity.com";
const API: &str = "https://api.steampowered.com";
const ACTIVE: i64 = 2;
/// 个人账号的 SteamID64 = 这个数 + 账号编号
const FIRST_ID: u64 = 76_561_197_960_265_728;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OfferError {
    #[error("Steam 网页登录已失效，请重新登录这个账号")]
    NeedLogin,
    #[error("Steam 限流，过几分钟再试")]
    RateLimited,
    #[error("报价和订单对不上，没有接受：{0}")]
    Mismatch(String),
    #[error("{0}")]
    Failed(String),
}

fn failed(text: impl Into<String>) -> OfferError {
    OfferError::Failed(text.into())
}

/// 订单里说的报价应该是什么样。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Expected {
    pub id: String,
    /// 对方的 SteamID64
    pub partner: String,
    pub app: u32,
    /// 要给出的物品;不知道是空的,那就只核对游戏
    pub assets: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Offer {
    id: String,
    partner: String,
    state: i64,
    ours: bool,
    /// 给出的:(游戏, 物品编号)
    give: Vec<(String, String)>,
    receive: usize,
}

/// 接受之后 Steam 还要什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accepted {
    Done,
    NeedMobile,
    NeedEmail,
}

/// 用一个账号的网页登录处理报价。
pub struct Offers {
    client: Client,
    community: String,
    api: String,
    cookie: String,
    session_id: String,
    access_token: String,
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

fn cookie<'c>(header: &'c str, name: &str) -> &'c str {
    let found = header.split(';').find_map(|pair| pair.trim().strip_prefix(name)?.strip_prefix('='));
    found.unwrap_or_default()
}

impl Offer {
    fn of(raw: &Value) -> Option<Self> {
        let account = raw["accountid_other"].as_u64().or_else(|| raw["accountid_other"].as_str()?.parse().ok())?;
        let items = |field: &str| raw[field].as_array().map(Vec::as_slice).unwrap_or_default();
        Some(Self {
            id: text(&raw["tradeofferid"]),
            partner: FIRST_ID.checked_add(account)?.to_string(),
            state: raw["trade_offer_state"].as_i64()?,
            ours: raw["is_our_offer"].as_bool()?,
            give: items("items_to_give").iter().map(|item| (text(&item["appid"]), text(&item["assetid"]))).collect(),
            receive: items("items_to_receive").len(),
        })
    }

    /// 全对得上才行。
    fn check(&self, expected: &Expected) -> Result<(), String> {
        if expected.id.is_empty() || self.id != expected.id {
            return Err("报价编号不同".to_owned());
        }
        if expected.partner.is_empty() || self.partner != expected.partner {
            return Err(format!("对方不是买家（报价里是 {}，订单里是 {}）", self.partner, expected.partner));
        }
        if self.state != ACTIVE {
            return Err(format!("报价现在{}", state_name(self.state)));
        }
        if self.ours {
            return Err("这是自己发出的报价".to_owned());
        }
        // 给和收都空时 Steam 往往是没给全数据
        if self.receive > 0 {
            return Err(format!("里面有 {} 件要收的物品，发货应该只给不收", self.receive));
        }
        if self.give.is_empty() {
            return Err("没有要给出的物品".to_owned());
        }
        let app = expected.app.to_string();
        if self.give.iter().any(|(game, _)| *game != app) {
            return Err("要给出的不是这个游戏的物品".to_owned());
        }
        let mut given: Vec<&str> = self.give.iter().map(|(_, asset)| asset.as_str()).collect();
        let mut wanted: Vec<&str> = expected.assets.iter().map(String::as_str).collect();
        given.sort_unstable();
        wanted.sort_unstable();
        wanted.dedup();
        if !wanted.is_empty() && given != wanted {
            return Err("要给出的不是订单里的那件物品".to_owned());
        }
        Ok(())
    }
}

fn state_name(state: i64) -> String {
    let name = match state {
        3 => "已经接受过了",
        4 => "被还价了",
        5 => "过期了",
        6 | 10 => "被取消了",
        7 => "被拒绝了",
        8 => "里面的物品已经不在了",
        9 => "还没确认",
        11 => "在暂挂中",
        _ => return format!("不能接受（状态 {state}）"),
    };
    name.to_owned()
}

impl Offers {
    pub fn new(proxy: Option<&Proxy>, cookie_header: &str) -> Result<Self, OfferError> {
        let session_id = cookie(cookie_header, "sessionid");
        // steamLoginSecure 是「SteamID||令牌」,可能转义过
        let login = cookie(cookie_header, "steamLoginSecure").replace("%7C", "|").replace("%7c", "|");
        let access_token = login.split_once("||").map(|(_, token)| token).unwrap_or_default();
        if session_id.is_empty() || access_token.is_empty() {
            return Err(OfferError::NeedLogin);
        }
        Ok(Self {
            client: web::client(proxy).map_err(|error| failed(web::explain(&error)))?,
            community: COMMUNITY.to_owned(),
            api: API.to_owned(),
            cookie: cookie_header.to_owned(),
            session_id: session_id.to_owned(),
            access_token: access_token.to_owned(),
        })
    }

    /// 核对后接受。只提交一次:没收到回应时可能已经接受了。
    pub async fn accept(&self, expected: &Expected) -> Result<Accepted, OfferError> {
        self.find(&expected.id).await?.check(expected).map_err(OfferError::Mismatch)?;
        let page = format!("{}/tradeoffer/{}", self.community, expected.id);
        let form = Serializer::new(String::new())
            .extend_pairs([
                ("sessionid", self.session_id.as_str()),
                ("serverid", "1"),
                ("tradeofferid", &expected.id),
                ("partner", &expected.partner),
                ("captcha", ""),
            ])
            .finish();
        let request = self
            .client
            .post(format!("{page}/accept"))
            .header("Origin", COMMUNITY)
            .header("Referer", format!("{COMMUNITY}/tradeoffer/{}/", expected.id))
            .header("Cookie", &self.cookie)
            .header("Content-Type", "application/x-www-form-urlencoded; charset=UTF-8")
            .body(form);
        let (status, json) = send(request, "接受报价时").await?;
        let reason = text(&json["strError"]);
        if !reason.is_empty() {
            return Err(failed(format!("Steam 没让接受：{}", plain(&reason))));
        }
        if json["needs_mobile_confirmation"] == true {
            Ok(Accepted::NeedMobile)
        } else if json["needs_email_confirmation"] == true {
            Ok(Accepted::NeedEmail)
        } else if status.is_success() && !text(&json["tradeid"]).is_empty() {
            Ok(Accepted::Done)
        } else {
            Err(failed(format!("Steam 没说接受成功（HTTP {}）", status.as_u16())))
        }
    }

    async fn find(&self, id: &str) -> Result<Offer, OfferError> {
        let query = Serializer::new(String::new())
            .extend_pairs([("access_token", self.access_token.as_str()), ("tradeofferid", id), ("language", "english")])
            .finish();
        let request = self.client.get(format!("{}/IEconService/GetTradeOffer/v1/?{query}", self.api));
        let (_, json) = send(request, "读报价时").await?;
        let raw = &json["response"]["offer"];
        if raw.is_null() {
            return Err(failed("Steam 上找不到这笔报价"));
        }
        Offer::of(raw).ok_or_else(|| failed("Steam 给的报价资料不全，没有接受"))
    }
}

/// `strError` 里带着 `<br>`。
fn plain(html: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for ch in html.chars() {
        match ch {
            '<' => inside = true,
            '>' => {
                inside = false;
                out.push(' ');
            }
            _ if !inside => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Steam 拒绝时常用 500 带着 JSON 说明原因,所以 5xx 也读内容。
async fn send(request: RequestBuilder, when: &str) -> Result<(StatusCode, Value), OfferError> {
    let offline = |error: reqwest::Error| failed(format!("{when}没收到 Steam 的回应：{}", web::explain(&error)));
    let reply = request.send().await.map_err(offline)?;
    let status = reply.status();
    if status == StatusCode::TOO_MANY_REQUESTS {
        return Err(OfferError::RateLimited);
    }
    if status.is_redirection() || matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        return Err(OfferError::NeedLogin);
    }
    let body = reply.text().await.map_err(offline)?;
    match serde_json::from_str(&body) {
        Ok(json @ Value::Object(_)) => Ok((status, json)),
        _ => Err(failed(format!("{when} Steam 返回的内容看不懂（HTTP {}）", status.as_u16()))),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::market::tests::serve;

    fn raw() -> Value {
        json!({
            "tradeofferid": "555", "accountid_other": 37_734_273, "trade_offer_state": 2, "is_our_offer": false,
            "items_to_give": [{"appid": 730, "contextid": "2", "assetid": "42", "amount": "1"}],
        })
    }

    fn expected() -> Expected {
        Expected { id: "555".into(), partner: "76561197998000001".into(), app: 730, assets: vec!["42".into()] }
    }

    #[test]
    fn only_the_exact_offer_passes() {
        let offer = Offer::of(&raw()).unwrap();
        assert_eq!(offer.check(&expected()), Ok(()));
        assert_eq!(offer.check(&Expected { assets: vec![], ..expected() }), Ok(()), "不知道是哪件时只核对游戏");
        let wrong = [
            Expected { id: "556".into(), ..expected() },
            Expected { id: String::new(), ..expected() },
            Expected { partner: "76561197998000002".into(), ..expected() },
            Expected { partner: String::new(), ..expected() },
            Expected { app: 440, ..expected() },
            Expected { assets: vec!["43".into()], ..expected() },
            Expected { assets: vec!["42".into(), "43".into()], ..expected() },
        ];
        for expected in wrong {
            assert!(offer.check(&expected).is_err(), "{expected:?}");
        }
        let item = |app: u32, asset: &str| json!({"appid": app, "assetid": asset, "amount": "1"});
        let changes = [
            ("trade_offer_state", json!(3)),
            ("trade_offer_state", json!(9)),
            ("is_our_offer", json!(true)),
            ("items_to_receive", json!([item(730, "9")])),
            ("items_to_give", json!([])),
            ("items_to_give", json!([item(730, "42"), item(730, "43")])),
            ("items_to_give", json!([item(730, "42"), item(440, "42")])),
            ("tradeofferid", json!(null)),
        ];
        for (field, value) in changes {
            let mut raw = raw();
            raw[field] = value;
            assert!(Offer::of(&raw).unwrap().check(&expected()).is_err(), "{raw}");
        }
        for field in ["accountid_other", "trade_offer_state", "is_our_offer"] {
            let mut raw = raw();
            raw[field] = Value::Null;
            assert_eq!(Offer::of(&raw), None);
        }
    }

    async fn accept(replies: Vec<(u16, String)>) -> (Result<Accepted, OfferError>, Vec<String>) {
        let count = replies.len();
        let (base, task) = serve(replies).await;
        let mut offers = Offers::new(None, "steamLoginSecure=765%7C%7Ctok%2Een; sessionid=sid").unwrap();
        offers.client = Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        (offers.community, offers.api) = (base.clone(), base);
        let result = offers.accept(&expected()).await;
        assert!(count > 0);
        (result, task.await.unwrap())
    }

    #[tokio::test]
    async fn accepts_after_checking() {
        let offer = || (200, json!({"response": {"offer": raw()}}).to_string());
        let cases = [
            ((200, json!({"tradeid": "9"}).to_string()), Ok(Accepted::Done)),
            ((200, json!({"needs_mobile_confirmation": true}).to_string()), Ok(Accepted::NeedMobile)),
            ((200, json!({"needs_email_confirmation": true}).to_string()), Ok(Accepted::NeedEmail)),
            ((200, "{}".to_owned()), Err(failed("Steam 没说接受成功（HTTP 200）"))),
            (
                (500, json!({"strError": "There was an error.<br><br>Try later (11)"}).to_string()),
                Err(failed("Steam 没让接受：There was an error. Try later (11)")),
            ),
            ((302, "https://steamcommunity.com/login".to_owned()), Err(OfferError::NeedLogin)),
        ];
        for (reply, expected) in cases {
            let (result, seen) = accept(vec![offer(), reply]).await;
            assert_eq!(result, expected);
            assert!(seen[0].contains("tradeofferid=555"));
            assert!(seen[1].starts_with("POST /tradeoffer/555/accept"));
            assert!(seen[1].ends_with("sessionid=sid&serverid=1&tradeofferid=555&partner=76561197998000001&captcha="));
        }
    }

    #[tokio::test]
    async fn never_accepts_what_does_not_match() {
        let mut other = raw();
        other["accountid_other"] = json!(1);
        // 只有一个回复:要是去接受了,测试会连不上
        for (reply, mismatch) in [
            (json!({"response": {"offer": other}}), true),
            (json!({"response": {}}), false),
            (json!({"response": {"offer": {"tradeofferid": "555"}}}), false),
        ] {
            let (result, seen) = accept(vec![(200, reply.to_string())]).await;
            assert_eq!(matches!(result, Err(OfferError::Mismatch(_))), mismatch, "{result:?}");
            assert!(result.is_err() && seen.len() == 1);
        }
        assert_eq!(Offers::new(None, "sessionid=x").err(), Some(OfferError::NeedLogin));
    }
}
