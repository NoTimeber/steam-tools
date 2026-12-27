//! 上架、下架、求购、撤销求购,和账号自己挂着的单子。

use serde_json::Value;

use super::names::listing_url;
use super::{COMMUNITY, Goods, Market, MarketError, count, currency, failed, is_true, number, text};

/// 一页最多 100 条,最多翻几页
const PAGE: u32 = 100;
const PAGES_MAX: u32 = 10;
/// CS2、TF2 的物品都在 2 号库存里
pub(super) const CONTEXT: &str = "2";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListingStatus {
    #[default]
    Active,
    /// 等手机或邮件确认
    ToConfirm,
    /// 交易暂挂期
    OnHold,
}

/// 自己在卖的一件。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    pub id: String,
    pub status: ListingStatus,
    /// `asset_id` 是上架前在库存里的编号
    pub goods: Goods,
    pub buyer_pays: i64,
    pub receive: i64,
    pub currency: i64,
    /// 秒,没有为 0
    pub created_at: i64,
}

/// 自己挂的一张求购单。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuyOrder {
    pub id: String,
    /// 每件的价
    pub price: i64,
    pub quantity: u32,
    pub remaining: u32,
    pub goods: Goods,
}

/// 要上架的一件(或一叠)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sale {
    pub app: u32,
    pub asset_id: u64,
    pub amount: u32,
    /// 每件到手多少
    pub receive: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sold {
    Listed,
    NeedMobile,
    NeedEmail,
    /// Steam 的原话
    Refused(String),
}

/// 挂求购的结果;要手机确认时单子还没真正挂上,确认后要带 `confirmation_id` 再提交一次。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Placed {
    pub order_id: String,
    pub confirmation_id: String,
    pub need_confirm: bool,
}

/// `success` 不是 1 时的意思。
fn refusal(json: &Value, action: &str) -> MarketError {
    let code = number(&json["success"]);
    let message = text(&json["message"]);
    if !message.is_empty() {
        return failed(message);
    }
    failed(match code {
        Some(2) => "Steam 通用错误，稍后再试",
        Some(8) => "参数无效（物品名或价格不对）",
        Some(15 | 21) => return MarketError::NeedLogin,
        Some(16) => "Steam 超时了，先刷新看看有没有挂上再重试",
        Some(20) => "Steam 市场暂时不可用，稍后再试",
        Some(22) => "要在 Steam 手机 App 里确认",
        Some(24) => "钱包余额不够挂这张求购",
        Some(25) => "求购单数量到上限了，先撤掉一些旧的",
        Some(26) => "物品不存在，或不能在市场交易",
        Some(29) => "重复的求购，可能上一单还在处理，稍后再试",
        Some(78) => "已经有这件的求购单了，或和现有的冲突",
        _ => return failed(format!("{action}（success={}）", json["success"])),
    })
}

fn listing(raw: &Value, status: ListingStatus, assets: &Value) -> Option<Listing> {
    let id = text(&raw["listingid"]);
    if id.is_empty() {
        return None;
    }
    let amount = |field: &str| number(&raw[field]).filter(|amount| *amount > 0);
    let receive = amount("price").or_else(|| amount("original_price")).unwrap_or(0);
    let mut goods = Goods::of(&raw["asset"], assets);
    let before = text(&raw["asset"]["unowned_id"]);
    if !before.is_empty() {
        goods.asset_id = before;
    }
    Some(Listing {
        id,
        status,
        goods,
        buyer_pays: receive + amount("fee").unwrap_or(0),
        receive,
        currency: currency(&raw["currencyid"]),
        created_at: number(&raw["time_created"]).unwrap_or(0),
    })
}

fn listings(json: &Value) -> impl Iterator<Item = Listing> {
    let groups = [
        ("listings_to_confirm", ListingStatus::ToConfirm),
        ("listings_on_hold", ListingStatus::OnHold),
        ("listings", ListingStatus::Active),
    ];
    groups.into_iter().flat_map(move |(field, status)| {
        json[field].as_array().into_iter().flatten().filter_map(move |raw| listing(raw, status, &json["assets"]))
    })
}

fn buy_order(raw: &Value) -> Option<BuyOrder> {
    let about = &raw["description"];
    let quantity = count(&raw["quantity"]);
    let order = BuyOrder {
        id: text(&raw["buy_orderid"]),
        price: number(&raw["price"]).unwrap_or(0),
        quantity,
        remaining: if raw["quantity_remaining"].is_null() { quantity } else { count(&raw["quantity_remaining"]) },
        goods: Goods::of(about, &Value::Null),
    };
    (!order.id.is_empty()).then_some(order)
}

