//! 用钱包余额在 Steam 商店买整款游戏(按 subid),买给登录的账号自己。没有文档,步骤照网页版:
//!
//! 1. 取网页接口令牌  store/pointssummary/ajaxgetasyncconfig
//! 2. 查区域价        store/api/packagedetails
//! 3. 新建购物车、加包 api/IShoppingCartService(账号自带的购物车没有编号,结算用不了)
//! 4. 核对余额        api/ICheckoutService/ValidateCart
//! 5. 建交易、取最终价 checkout/inittransaction、getfinalprice
//! 6. 付款、查结果    checkout/finalizetransaction、transactionstatus
//!
//! 前五步([`Checkout::prepare`])不扣款,出错可以重来。付款([`Checkout::pay`])用掉 [`Prepared`],
//! 只会发一次;发出去之后没等到结果的一律算 [`Paid::Unsure`],不能当成失败再买一次。

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::header::{LOCATION, SET_COOKIE};
use reqwest::{Client, Method};
use serde_json::{Value, json};
use tokio::time::sleep;
use url::Url;
use url::form_urlencoded::Serializer;

use crate::totp;
use crate::transport::Proxy;
use crate::web;

const REDIRECTS: usize = 5;
/// 付款后查几次结果,之间等多久;再查时少查几次
const POLLS: usize = 8;
const POLLS_AGAIN: usize = 3;
const POLL_GAP: Duration = Duration::from_millis(1500);
/// 另加的税最多是货价的百分之几,再多就不付款
const TAX_MAX_PERCENT: i64 = 30;

/// 一个 subid 是什么、在某个国家卖多少。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Package {
    pub id: u32,
    pub name: String,
    pub app: u32,
    /// 分;没有价格是 0
    pub price: i64,
    /// 币种代码;没有价格为空
    pub currency: String,
    pub discount: i64,
    /// 有价格,或者本来就免费
    pub available: bool,
}

/// 买什么。
#[derive(Debug, Clone, Copy)]
pub struct Order<'a> {
    pub packages: &'a [u32],
    /// 商店国家,两位代码
    pub country: &'a str,
    /// 钱包币种编号;不知道是 0
    pub currency: i64,
    /// 用户同意的总价(分);最终价比它高就不付款。`None` 是试运行,不核对价格
    pub approved: Option<i64>,
}

/// 建好、核对过、还没付款的交易。
#[derive(Debug, PartialEq, Eq)]
pub struct Prepared {
    pub transaction: String,
    /// 含税的最终价,分
    pub total: i64,
    cart: String,
}

/// 付款的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Paid {
    Done,
    /// Steam 明确说没买成
    Failed(String),
    /// 付款发出去了,没等到结果:可能已经扣款
    Unsure(String),
}

/// 三个网站的地址,测试时换成本机的。
struct Sites {
    store: String,
    api: String,
    checkout: String,
}

pub struct Checkout {
    client: Client,
    sites: Sites,
    cookies: Vec<(String, String)>,
    poll_gap: Duration,
}

struct Reply {
    status: u16,
    text: String,
    json: Value,
}

impl Reply {
    /// 报错时附上 Steam 说了什么。
    fn said(&self) -> String {
        let detail = number(&self.json["purchaseresultdetail"]).unwrap_or(0);
        if detail != 0 {
            return explain_detail(detail);
        }
        let short: String = self.text.chars().take(200).collect();
        format!("HTTP {}，{}", self.status, if short.is_empty() { "没有内容" } else { &short })
    }
}

/// 数字有时写成字符串。
fn number(value: &Value) -> Option<i64> {
    match value {
        Value::String(text) => text.trim().parse().ok(),
        value => value.as_i64().or_else(|| value.as_f64().map(|value| value.round() as i64)),
    }
}

/// 编号,可能是字符串或数字;没有是 `None`。
fn id_of(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.is_empty() && text != "0" => Some(text.clone()),
        Value::Number(id) if id.as_u64() != Some(0) => Some(id.to_string()),
        _ => None,
    }
}

/// Steam 的 EPurchaseResultDetail。
fn explain_detail(detail: i64) -> String {
    let text = match detail {
        1 => "地址校验失败",
        2 => "余额不足",
        3 => "需要联系 Steam 客服",
        4 => "交易超时",
        5 => "无效的商品包",
        6 => "无效的支付方式",
        7 => "数据无效",
        8 => "有其它交易正在进行",
        9 => "已拥有该商品",
        10 => "价格已变动，请重试",
        11 => "没通过风控校验",
        12 => "用户取消",
        13 => "国家或地区受限",
        16 => "要改用其它支付方式",
        18 => "收货地址无效",
        19 => "该地区不支持",
        20 => "账号被封禁",
        21 => "账号未验证",
        22 => "账号无效",
        23 => "账单国家与商店区域不符",
        24 => "缺少必需的前置游戏",
        31 => "钱包货币与商店不符",
        _ => return format!("Steam 拒绝了这笔交易（代码 {detail}）"),
    };
    format!("{text}（代码 {detail}）")
}

fn money(amount: &Value) -> String {
    match amount["formatted_amount"].as_str() {
        Some(text) if !text.is_empty() => text.to_owned(),
        _ => format!("{:.2}", number(&amount["amount_in_cents"]).unwrap_or(0) as f64 / 100.0),
    }
}

