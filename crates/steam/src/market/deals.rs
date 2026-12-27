//! 市场成交记录(网页上的「我的市场历史」)。

use serde_json::Value;

use super::{COMMUNITY, Goods, Market, MarketError, count, currency, failed, is_true, number, text};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DealKind {
    Sold,
    Bought,
    Listed,
    Cancelled,
    #[default]
    Other,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Deal {
    pub kind: DealKind,
    /// 秒
    pub time: i64,
    pub goods: Goods,
    /// 卖出是到手,买入是实付,上架和下架是挂的买家价
    pub price: Option<i64>,
    pub currency: i64,
    /// 对方的昵称,没有就是 SteamID
    pub partner: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DealPage {
    pub total: u32,
    /// 新的在前
    pub deals: Vec<Deal>,
}

fn deal(event: &Value, json: &Value) -> Deal {
    let kind = match number(&event["event_type"]) {
        Some(1) => DealKind::Listed,
        Some(2) => DealKind::Cancelled,
        Some(3) => DealKind::Sold,
        Some(4) => DealKind::Bought,
        _ => DealKind::Other,
    };
    let listing_id = text(&event["listingid"]);
    let listing = &json["listings"][&listing_id];
    let purchase = &json["purchases"][format!("{listing_id}_{}", text(&event["purchaseid"]))];
    let traded = matches!(kind, DealKind::Sold | DealKind::Bought);
    let amount = |value: &Value| number(value).unwrap_or(0);
    let (price, paid_in) = if purchase.is_object() && traded {
        let paid = amount(&purchase["paid_amount"]);
        if kind == DealKind::Sold {
            let received = number(&purchase["received_amount"]).unwrap_or(paid);
            let id = &purchase["received_currencyid"];
            (Some(received), if id.is_null() { &purchase["currencyid"] } else { id })
        } else {
            (Some(paid + amount(&purchase["paid_fee"])), &purchase["currencyid"])
        }
    } else if listing.is_object() {
        let price = number(&listing["price"]).filter(|price| *price > 0);
        let receive = price.unwrap_or_else(|| amount(&listing["original_price"]));
        let fee = if kind == DealKind::Sold { 0 } else { amount(&listing["fee"]) };
        (Some(receive + fee), &listing["currencyid"])
    } else {
        (None, &Value::Null)
    };
    let partner = [&purchase["persona_actor"], &event["steamid_actor"], &purchase["steamid_purchaser"]];
    let asset = if purchase["asset"].is_object() { &purchase["asset"] } else { &listing["asset"] };
    Deal {
        kind,
        time: amount(&event["time_event"]),
        goods: Goods::of(asset, &json["assets"]),
        price,
        currency: currency(paid_in),
        partner: partner.into_iter().map(text).find(|name| traded && !name.is_empty()).unwrap_or_default(),
    }
}

fn page(json: &Value) -> DealPage {
    let deals = json["events"].as_array().into_iter().flatten().map(|event| deal(event, json)).collect();
    DealPage { total: count(&json["total_count"]), deals }
}

impl Market {
    /// 从第 `start` 条起的一页,`size` 最多 100。
    pub async fn deals(&self, start: u32, size: u32) -> Result<DealPage, MarketError> {
        let (start, size) = (start.to_string(), size.to_string());
        let query = [("query", ""), ("start", &start), ("count", &size), ("norender", "1")];
        let json = self.get("/market/myhistory/render/", &query, &format!("{COMMUNITY}/market/")).await?.json()?;
        if !is_true(&json["success"]) {
            return Err(failed(format!("Steam 没给成交记录（success={}）", json["success"])));
        }
        Ok(page(&json))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::tests::{ok, steam};
    use super::*;

    #[tokio::test]
    async fn every_kind_of_event() {
        let asset = |id: &str| json!({"appid": 730, "contextid": "2", "id": id});
        let json = json!({
            "success": true, "total_count": 42,
            "assets": {"730": {"2": {
                "9001": {"market_hash_name": "AK-47 | Redline (Field-Tested)", "name": "AK 红线"},
                "9100": {"market_hash_name": "Kilowatt Case", "name": "千瓦武器箱"}}}},
            "events": [
                {"listingid": "5001", "purchaseid": "8001", "event_type": 3, "time_event": 1_763_001_000, "steamid_actor": "7656"},
                {"listingid": "5009", "purchaseid": "8009", "event_type": 4, "time_event": 1_763_000_900, "steamid_actor": "7657"},
                {"listingid": "5003", "event_type": 2, "time_event": 1_763_000_500, "steamid_actor": "7658"},
                {"listingid": "5001", "event_type": 1, "time_event": 1_763_000_000},
                {"listingid": "5004", "event_type": 9, "time_event": 1}],
            "listings": {
                "5001": {"price": 870, "fee": 130, "currencyid": "2001", "asset": asset("9001")},
                "5003": {"price": 100, "fee": 15, "currencyid": "2023", "asset": asset("9100")}},
            "purchases": {
                "5001_8001": {"paid_amount": 870, "paid_fee": 130, "currencyid": "2003", "received_amount": 860,
                    "received_currencyid": "2001", "persona_actor": "Buyer", "asset": asset("9001")},
                "5009_8009": {"paid_amount": 200, "paid_fee": 30, "currencyid": "2001", "asset": asset("9100")}},
        });
        let (market, task) = steam(vec![ok(json)]).await;
        let page = market.deals(50, 50).await.unwrap();
        assert!(task.await.unwrap()[0].contains("start=50&count=50&norender=1"));
        assert_eq!(page.total, 42);
        let brief: Vec<_> = page
            .deals
            .iter()
            .map(|one| (one.kind, one.goods.name.as_str(), one.price, one.currency, one.partner.as_str()))
            .collect();
        assert_eq!(
            brief,
            [
                (DealKind::Sold, "AK 红线", Some(860), 1, "Buyer"),
                (DealKind::Bought, "千瓦武器箱", Some(230), 1, "7657"),
                (DealKind::Cancelled, "千瓦武器箱", Some(115), 23, ""),
                (DealKind::Listed, "AK 红线", Some(1000), 1, ""),
                (DealKind::Other, "", None, 0, ""),
            ]
        );
    }
}