impl Market {
    async fn my_page(&self, start: u32) -> Result<Value, MarketError> {
        let (start, size) = (start.to_string(), PAGE.to_string());
        let query = [("norender", "1"), ("start", &start), ("count", &size)];
        let referer = format!("{COMMUNITY}/market/");
        let json = self.get("/market/mylistings/", &query, &referer).await?.json()?;
        if is_true(&json["success"]) { Ok(json) } else { Err(refusal(&json, "Steam 没给在售和求购")) }
    }

    /// 我的在售,含待确认和暂挂的。
    pub async fn listings(&self) -> Result<Vec<Listing>, MarketError> {
        let mut found: Vec<Listing> = Vec::new();
        for page in 0..PAGES_MAX {
            let json = self.my_page(page * PAGE).await?;
            for listing in listings(&json) {
                // 待确认和暂挂的每页都有
                if !found.iter().any(|known| known.id == listing.id) {
                    found.push(listing);
                }
            }
            let here = json["listings"].as_array().map_or(0, Vec::len);
            let total = [&json["total_count"], &json["num_active_listings"]].into_iter().find(|value| !value.is_null());
            if here == 0 || (page + 1) * PAGE >= total.map_or(0, count) {
                break;
            }
        }
        Ok(found)
    }

    /// 等手机确认的那几件。
    pub async fn to_confirm(&self) -> Result<Vec<Listing>, MarketError> {
        let json = self.my_page(0).await?;
        Ok(listings(&json).filter(|listing| listing.status == ListingStatus::ToConfirm).collect())
    }

    pub async fn buy_orders(&self) -> Result<Vec<BuyOrder>, MarketError> {
        let json = self.my_page(0).await?;
        Ok(json["buy_orders"].as_array().into_iter().flatten().filter_map(buy_order).collect())
    }

    /// 上架一件。
    pub async fn sell(&self, sale: &Sale) -> Result<Sold, MarketError> {
        let [app, asset, amount, price] =
            [sale.app.to_string(), sale.asset_id.to_string(), sale.amount.to_string(), sale.receive.to_string()];
        let form = [
            ("appid", app.as_str()),
            ("contextid", CONTEXT),
            ("assetid", &asset),
            ("amount", &amount),
            ("price", &price),
        ];
        let referer = format!("{COMMUNITY}/profiles/{}/inventory/", self.steam_id);
        let reply = self.post("/market/sellitem/", &form, &referer).await?;
        let json = reply.json()?;
        if !is_true(&json["success"]) || number(&json["success"]).is_some_and(|code| code != 1) {
            let message = text(&json["message"]);
            return Ok(Sold::Refused(if message.is_empty() {
                format!("Steam 不让上架（{}）", reply.summary())
            } else {
                message
            }));
        }
        Ok(if is_true(&json["needs_email_confirmation"]) {
            Sold::NeedEmail
        } else if is_true(&json["needs_mobile_confirmation"]) || is_true(&json["requires_confirmation"]) {
            Sold::NeedMobile
        } else {
            Sold::Listed
        })
    }

    /// 下架一件。
    pub async fn remove_listing(&self, id: &str) -> Result<(), MarketError> {
        let reply = self.post(&format!("/market/removelisting/{id}"), &[], &format!("{COMMUNITY}/market/")).await?;
        if reply.status.is_success() && reply.text.trim().is_empty() {
            return Ok(());
        }
        let json = reply.json()?;
        // 成功时回的是 []
        if !reply.status.is_success() || json["success"].as_bool() == Some(false) {
            let message = text(&json["message"]);
            let reason = if message.is_empty() { reply.summary() } else { message };
            return Err(failed(format!("{reason}，可能已经卖出或下架了，刷新看看")));
        }
        Ok(())
    }