/// 购物车里正好是要买的这些才行。
fn check_cart(items: &[Value], packages: &[u32]) -> Result<(), String> {
    if items.is_empty() {
        return Err("加入购物车失败，可能是包不存在或当前区域不能买".to_owned());
    }
    let ids: Vec<Option<i64>> = items.iter().map(|item| number(&item["packageid"])).collect();
    let mut missing: Vec<i64> = packages.iter().map(|id| i64::from(*id)).collect();
    for id in ids.iter().flatten() {
        match missing.iter().position(|wanted| wanted == id) {
            Some(at) => drop(missing.swap_remove(at)),
            None => return Err(format!("购物车里多了没选的商品（subid {id}）")),
        }
    }
    // Steam 没写编号的只能数个数
    if items.len() != packages.len() || items.iter().any(|item| number(&item["quantity"]).unwrap_or(1) != 1) {
        return Err(format!("购物车里有 {} 件，要买的是 {} 件", items.len(), packages.len()));
    }
    Ok(())
}

/// 最终价合不合用户同意的;返回含税总价。
fn check_price(reply: &Value, order: &Order<'_>) -> Result<i64, String> {
    let part = |name: &str| number(&reply[name]).unwrap_or(0);
    let base = number(&reply["base"]).ok_or("Steam 没有给出最终价")?;
    let (goods, tax) = (base - part("discount"), part("tax"));
    let extra = part("shipping") + part("importfee");
    let total = goods + tax + extra;
    let Some(approved) = order.approved else { return Ok(total) };
    let plain = |cents: i64| format!("{:.2}", cents as f64 / 100.0);
    let currency = part("currencycode");
    if currency != 0 && order.currency != 0 && currency != order.currency {
        return Err("最终价的币种和钱包不一样".to_owned());
    }
    if goods < 0 || tax < 0 || extra != 0 {
        return Err("最终价里有看不懂的费用".to_owned());
    }
    if goods > approved {
        return Err(format!("最终价 {} 比确认时的 {} 高", plain(goods), plain(approved)));
    }
    if tax * 100 > goods * TAX_MAX_PERCENT {
        return Err(format!("另加的税有 {}，太多了", plain(tax)));
    }
    Ok(total)
}

/// 一次查询说明了什么;还没结果是 `None`。
fn verdict(reply: &Value) -> Option<Paid> {
    let detail = number(&reply["purchaseresultdetail"])?;
    match number(&reply["success"]) {
        _ if detail != 0 => Some(Paid::Failed(explain_detail(detail))),
        Some(1) => Some(Paid::Done),
        _ => None,
    }
}

impl Checkout {
    /// `cookie_header` 为空时只能查价格。
    pub fn new(proxy: Option<&Proxy>, cookie_header: &str) -> Result<Self, String> {
        let sites = Sites {
            store: "https://store.steampowered.com".to_owned(),
            api: "https://api.steampowered.com".to_owned(),
            checkout: "https://checkout.steampowered.com".to_owned(),
        };
        let client = web::client(proxy).map_err(|error| web::explain(&error))?;
        let mut checkout = Self { client, sites, cookies: Vec::new(), poll_gap: POLL_GAP };
        cookie_header.split(';').for_each(|pair| checkout.put_cookie(pair));
        Ok(checkout)
    }

    fn put_cookie(&mut self, pair: &str) {
        let Some((name, value)) = pair.split_once('=') else { return };
        let (name, value) = (name.trim(), value.trim().to_owned());
        match self.cookies.iter_mut().find(|(known, _)| known == name) {
            Some((_, old)) => *old = value,
            None => self.cookies.push((name.to_owned(), value)),
        }
    }

    fn cookie(&self, name: &str) -> &str {
        self.cookies.iter().find(|(known, _)| known == name).map_or("", |(_, value)| value)
    }

    async fn ask(&self, method: Method, url: &str, form: Option<String>, referer: &str) -> reqwest::Result<Reply> {
        let mut request = self.client.request(method, url).header("Accept", "application/json, text/plain, */*");
        if !self.cookies.is_empty() {
            let cookies: Vec<String> = self.cookies.iter().map(|(name, value)| format!("{name}={value}")).collect();
            request = request.header("Cookie", cookies.join("; "));
        }
        if !referer.is_empty() {
            request = request.header("Origin", &self.sites.checkout).header("Referer", referer);
        }
        if let Some(form) = form {
            request = request.header("Content-Type", "application/x-www-form-urlencoded; charset=UTF-8").body(form);
        }
        let reply = request.send().await?;
        let (status, text) = (reply.status().as_u16(), reply.text().await?);
        let json = serde_json::from_str(&text).unwrap_or(Value::Null);
        Ok(Reply { status, text, json })
    }