    /// 挂一张求购单。`confirmation` 是手机确认后重新提交时要带的编号。
    pub async fn place_order(
        &self,
        app: u32,
        name: &str,
        wallet_currency: i64,
        (price, quantity): (i64, u32),
        confirmation: &str,
    ) -> Result<Placed, MarketError> {
        if wallet_currency <= 0 || price <= 0 || quantity == 0 {
            return Err(failed("币种、价格或数量不对，没有提交"));
        }
        let [wallet_currency, app_id, total, quantity] =
            [wallet_currency, app.into(), price * i64::from(quantity), quantity.into()].map(|value| value.to_string());
        let mut form = vec![
            ("currency", wallet_currency.as_str()),
            ("appid", &app_id),
            ("market_hash_name", name),
            ("price_total", &total),
            ("quantity", &quantity),
            ("billing_state", ""),
            ("save_my_address", "0"),
        ];
        if !confirmation.is_empty() {
            form.push(("confirmation", confirmation));
        }
        // Referer 不是这件商品的页面会被拒绝
        let json = self.post("/market/createbuyorder/", &form, &listing_url(app, name)).await?.json()?;
        let code = number(&json["success"]);
        // 22 是等手机确认
        if !matches!(code, Some(1 | 22)) {
            return Err(refusal(&json, "没挂上"));
        }
        let confirmation_id = text(&json["confirmation"]["confirmation_id"]);
        let flags = ["need_confirmation", "needs_mobile_confirmation", "mobile_confirmation_required"];
        Ok(Placed {
            order_id: text(&json["buy_orderid"]),
            need_confirm: code == Some(22)
                || !confirmation_id.is_empty()
                || flags.iter().any(|flag| is_true(&json[*flag])),
            confirmation_id,
        })
    }

    pub async fn cancel_order(&self, id: &str) -> Result<(), MarketError> {
        let referer = format!("{COMMUNITY}/market/");
        let json = self.post("/market/cancelbuyorder/", &[("buy_orderid", id)], &referer).await?.json()?;
        if number(&json["success"]) == Some(1) { Ok(()) } else { Err(refusal(&json, "没撤掉")) }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::CS2;
    use super::super::tests::{ok, steam};
    use super::*;

    fn mine() -> Value {
        json!({
            "success": true, "total_count": 1, "num_active_listings": 1,
            "assets": {"730": {"2": {"9001": {
                "market_hash_name": "AK-47 | Redline (Field-Tested)", "name": "AK-47 | 红线 (久经沙场)", "icon_url": "abc"}}}},
            "listings": [{
                "listingid": "5001", "time_created": 1_763_000_000, "price": 870, "fee": 130, "currencyid": "2001",
                "asset": {"appid": 730, "contextid": "2", "id": "9001", "unowned_id": "101"}}],
            "listings_on_hold": [],
            "listings_to_confirm": [{
                "listingid": "5002", "price": 100, "fee": 15, "currencyid": 2023,
                "asset": {"appid": 730, "contextid": "2", "id": "9002", "unowned_id": "103",
                    "market_hash_name": "Kilowatt Case", "name": "千瓦武器箱", "icon_url": "https://x/y.png"}}],
            "buy_orders": [
                {"buy_orderid": "1", "price": "300", "quantity": "3", "quantity_remaining": "2",
                    "description": {"appid": 730, "market_hash_name": "AK", "name": "红线"}},
                {"buy_orderid": 2, "price": 5, "quantity": 1, "description": {"appid": "440", "name": "Key"}},
                {"price": 1}],
        })
    }

    #[tokio::test]
    async fn reads_listings_and_orders() {
        let (market, task) = steam(vec![ok(mine()), ok(mine())]).await;
        let found = market.listings().await.unwrap();
        let brief: Vec<_> = found
            .iter()
            .map(|one| {
                (one.id.as_str(), one.status, one.goods.asset_id.as_str(), one.buyer_pays, one.receive, one.currency)
            })
            .collect();
        assert_eq!(
            brief,
            [
                ("5002", ListingStatus::ToConfirm, "103", 115, 100, 23),
                ("5001", ListingStatus::Active, "101", 1000, 870, 1)
            ]
        );
        let goods = &found[1].goods;
        assert_eq!(
            (goods.name.as_str(), goods.market_name.as_str()),
            ("AK-47 | 红线 (久经沙场)", "AK-47 | Redline (Field-Tested)")
        );
        assert_eq!(goods.icon, "https://community.steamstatic.com/economy/image/abc/96fx96f");
        assert_eq!(found[0].goods.icon, "https://x/y.png");

        let orders = market.buy_orders().await.unwrap();
        let brief: Vec<_> = orders
            .iter()
            .map(|one| {
                (one.id.as_str(), one.price, one.quantity, one.remaining, one.goods.app, one.goods.market_name.as_str())
            })
            .collect();
        assert_eq!(brief, [("1", 300, 3, 2, 730, "AK"), ("2", 5, 1, 1, 440, "Key")]);
        assert!(task.await.unwrap()[0].starts_with("GET /market/mylistings/?norender=1&start=0&count=100 "));
    }

    #[tokio::test]
    async fn turns_the_page_while_there_are_more() {
        let page = |id: u32| {
            json!({"success": true, "total_count": 101, "listings": [{"listingid": id, "price": 1, "asset": {}}],
                "listings_to_confirm": [{"listingid": "9", "price": 1, "asset": {}}]})
        };
        let (market, task) = steam(vec![ok(page(1)), ok(page(2))]).await;
        let found = market.listings().await.unwrap();
        assert_eq!(found.iter().map(|one| one.id.as_str()).collect::<Vec<_>>(), ["9", "1", "2"]);
        assert!(task.await.unwrap()[1].contains("start=100"));
    }

    #[tokio::test]
    async fn sells_and_removes() {
        let refused = json!({"success": false, "message": "You already have a listing for this item."});
        let (market, task) = steam(vec![
            ok(json!({"success": true, "requires_confirmation": 1, "needs_mobile_confirmation": true})),
            ok(json!({"success": true, "requires_confirmation": 1, "needs_email_confirmation": true})),
            ok(json!({"success": true, "requires_confirmation": 0})),
            (502, refused.to_string()),
            (200, "[]".into()),
            (400, "null".into()),
        ])
        .await;
        let sale = Sale { app: CS2, asset_id: 101, amount: 1, receive: 870 };
        assert_eq!(market.sell(&sale).await, Ok(Sold::NeedMobile));
        assert_eq!(market.sell(&sale).await, Ok(Sold::NeedEmail));
        assert_eq!(market.sell(&sale).await, Ok(Sold::Listed));
        assert_eq!(market.sell(&sale).await, Ok(Sold::Refused("You already have a listing for this item.".into())));
        assert_eq!(market.remove_listing("5001").await, Ok(()));
        assert!(market.remove_listing("5001").await.is_err());
        let seen = task.await.unwrap();
        assert!(
            seen[0]
                .to_lowercase()
                .contains("referer: https://steamcommunity.com/profiles/76561190000000001/inventory/")
        );
        assert!(seen[0].ends_with("sessionid=sid&appid=730&contextid=2&assetid=101&amount=1&price=870"));
        assert!(seen[4].starts_with("POST /market/removelisting/5001 ") && seen[4].ends_with("\r\n\r\nsessionid=sid"));
    }

    #[tokio::test]
    async fn places_orders_and_explains_refusals() {
        let (market, task) = steam(vec![
            ok(json!({"success": 22, "need_confirmation": true, "confirmation": {"confirmation_id": "555"}})),
            ok(json!({"success": 1, "buy_orderid": 777})),
            ok(json!({"success": 25})),
            ok(json!({"success": 21})),
            ok(json!({"success": 99})),
            ok(json!({"success": 16, "message": "你已有求购"})),
        ])
        .await;
        let place = |confirmation| market.place_order(CS2, "AK | 红线", 23, (100, 3), confirmation);
        let waiting = Placed { confirmation_id: "555".into(), need_confirm: true, ..Placed::default() };
        assert_eq!(place("").await, Ok(waiting));
        assert_eq!(place("555").await, Ok(Placed { order_id: "777".into(), ..Placed::default() }));
        assert!(place("").await.unwrap_err().to_string().contains("到上限"));
        assert_eq!(place("").await, Err(MarketError::NeedLogin));
        assert_eq!(place("").await, Err(failed("没挂上（success=99）")));
        assert_eq!(place("").await, Err(failed("你已有求购")));
        assert!(market.place_order(CS2, "X", 23, (0, 1), "").await.is_err(), "价格是 0 不发请求");
        let seen = task.await.unwrap();
        assert_eq!(seen.len(), 6);
        assert!(seen[0].contains(
            "sessionid=sid&currency=23&appid=730&market_hash_name=AK+%7C+%E7%BA%A2%E7%BA%BF&price_total=300&quantity=3"
        ));
        assert!(!seen[0].contains("&confirmation="));
        assert!(seen[1].ends_with("&confirmation=555"));
    }
}