    /// 一个 subid 的名字和区域价。一次只能查一个:带几个编号时 Steam 什么都不给。
    pub async fn package(&self, id: u32, country: &str) -> Result<Package, String> {
        let url = format!("{}/api/packagedetails?packageids={id}&cc={country}&l=schinese", self.sites.store);
        let reply = self.ask(Method::GET, &url, None, "").await.map_err(|error| web::explain(&error))?;
        match reply.status {
            200 => {}
            429 => return Err("请求太频繁，被 Steam 限流了".to_owned()),
            status => return Err(format!("Steam 回了 HTTP {status}")),
        }
        let entry = &reply.json[id.to_string()];
        let data = &entry["data"];
        if entry["success"] != true || !data.is_object() {
            return Err("没有这个 subid，或者当前区域看不到".to_owned());
        }
        let (price, app) = (&data["price"], &data["apps"][0]);
        let name = [&data["name"], &app["name"]].into_iter().filter_map(Value::as_str).find(|name| !name.is_empty());
        Ok(Package {
            id,
            name: name.map_or_else(|| format!("subid {id}"), str::to_owned),
            app: number(&app["id"]).and_then(|id| id.try_into().ok()).unwrap_or(0),
            price: number(&price["final"]).unwrap_or(0),
            currency: price["currency"].as_str().unwrap_or_default().to_uppercase(),
            discount: number(&price["discount_percent"]).unwrap_or(0),
            available: price.is_object() || data["is_free_license"] == true,
        })
    }

    /// 取网页接口令牌。商店第一次访问会跳回自己并补发 cookie,后面的步骤也要带着。
    async fn token(&mut self) -> Result<String, String> {
        let bad = |error: url::ParseError| error.to_string();
        let mut url = Url::parse(&format!("{}/pointssummary/ajaxgetasyncconfig", self.sites.store)).map_err(bad)?;
        for _ in 0..REDIRECTS {
            let cookies: Vec<String> = self.cookies.iter().map(|(name, value)| format!("{name}={value}")).collect();
            let request = self.client.get(url.clone()).header("Accept", "application/json, text/plain, */*");
            let reply = request.header("Cookie", cookies.join("; ")).send().await;
            let reply = reply.map_err(|error| web::explain(&error))?;
            for cookie in reply.headers().get_all(SET_COOKIE) {
                if let Ok(cookie) = cookie.to_str() {
                    self.put_cookie(cookie.split(';').next().unwrap_or_default());
                }
            }
            let status = reply.status();
            if status.is_redirection() {
                let to = reply.headers().get(LOCATION).and_then(|to| to.to_str().ok()).unwrap_or_default();
                let next = url.join(to).map_err(bad)?;
                // cookie 只能给商店自己
                if next.path().starts_with("/login") || next.origin() != url.origin() {
                    return Err("网页登录已失效".to_owned());
                }
                url = next;
                continue;
            }
            if !status.is_success() {
                return Err(format!("Steam 回了 HTTP {}", status.as_u16()));
            }
            let text = reply.text().await.map_err(|error| web::explain(&error))?;
            let json: Value = serde_json::from_str(&text).map_err(|_| "Steam 没有认出登录状态".to_owned())?;
            let token = json["data"]["webapi_token"].as_str().filter(|token| !token.is_empty());
            return token.map(str::to_owned).ok_or_else(|| "Steam 没有返回令牌".to_owned());
        }
        Err("跳转太多次".to_owned())
    }

    /// 准备好结算用的登录和令牌。取不到令牌就让 `renew` 换一份新的网页登录再取(参数是原因,换不了返回
    /// `None`),还不行用登录 cookie 里的。都在建购物车之前,重试不会重复下单。
    pub async fn sign_in<F>(mut self, renew: impl FnOnce(String) -> F) -> Result<(Self, String), String>
    where
        F: Future<Output = Option<Self>>,
    {
        let mut error = match self.token().await {
            Ok(token) => return Ok((self, token)),
            Err(error) => error,
        };
        if let Some(fresh) = renew(error.clone()).await {
            self = fresh;
            match self.token().await {
                Ok(token) => return Ok((self, token)),
                Err(again) => error = again,
            }
        }
        match self.cookie_token() {
            Some(token) => Ok((self, token)),
            None => Err(format!("没取到商店令牌：{error}，请重新登录这个账号后再买")),
        }
    }

    /// 登录 cookie 里的访问令牌,没过期才给。
    fn cookie_token(&self) -> Option<String> {
        let value = self.cookie("steamLoginSecure").replace("%7C", "|").replace("%7c", "|");
        let (_, token) = value.split_once("||")?;
        let claims = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
        let claims: Value = serde_json::from_slice(&claims).ok()?;
        (number(&claims["exp"])? > totp::now()).then(|| token.to_owned())
    }

    async fn service(&self, post: bool, path: &str, input: &Value, token: &str) -> Result<Reply, String> {
        let input = Serializer::new(String::new()).append_pair("input_json", &input.to_string()).finish();
        let token = Serializer::new(String::new()).append_pair("access_token", token).finish();
        let url = format!("{}/{path}/v1/?{token}", self.sites.api);
        let referer = format!("{}/", self.sites.checkout);
        let reply = if post {
            self.ask(Method::POST, &url, Some(input), &referer).await
        } else {
            self.ask(Method::GET, &format!("{url}&{input}"), None, &referer).await
        };
        reply.map_err(|error| web::explain(&error))
    }

    /// 建购物车和交易,核对商品和最终价。到这里都不扣款。
    pub async fn prepare(&self, token: &str, order: &Order<'_>) -> Result<Prepared, String> {
        let country = order.country;
        if order.packages.is_empty() {
            return Err("没有要买的游戏".to_owned());
        }
        let session_id = self.cookie("sessionid");
        if session_id.is_empty() {
            return Err("网页登录不完整，请重新登录这个账号".to_owned());
        }
        let mut wanted = Vec::new();
        for id in order.packages {
            // 查不到就写 0,Steam 会自己算,最后还要核对最终价
            let price = self.package(*id, country).await.map_or(0, |package| package.price);
            wanted.push(json!({
                "packageid": id,
                "quantity": 1,
                "is_gift": false,
                "costwhenadded": {"amount": price, "currencycode": order.currency},
            }));
        }

        let reply = self.service(true, "IShoppingCartService/CreateNewShoppingCart", &json!({}), token).await;
        let reply = reply.map_err(|error| format!("新建购物车失败：{error}"))?;
        let cart = id_of(&reply.json["response"]["gidshoppingcart"])
            .ok_or_else(|| format!("新建购物车失败：{}", reply.said()))?;

        let input = json!({"gidshoppingcart": cart, "cart_items": wanted, "store_country_code": country});
        let reply = self.service(true, "IShoppingCartService/AddPackages", &input, token).await;
        let reply = reply.map_err(|error| format!("加入购物车失败：{error}"))?;
        let items = reply.json["response"]["contents"]["lineitems"].as_array();
        check_cart(items.map_or(&[], Vec::as_slice), order.packages)?;

        self.check_funds(&cart, country, token).await?;

        let referer = format!("{}/checkout/?cart={cart}", self.sites.checkout);
        let url = format!("{}/checkout/inittransaction/", self.sites.checkout);
        let reply = self.ask(Method::POST, &url, Some(init_form(&cart, country, session_id)), &referer).await;
        let reply = reply.map_err(|error| format!("建交易失败：{}", web::explain(&error)))?;
        let transaction = id_of(&reply.json["transid"])
            .filter(|_| number(&reply.json["success"]) == Some(1))
            .ok_or_else(|| format!("建交易失败：{}", reply.said()))?;

        let query = Serializer::new(String::new())
            .extend_pairs([
                ("count", "1"),
                ("transid", &transaction),
                ("purchasetype", "self"),
                ("microtxnid", "-1"),
                ("cart", &cart),
                ("gidReplayOfTransID", "-1"),
            ])
            .finish();
        let url = format!("{}/checkout/getfinalprice/?{query}", self.sites.checkout);
        let reply = self.ask(Method::GET, &url, None, &referer).await;
        let reply = reply.map_err(|error| format!("没查到最终价：{}", web::explain(&error)))?;
        if number(&reply.json["success"]) != Some(1) {
            return Err(format!("没查到最终价：{}", reply.said()));
        }
        let total = check_price(&reply.json, order)?;
        Ok(Prepared { transaction, total, cart })
    }

    /// 余额不够就别建交易了。查不到不要紧,付款时 Steam 还会查。
    async fn check_funds(&self, cart: &str, country: &str, token: &str) -> Result<(), String> {
        let context = json!({"language": 0, "country_code": country});
        let input = json!({"gidshoppingcart": cart, "context": context, "for_init_purchase": true});
        let Ok(reply) = self.service(false, "ICheckoutService/ValidateCart", &input, token).await else {
            return Ok(());
        };
        let totals = &reply.json["response"]["estimated_totals"];
        let cents = |name: &str| number(&totals[name]["amount_in_cents"]).unwrap_or(0);
        let (need, have) = (cents("subtotal"), cents("wallet_balance"));
        if cents("exceeding_wallet_balance") > 0 || (have > 0 && have < need) {
            let (need, have) = (money(&totals["subtotal"]), money(&totals["wallet_balance"]));
            return Err(format!("余额不足：要 {need}，钱包里有 {have}"));
        }
        Ok(())
    }

    /// 付款,只发一次。之后不管出什么问题,没有 Steam 明确的答复就不说失败。
    pub async fn pay(&self, prepared: Prepared) -> Paid {
        let Prepared { transaction, cart, .. } = prepared;
        let referer = format!("{}/checkout/?cart={cart}", self.sites.checkout);
        let browser = json!({
            "language": "zh-CN", "javaEnabled": "false", "colorDepth": 24, "screenHeight": 1080, "screenWidth": 1920,
        });
        let form = Serializer::new(String::new())
            .extend_pairs([("transid", transaction.as_str()), ("CardCVV2", ""), ("browserInfo", &browser.to_string())])
            .finish();
        let url = format!("{}/checkout/finalizetransaction/", self.sites.checkout);
        match self.ask(Method::POST, &url, Some(form), &referer).await {
            // 连都没连上,付款没发出去
            Err(error) if error.is_connect() => {
                Paid::Failed(format!("付款时没连上 Steam（{}），没有扣款", web::explain(&error)))
            }
            _ => self.result(&transaction, &referer, POLLS).await,
        }
    }

    /// 再查一次以前那笔交易的结果,只读。
    pub async fn check(&self, transaction: &str) -> Paid {
        self.result(transaction, &format!("{}/", self.sites.checkout), POLLS_AGAIN).await
    }

    async fn result(&self, transaction: &str, referer: &str, polls: usize) -> Paid {
        let mut last = String::new();
        for round in 1..=polls {
            let query = Serializer::new(String::new())
                .extend_pairs([("count", round.to_string().as_str()), ("transid", transaction)])
                .finish();
            let url = format!("{}/checkout/transactionstatus/?{query}", self.sites.checkout);
            match self.ask(Method::GET, &url, None, referer).await {
                Ok(reply) => {
                    if let Some(paid) = verdict(&reply.json) {
                        return paid;
                    }
                    last = if reply.json.is_null() {
                        format!("Steam 回了 HTTP {}", reply.status)
                    } else {
                        "Steam 还在处理".to_owned()
                    };
                }
                Err(error) => last = web::explain(&error),
            }
            if round < polls {
                sleep(self.poll_gap).await;
            }
        }
        Paid::Unsure(last)
    }
}

/// 网页结算时提交的整张表,用钱包付款、买给自己。
fn init_form(cart: &str, country: &str, session_id: &str) -> String {
    const EMPTY: [&str; 31] = [
        "CardNumber",
        "CardExpirationYear",
        "CardExpirationMonth",
        "FirstName",
        "LastName",
        "Address",
        "AddressTwo",
        "City",
        "State",
        "PostalCode",
        "Phone",
        "ShippingFirstName",
        "ShippingLastName",
        "ShippingAddress",
        "ShippingAddressTwo",
        "ShippingCity",
        "ShippingState",
        "ShippingPostalCode",
        "ShippingPhone",
        "GifteeAccountID",
        "GifteeEmail",
        "GifteeName",
        "GiftMessage",
        "Sentiment",
        "Signature",
        "BankAccount",
        "BankCode",
        "BankIBAN",
        "BankBIC",
        "TPBankID",
        "gidPaymentID",
    ];
    let mut form = Serializer::new(String::new());
    form.extend_pairs([
        ("gidShoppingCart", cart),
        ("gidReplayOfTransID", "-1"),
        ("bUseAccountCart", "0"),
        ("PaymentMethod", "steamaccount"),
        ("abortPendingTransactions", "0"),
        ("bHasCardInfo", "0"),
        ("Country", country),
        ("ShippingCountry", country),
        ("bIsGift", "0"),
        ("ScheduledSendOnDate", "0"),
        ("bSaveBillingAddress", "1"),
        ("bUseRemainingSteamAccount", "1"),
        ("bPreAuthOnly", "0"),
        ("sessionid", session_id),
    ]);
    form.extend_pairs(EMPTY.map(|name| (name, "")));
    form.finish()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    /// 本机假 Steam:按路径回话,一个路径有几条回复时依次给,停在最后一条。空的回复是直接断开。
    struct Steam {
        checkout: Checkout,
        seen: Arc<Mutex<Vec<String>>>,
    }

    fn ok(body: &Value) -> String {
        let body = body.to_string();
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    async fn steam(changes: &[(&str, Vec<String>)]) -> Steam {
        let price = json!({"final": 1999, "currency": "USD", "discount_percent": 10});
        let package =
            |id: &str| json!({id: {"success": true, "data": {"name": "游戏", "apps": [{"id": 730}], "price": price}}});
        let totals = json!({"subtotal": {"amount_in_cents": "1999"}, "wallet_balance": {"amount_in_cents": "5000"}});
        let mut replies: HashMap<String, Vec<String>> = [
            ("ajaxgetasyncconfig", json!({"data": {"webapi_token": "TOKEN"}})),
            ("packagedetails", package("10")),
            ("CreateNewShoppingCart", json!({"response": {"gidshoppingcart": "555"}})),
            ("AddPackages", json!({"response": {"contents": {"lineitems": [{"packageid": 10}]}}})),
            ("ValidateCart", json!({"response": {"estimated_totals": totals}})),
            ("inittransaction", json!({"success": 1, "transid": "9001"})),
            ("getfinalprice", json!({"success": 1, "base": "1999", "discount": 500, "tax": 0, "currencycode": 1})),
            ("finalizetransaction", json!({"success": 22})),
            ("transactionstatus", json!({"success": 1, "purchaseresultdetail": 0})),
        ]
        .into_iter()
        .map(|(path, body)| (path.to_owned(), vec![ok(&body)]))
        .collect();
        for (path, reply) in changes {
            replies.insert((*path).to_owned(), reply.clone());
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                loop {
                    let mut chunk = [0; 4096];
                    let count = stream.read(&mut chunk).await.unwrap();
                    request.extend_from_slice(&chunk[..count]);
                    let text = String::from_utf8_lossy(&request).to_lowercase();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
                    let length = head.lines().find_map(|line| line.strip_prefix("content-length: "));
                    if count == 0 || body.len() >= length.map_or(0, |length| length.trim().parse().unwrap()) {
                        break;
                    }
                }
                let request = String::from_utf8(request).unwrap();
                let line = request.lines().next().unwrap().to_owned();
                log.lock().unwrap().push(request);
                let (_, queue) = replies.iter_mut().find(|(path, _)| line.contains(path.as_str())).unwrap();
                let reply = if queue.len() > 1 { queue.remove(0) } else { queue[0].clone() };
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        let mut checkout = Checkout::new(None, "steamLoginSecure=x; sessionid=sid-1").unwrap();
        checkout.sites = Sites { store: base.clone(), api: base.clone(), checkout: base };
        checkout.poll_gap = Duration::ZERO;
        Steam { checkout, seen }
    }

    impl Steam {
        fn count(&self, path: &str) -> usize {
            self.seen.lock().unwrap().iter().filter(|text| text.lines().next().unwrap().contains(path)).count()
        }

        fn request(&self, path: &str) -> String {
            let seen = self.seen.lock().unwrap();
            seen.iter().find(|text| text.lines().next().unwrap().contains(path)).unwrap().clone()
        }

        async fn prepare(&self, approved: Option<i64>) -> Result<Prepared, String> {
            self.checkout.prepare("TOKEN", &order(approved)).await
        }
    }

    fn order(approved: Option<i64>) -> Order<'static> {
        Order { packages: &[10], country: "US", currency: 1, approved }
    }

    #[tokio::test]
    async fn prepares_without_paying() {
        let mut steam = steam(&[]).await;
        assert_eq!(steam.checkout.token().await.unwrap(), "TOKEN");
        let prepared = steam.prepare(None).await.unwrap();
        assert_eq!((prepared.transaction.as_str(), prepared.total), ("9001", 1499));
        assert_eq!(steam.count("finalizetransaction"), 0);

        let add = steam.request("AddPackages");
        assert!(add.starts_with("POST /IShoppingCartService/AddPackages/v1/?access_token=TOKEN "));
        let (_, form) = url::form_urlencoded::parse(add.split("\r\n\r\n").nth(1).unwrap().as_bytes()).next().unwrap();
        let input: Value = serde_json::from_str(&form).unwrap();
        assert_eq!(input["cart_items"][0]["costwhenadded"], json!({"amount": 1999, "currencycode": 1}));
        assert_eq!((&input["gidshoppingcart"], &input["store_country_code"]), (&json!("555"), &json!("US")));

        let init = steam.request("inittransaction");
        assert!(init.contains("steamLoginSecure=x; sessionid=sid-1"));
        for pair in
            ["gidShoppingCart=555", "PaymentMethod=steamaccount", "sessionid=sid-1", "Country=US", "CardNumber="]
        {
            assert!(init.contains(pair), "{pair}");
        }
    }

    /// 地址和参数、要紧的请求头、正文;参数不管顺序,其中的 JSON 也解开了比。
    #[derive(Debug, PartialEq)]
    struct Sent {
        line: String,
        query: Vec<(String, Value)>,
        headers: Vec<(String, String)>,
        form: Vec<(String, Value)>,
    }

    impl Sent {
        fn new(method: &str, url: &str, headers: impl Iterator<Item = (String, String)>, body: &str) -> Self {
            let fields = |text: &str| {
                let fields = url::form_urlencoded::parse(text.as_bytes());
                let mut fields: Vec<(String, Value)> = fields
                    .map(|(name, value)| {
                        let json = value.starts_with('{').then(|| serde_json::from_str(&value).unwrap());
                        (name.into_owned(), json.unwrap_or_else(|| json!(value)))
                    })
                    .collect();
                fields.sort_by(|one, other| one.0.cmp(&other.0));
                fields
            };
            let kept = ["cookie", "origin", "referer", "content-type"];
            let mut headers: Vec<_> = headers
                .map(|(name, value)| (name.to_lowercase(), value))
                .filter(|(name, _)| kept.contains(&name.as_str()))
                .collect();
            headers.sort();
            let (path, query) = url.split_once('?').unwrap_or((url, ""));
            Self { line: format!("{method} {path}"), query: fields(query), headers, form: fields(body) }
        }
    }

    /// 同样的输入,发出去的东西和网页版的一样(data/test/record-web-requests.mjs 录的)。
    #[tokio::test]
    async fn buying_is_sent_like_the_web_version() {
        let package = |id: u32| {
            let price = json!({"final": id * 100, "currency": "CNY"});
            ok(&json!({id.to_string(): {"success": true, "data": {"name": "x", "price": price}}}))
        };
        let items = json!([{"packageid": 10}, {"packageid": 20}]);
        let price = json!({"success": 1, "base": "1999", "discount": 500, "tax": 0, "currencycode": 23});
        let mut steam = steam(&[
            ("ajaxgetasyncconfig", vec![ok(&json!({"data": {"webapi_token": "TOK+/="}}))]),
            ("packagedetails", vec![package(10), package(20)]),
            ("AddPackages", vec![ok(&json!({"response": {"contents": {"lineitems": items}}}))]),
            ("getfinalprice", vec![ok(&price)]),
        ])
        .await;
        let cookies = "steamLoginSecure=7656%7C%7Cabc; sessionid=0123456789abcdef01234567";
        let real = Checkout::new(None, cookies).unwrap().sites;
        let base = steam.checkout.sites.store.clone();
        steam.checkout = Checkout::new(None, cookies).unwrap();
        steam.checkout.sites =
            Sites { store: format!("{base}/s"), api: format!("{base}/a"), checkout: format!("{base}/c") };
        let token = steam.checkout.token().await.unwrap();
        let order = Order { packages: &[10, 20], country: "CN", currency: 23, approved: Some(1499) };
        let prepared = steam.checkout.prepare(&token, &order).await.unwrap();
        assert_eq!(steam.checkout.pay(prepared).await, Paid::Done);

        let to_real = |text: &str| {
            text.replace(&format!("{base}/s"), &real.store)
                .replace(&format!("{base}/a"), &real.api)
                .replace(&format!("{base}/c"), &real.checkout)
        };
        let ours: Vec<Sent> = steam
            .seen
            .lock()
            .unwrap()
            .iter()
            .map(|text| {
                let (head, body) = text.split_once("\r\n\r\n").unwrap();
                let mut lines = head.lines();
                let mut first = lines.next().unwrap().split(' ');
                let (method, path) = (first.next().unwrap(), first.next().unwrap());
                let headers = lines.filter_map(|line| line.split_once(": "));
                let headers = headers.map(|(name, value)| (name.to_owned(), to_real(value)));
                Sent::new(method, &to_real(&format!("{base}{path}")), headers, body)
            })
            .collect();

        let web: Value = serde_json::from_str(include_str!("../data/test/web-requests.json")).unwrap();
        let web: Vec<Sent> = web["http"]
            .as_array()
            .unwrap()
            .iter()
            .map(|request| {
                let text = |name: &str| request[name].as_str().unwrap();
                let headers = request["headers"].as_object().unwrap().iter();
                let headers = headers.map(|(name, value)| (name.clone(), value.as_str().unwrap().to_owned()));
                Sent::new(text("method"), text("url"), headers, text("body"))
            })
            .collect();

        // 查价格有意不一样:网页版一次查几个,Steam 不给;这里一个个查
        let is_price = |sent: &Sent| sent.line.ends_with("/api/packagedetails");
        let prices: Vec<&Sent> = ours.iter().filter(|sent| is_price(sent)).collect();
        assert_eq!(prices.len(), 2);
        let rest = |all: Vec<Sent>| all.into_iter().filter(|sent| !is_price(sent)).collect::<Vec<_>>();
        let (ours, web) = (rest(ours), rest(web));
        assert_eq!((ours.len(), web.len()), (8, 8));
        for (ours, web) in ours.iter().zip(&web) {
            assert_eq!(ours, web);
        }
    }

    #[tokio::test]
    async fn pays_once_and_waits_for_the_result() {
        let steam = steam(&[(
            "transactionstatus",
            vec![ok(&json!({"success": 22})), String::new(), ok(&json!({"success": 1, "purchaseresultdetail": 0}))],
        )])
        .await;
        let prepared = steam.prepare(Some(1499)).await.unwrap();
        assert_eq!(steam.checkout.pay(prepared).await, Paid::Done, "中间断一次不算完");
        assert_eq!((steam.count("finalizetransaction"), steam.count("transactionstatus")), (1, 3));
        assert!(steam.request("finalizetransaction").contains("transid=9001"));
    }

    /// 付款发出去之后断网、超时、一直没结果,都不能说失败,也不能再付一次。
    #[tokio::test]
    async fn a_lost_answer_is_not_a_failure() {
        let pending = ok(&json!({"success": 22}));
        for (finalize, status) in [
            (String::new(), String::new()),
            (String::new(), pending.clone()),
            (ok(&json!({"success": 2})), pending),
            (ok(&json!({"success": 22})), "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n".to_owned()),
        ] {
            let steam = steam(&[("finalizetransaction", vec![finalize]), ("transactionstatus", vec![status])]).await;
            let prepared = steam.prepare(Some(1499)).await.unwrap();
            assert!(matches!(steam.checkout.pay(prepared).await, Paid::Unsure(_)));
            assert_eq!((steam.count("finalizetransaction"), steam.count("transactionstatus")), (1, POLLS));
        }
        // 付款的回复丢了,但查到买成了
        let steam = steam(&[("finalizetransaction", vec![String::new()])]).await;
        let prepared = steam.prepare(Some(1499)).await.unwrap();
        assert_eq!(steam.checkout.pay(prepared).await, Paid::Done);
        assert_eq!(steam.checkout.check("9001").await, Paid::Done);
        assert_eq!(steam.count("finalizetransaction"), 1);
    }

    #[tokio::test]
    async fn refusals_are_explained() {
        let owned = vec![ok(&json!({"success": 2, "purchaseresultdetail": 9}))];
        let one = steam(&[("transactionstatus", owned.clone())]).await;
        let prepared = one.prepare(Some(1499)).await.unwrap();
        assert_eq!(one.checkout.pay(prepared).await, Paid::Failed("已拥有该商品（代码 9）".into()));

        let poor = json!({"subtotal": {"amount_in_cents": 1999, "formatted_amount": "$19.99"}, "wallet_balance": {"amount_in_cents": 100}});
        let poor = vec![ok(&json!({"response": {"estimated_totals": poor}}))];
        for (path, reply, reason) in [
            ("ValidateCart", poor, "余额不足：要 $19.99，钱包里有 1.00"),
            ("CreateNewShoppingCart", vec![ok(&json!({"response": {}}))], "新建购物车失败"),
            ("AddPackages", vec![ok(&json!({"response": {}}))], "加入购物车失败"),
            ("inittransaction", owned, "建交易失败：已拥有该商品"),
            ("getfinalprice", vec![ok(&json!({"success": 8}))], "没查到最终价"),
        ] {
            let steam = steam(&[(path, reply)]).await;
            let error = steam.prepare(Some(1999)).await.unwrap_err();
            assert!(error.contains(reason), "{path}: {error}");
            assert_eq!(steam.count("finalizetransaction"), 0);
        }
        // 余额查不到不拦
        let steam = steam(&[("ValidateCart", vec![String::new()])]).await;
        assert!(steam.prepare(None).await.is_ok());
    }

    #[test]
    fn the_cart_must_hold_exactly_what_was_chosen() {
        let cart = |ids: &[i64]| ids.iter().map(|id| json!({"packageid": id})).collect::<Vec<_>>();
        assert!(check_cart(&cart(&[20, 10]), &[10, 20]).is_ok());
        assert!(check_cart(&[json!({})], &[10]).is_ok(), "没写编号时只数个数");
        assert!(check_cart(&cart(&[10]), &[10, 20]).is_err());
        assert!(check_cart(&cart(&[10, 30]), &[10, 20]).unwrap_err().contains("30"));
        assert!(check_cart(&cart(&[10, 10]), &[10]).is_err());
        assert!(check_cart(&[json!({"packageid": 10, "quantity": 2})], &[10]).is_err());
    }

    #[test]
    fn the_final_price_must_be_what_was_approved() {
        let check = |price: Value, approved| check_price(&price, &order(approved));
        let price = |base: i64, tax: i64| json!({"base": base, "discount": 0, "tax": tax, "currencycode": 1});
        assert_eq!(check(price(1499, 0), Some(1499)), Ok(1499));
        assert_eq!(check(price(999, 0), Some(1499)), Ok(999), "便宜了可以买");
        assert_eq!(check(price(1499, 120), Some(1499)), Ok(1619), "美国另加税");
        assert!(check(price(1500, 0), Some(1499)).unwrap_err().contains("15.00"));
        assert!(check(price(1499, 900), Some(1499)).is_err());
        assert!(check(json!({"base": 1499, "currencycode": 23}), Some(1499)).is_err());
        assert!(check(json!({"base": 1499, "importfee": 5}), Some(1499)).is_err());
        assert!(check(json!({}), Some(1499)).is_err());
        assert_eq!(check(price(5000, 0), None), Ok(5000), "试运行只报价格");
    }

    #[tokio::test]
    async fn the_store_hands_out_cookies_first() {
        let first = "HTTP/1.1 302 Found\r\nLocation: /pointssummary/ajaxgetasyncconfig\r\nSet-Cookie: browserid=77; path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let token = ok(&json!({"data": {"webapi_token": "T"}}));
        let mut one = steam(&[("ajaxgetasyncconfig", vec![first.to_owned(), token])]).await;
        assert_eq!(one.checkout.token().await.unwrap(), "T");
        one.prepare(None).await.unwrap();
        assert!(one.request("inittransaction").contains("browserid=77"));

        let away = "HTTP/1.1 302 Found\r\nLocation: https://example.com/\r\nContent-Length: 0\r\n\r\n";
        let mut two = steam(&[("ajaxgetasyncconfig", vec![away.to_owned()])]).await;
        assert!(two.checkout.token().await.is_err(), "cookie 不能发给别的网站");
    }

    /// CS2 优先(54029)报错的那种情况:商店不认旧登录,换新的再取,购物车和交易只建一次。
    #[tokio::test]
    async fn an_old_login_is_renewed_before_anything_is_bought() {
        let old = steam(&[("ajaxgetasyncconfig", vec![ok(&json!("首页"))])]).await;
        let new = steam(&[]).await;
        let seen = Arc::clone(&new.seen);
        let mut fresh = new.checkout;
        fresh.put_cookie("sessionid=sid-2");
        let (checkout, token) = old.checkout.sign_in(async |_| Some(fresh)).await.unwrap();
        assert_eq!(token, "TOKEN");
        let prepared = checkout.prepare(&token, &order(Some(1499))).await.unwrap();
        assert_eq!(checkout.pay(prepared).await, Paid::Done);
        assert_eq!(old.seen.lock().unwrap().len(), 1, "旧登录只问过一次令牌");
        let count = |path: &str| seen.lock().unwrap().iter().filter(|text| text.contains(path)).count();
        assert_eq!((count("/inittransaction/ "), count("/finalizetransaction/ ")), (1, 1));
        assert_eq!(count("gidShoppingCart=555"), 1);
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|text| text.ends_with("sessionid=sid-2") || text.contains("sessionid=sid-2&"))
        );

        let refused = steam(&[("ajaxgetasyncconfig", vec![ok(&json!({}))])]).await;
        let error = refused.checkout.sign_in(async |_| None).await.err().unwrap();
        assert!(error.contains("请重新登录"), "{error}");
    }

    #[test]
    fn a_live_login_cookie_has_a_token() {
        let token = |expires: i64| {
            let claims = URL_SAFE_NO_PAD.encode(json!({"exp": expires}).to_string());
            let cookie = format!("steamLoginSecure=7656%7C%7Ch.{claims}.s; sessionid=1");
            Checkout::new(None, &cookie).unwrap().cookie_token()
        };
        assert!(token(totp::now() + 100).unwrap().starts_with("h."));
        assert_eq!(token(1000), None);
        assert_eq!(Checkout::new(None, "steamLoginSecure=x").unwrap().cookie_token(), None);
    }

    #[tokio::test]
    async fn packages_are_described() {
        let one = steam(&[]).await;
        let package = one.checkout.package(10, "US").await.unwrap();
        assert_eq!((package.name.as_str(), package.app, package.price, package.discount), ("游戏", 730, 1999, 10));
        assert!(package.available && one.request("packagedetails").contains("packageids=10&cc=US&l=schinese"));
        assert!(one.checkout.package(11, "US").await.is_err(), "回的不是要的这个");
        let free = vec![ok(&json!({"1": {"success": true, "data": {"is_free_license": true}}}))];
        let free = steam(&[("packagedetails", free)]).await.checkout.package(1, "US").await.unwrap();
        assert_eq!((free.name.as_str(), free.price, free.available), ("subid 1", 0, true));
    }
}
