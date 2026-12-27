//! CS2、TF2 库存:以社区库存为准(中文名、标签、能否交易和上架),磨损和交易冷却用 GC 的补上。

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, NaiveDate, NaiveDateTime};
use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::Value;

use crate::cs2::Extras;
use crate::transport::Proxy;
use crate::web;

const COMMUNITY: &str = "https://steamcommunity.com";
const ICONS: &str = "https://community.steamstatic.com/economy/image/";
/// 列表里的小图
const ICON_SIZE: &str = "/96fx96f";
const PAGE_SIZE: &str = "2000";
const MAX_PAGES: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InventoryError {
    #[error("Steam 网页登录已失效，请重新登录这个账号")]
    NeedLogin,
    #[error("Steam 库存接口限流，过几分钟再试，或给这个账号换个代理")]
    RateLimited,
    #[error("库存读取失败：{0}")]
    Failed(String),
}

fn failed(text: impl Into<String>) -> InventoryError {
    InventoryError::Failed(text.into())
}

/// 筛选用的分类。基础武器、探员、音乐盒这些不归类,只在“全部”里。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    Skin,
    Case,
    Sticker,
    Graffiti,
    Tool,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Self::Skin => "武器皮肤",
            Self::Case => "武器箱",
            Self::Sticker => "印花",
            Self::Graffiti => "涂鸦",
            Self::Tool => "工具",
        }
    }

    /// 按 Steam 的类型标签分。
    fn of(type_tag: &str, name: &str) -> Option<Self> {
        match type_tag.strip_prefix("CSGO_Type_")? {
            "WeaponCase" => Some(Self::Case),
            "Spray" => Some(Self::Graffiti),
            "Sticker" => Some(Self::Sticker),
            "Tool" => Some(Self::Tool),
            "Pistol" | "SMG" | "Rifle" | "Shotgun" | "Machinegun" | "SniperRifle" | "Knife" | "Hands" | "Gloves" => {
                // 没有涂装的基础武器不算皮肤
                name.contains('|').then_some(Self::Skin)
            }
            _ => None,
        }
    }
}

/// 同一种物品共有的部分。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct About {
    pub name: String,
    /// 英文市场名
    pub market_name: String,
    pub kind: String,
    pub category: Option<Category>,
    /// 收藏品
    pub collection: String,
    pub rarity: String,
    pub rarity_rgb: Option<u32>,
    pub exterior: String,
    /// 小图地址,没有为空
    pub icon: String,
    pub tradable: bool,
    pub marketable: bool,
    /// 说明文字里写的交易冷却截止时间(秒)
    pub tradable_after: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub app: u32,
    pub asset_id: u64,
    pub about: Arc<About>,
    pub amount: u32,
    /// 交易冷却到什么时候(秒)
    pub tradable_after: Option<i64>,
    pub wear: Option<f32>,
    pub seed: Option<u32>,
}

impl Item {
    /// 同名的算一堆。
    pub fn stack_key(&self) -> &str {
        if self.about.market_name.is_empty() { &self.about.name } else { &self.about.market_name }
    }

    /// Steam 市场里这种物品的页面;不能上架的没有。
    pub fn market_url(&self) -> Option<String> {
        let name = &self.about.market_name;
        (self.about.marketable && !name.is_empty()).then(|| {
            let mut url = url::Url::parse(COMMUNITY).expect("固定地址");
            url.path_segments_mut().expect("固定地址").extend(["market", "listings", &self.app.to_string(), name]);
            url.into()
        })
    }

    /// 现在能上架市场:Steam 说可以,也不在冷却。
    pub fn can_sell(&self, now: i64) -> bool {
        self.about.marketable && !self.about.market_name.is_empty() && self.tradable_after.is_none_or(|at| at <= now)
    }

    pub fn inventory_url(&self, steam_id: &str) -> String {
        format!("{COMMUNITY}/profiles/{steam_id}/inventory/#730_2_{}", self.asset_id)
    }
}

/// Steam 的数字有时是字符串。
fn number(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

fn is_true(value: &Value) -> bool {
    value.as_bool().unwrap_or_else(|| number(value) == Some(1))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Page {
    success: Value,
    error: Option<String>,
    assets: Vec<Asset>,
    descriptions: Vec<Description>,
    more_items: Value,
    last_assetid: Value,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Asset {
    assetid: Value,
    classid: String,
    instanceid: String,
    amount: Value,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Description {
    classid: String,
    instanceid: String,
    name: Option<String>,
    market_name: Option<String>,
    market_hash_name: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    icon_url: Option<String>,
    tradable: Value,
    marketable: Value,
    tags: Vec<Tag>,
    cache_expiration: Value,
    item_expiration: Value,
    owner_descriptions: Value,
    descriptions: Value,
    fraudwarnings: Value,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Tag {
    category: String,
    internal_name: String,
    localized_tag_name: String,
    color: String,
}

impl Description {
    fn about(self) -> About {
        let tradable_after = self.tradable_after();
        let allowed = |value: &Value| number(value) != Some(0) && value.as_bool() != Some(false);
        let tag = |category: &str| self.tags.iter().find(|tag| tag.category == category);
        let label = |category: &str| tag(category).map_or(String::new(), |tag| tag.localized_tag_name.clone());
        let market_name = self.market_hash_name.clone().unwrap_or_default();
        let named = [&self.name, &self.market_name].into_iter().flatten().find(|name| !name.is_empty());
        let name = named.unwrap_or(&market_name).clone();
        let color = tag("Rarity").map(|tag| tag.color.as_str()).filter(|color| color.len() == 6);
        let kind = Some(label("Type")).filter(|label| !label.is_empty());
        About {
            category: tag("Type").and_then(|tag| Category::of(&tag.internal_name, &name)),
            kind: kind.or_else(|| self.kind.clone()).unwrap_or_default(),
            collection: label("ItemSet"),
            rarity: label("Rarity"),
            rarity_rgb: color.and_then(|color| u32::from_str_radix(color, 16).ok()),
            exterior: label("Exterior"),
            icon: match self.icon_url.as_deref() {
                Some(path) if !path.is_empty() => format!("{ICONS}{path}{ICON_SIZE}"),
                _ => String::new(),
            },
            tradable: allowed(&self.tradable),
            marketable: allowed(&self.marketable),
            tradable_after,
            name,
            market_name,
        }
    }

    fn tradable_after(&self) -> Option<i64> {
        let expires = [&self.cache_expiration, &self.item_expiration]
            .into_iter()
            .find_map(|value| Some(DateTime::parse_from_rfc3339(value.as_str()?).ok()?.timestamp()));
        expires.or_else(|| {
            let lines = [&self.owner_descriptions, &self.descriptions, &self.fraudwarnings].into_iter();
            lines.filter_map(Value::as_array).flatten().find_map(|line| {
                let text = line.as_str().or_else(|| line["value"].as_str())?;
                date_in(&without_tags(text))
            })
        })
    }
}

fn without_tags(text: &str) -> String {
    let mut inside = false;
    let kept = text.chars().filter_map(|letter| match letter {
        '<' => {
            inside = true;
            Some(' ')
        }
        '>' if inside => {
            inside = false;
            None
        }
        _ => (!inside).then_some(letter),
    });
    kept.collect()
}

/// 说明文字里的日期(GMT)。要带时刻才认:没有时刻按 0 点算会提前显示成可交易。
fn date_in(text: &str) -> Option<i64> {
    let words = text.replace(['(', ')', '（', '）', ',', ':', '/'], " ");
    let time = if let Some((before, after)) = words.split_once('年') {
        // 2026年10月25日 (7:00:00) GMT
        let year = before.split(|letter: char| !letter.is_ascii_digit()).next_back()?.parse().ok()?;
        let (month, after) = after.split_once('月')?;
        let (day, clock) = after.split_once('日')?;
        let date = NaiveDate::from_ymd_opt(year, month.trim().parse().ok()?, day.trim().parse().ok()?)?;
        at_clock(date, &mut clock.split_whitespace())?
    } else {
        // Tradable After Oct 25, 2026 (7:00:00) GMT
        let (_, after) = words.split_once("After ")?;
        let mut parts = after.split_whitespace();
        let (month, day, year) = (parts.next()?, parts.next()?, parts.next()?);
        at_clock(NaiveDate::parse_from_str(&format!("{month} {day} {year}"), "%b %d %Y").ok()?, &mut parts)?
    };
    Some(time.and_utc().timestamp())
}

fn at_clock<'t>(date: NaiveDate, parts: &mut impl Iterator<Item = &'t str>) -> Option<NaiveDateTime> {
    let (hour, minute) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    date.and_hms_opt(hour, minute, parts.next().and_then(|second| second.parse().ok()).unwrap_or(0))
}

/// 一页的物品,和下一页从哪开始。
fn read_page(app: u32, text: &str, extras: &Extras) -> Result<(Vec<Item>, Option<u64>), InventoryError> {
    let page: Page = serde_json::from_str(text).map_err(|_| failed("Steam 的回应看不懂"))?;
    if !is_true(&page.success) {
        return Err(failed(page.error.unwrap_or_else(|| "Steam 没给库存".to_owned())));
    }
    let abouts: HashMap<(String, String), Arc<About>> = page
        .descriptions
        .into_iter()
        .map(|mut entry| {
            let key = (std::mem::take(&mut entry.classid), std::mem::take(&mut entry.instanceid));
            (key, Arc::new(entry.about()))
        })
        .collect();
    let items = page.assets.into_iter().filter_map(|asset| {
        let asset_id = number(&asset.assetid)?;
        let about = abouts
            .get(&(asset.classid, asset.instanceid))
            .cloned()
            .unwrap_or_else(|| Arc::new(About { name: format!("物品 {asset_id}"), ..About::default() }));
        let extra = extras.get(&asset_id).copied().unwrap_or_default();
        Some(Item {
            app,
            asset_id,
            amount: number(&asset.amount).map_or(1, |amount| amount as u32),
            tradable_after: extra.tradable_after.or(about.tradable_after),
            wear: extra.wear,
            seed: extra.seed,
            about,
        })
    });
    let next = number(&page.last_assetid).filter(|_| is_true(&page.more_items));
    Ok((items.collect(), next))
}

/// 读这个账号在一个游戏里的库存,顺序照 Steam 的(新得到的在前)。
pub async fn fetch(
    app: u32,
    proxy: Option<&Proxy>,
    steam_id: &str,
    cookie: &str,
    extras: &Extras,
) -> Result<Vec<Item>, InventoryError> {
    if steam_id.is_empty() || cookie.is_empty() {
        return Err(InventoryError::NeedLogin);
    }
    let client = web::client(proxy).map_err(|error| failed(web::explain(&error)))?;
    let mut items = Vec::new();
    let mut start = None;
    for _ in 0..MAX_PAGES {
        let mut query = vec![("l", "schinese".to_owned()), ("count", PAGE_SIZE.to_owned())];
        query.extend(start.map(|start: u64| ("start_assetid", start.to_string())));
        let url = url::Url::parse_with_params(&format!("{COMMUNITY}/inventory/{steam_id}/{app}/2"), query)
            .map_err(|_| failed("SteamID 不对"))?;
        let reply = client
            .get(url)
            .header("Accept", "application/json, text/plain, */*")
            .header("Cookie", cookie)
            .header("Referer", format!("{COMMUNITY}/profiles/{steam_id}/inventory/"))
            .send()
            .await
            .map_err(|error| failed(web::explain(&error)))?;
        match reply.status() {
            status if status.is_success() => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(InventoryError::NeedLogin),
            StatusCode::TOO_MANY_REQUESTS => return Err(InventoryError::RateLimited),
            status if status.is_redirection() => return Err(InventoryError::NeedLogin),
            status => return Err(failed(format!("HTTP {}", status.as_u16()))),
        }
        let text = reply.text().await.map_err(|error| failed(web::explain(&error)))?;
        let (found, next) = read_page(app, &text, extras)?;
        items.extend(found);
        start = next;
        if start.is_none() {
            return Ok(items);
        }
    }
    Ok(items)
}

/// 下载物品小图(PNG)。图片在公开的 CDN 上,不带账号的 cookie,也不走代理。
pub async fn icon(client: &reqwest::Client, url: &str) -> Option<Vec<u8>> {
    let reply = client.get(url).send().await.ok()?.error_for_status().ok()?;
    Some(reply.bytes().await.ok()?.to_vec())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::cs2::Extra;

    /// 2026-10-25 07:00 GMT
    const UNLOCK: i64 = 1_792_911_600;

    fn after(description: Value) -> Option<i64> {
        serde_json::from_value::<Description>(description).unwrap().tradable_after()
    }

    #[test]
    fn unlock_dates_are_found() {
        for text in [
            "2026年10月25日 (7:00:00) GMT",
            "<b>可交易/可出售时间：2026 年 10 月 25 日（7:00）GMT</b>",
            "Tradable/Marketable After Oct 25, 2026 (7:00:00) GMT",
        ] {
            let text = text.replace("2026 年 ", "2026年");
            assert_eq!(after(json!({"owner_descriptions": [{"value": " "}, {"value": text}]})), Some(UNLOCK), "{text}");
        }
        assert_eq!(after(json!({"cache_expiration": "2026-10-25T07:00:00Z", "descriptions": ""})), Some(UNLOCK));
        for text in ["2024年哥本哈根锦标赛纪念品", "2026年10月25日", "不是日期", "After dark"] {
            assert_eq!(after(json!({"descriptions": [text]})), None, "{text}");
        }
    }

    #[test]
    fn page_becomes_items() {
        let page = json!({
            "success": 1, "more_items": 1, "last_assetid": "12",
            "assets": [
                {"assetid": "11", "classid": "a", "instanceid": "0", "amount": "1"},
                {"assetid": "12", "classid": "b", "instanceid": "0", "amount": "1"},
                {"assetid": "13", "classid": "gone", "instanceid": "0", "amount": "1"},
            ],
            "descriptions": [
                {"classid": "a", "instanceid": "0", "name": "AK-47 | 红线", "market_hash_name": "AK-47 | Redline (Field-Tested)",
                 "tradable": 1, "marketable": 1, "icon_url": "xyz", "tags": [
                    {"category": "Type", "internal_name": "CSGO_Type_Rifle", "localized_tag_name": "步枪"},
                    {"category": "Rarity", "internal_name": "Rarity_Legendary_Weapon", "localized_tag_name": "保密", "color": "d32ce6"},
                    {"category": "Exterior", "internal_name": "WearCategory2", "localized_tag_name": "久经沙场"}]},
                {"classid": "b", "instanceid": "0", "name": "布料", "type": "普通级 工具", "tradable": 0, "marketable": 0},
            ],
        });
        let extras = Extras::from([(11, Extra { wear: Some(0.25), seed: Some(661), tradable_after: Some(99) })]);
        let (items, next) = read_page(730, &page.to_string(), &extras).unwrap();
        assert_eq!(next, Some(12));
        assert_eq!(items.len(), 3);
        let skin = &items[0];
        assert_eq!((skin.wear, skin.seed, skin.tradable_after), (Some(0.25), Some(661), Some(99)));
        assert_eq!((skin.about.category, skin.about.rarity_rgb), (Some(Category::Skin), Some(0xd32ce6)));
        assert_eq!((skin.about.kind.as_str(), skin.about.exterior.as_str()), ("步枪", "久经沙场"));
        assert_eq!(
            skin.market_url().unwrap(),
            "https://steamcommunity.com/market/listings/730/AK-47%20|%20Redline%20(Field-Tested)"
        );
        assert_eq!((items[1].about.tradable, items[1].market_url()), (false, None));
        assert_eq!(items[1].about.kind, "普通级 工具");
        assert_eq!(items[2].about.name, "物品 13");
    }

    #[test]
    fn empty_and_refused_inventories() {
        assert_eq!(read_page(730, r#"{"success":1,"total_inventory_count":0}"#, &Extras::new()), Ok((vec![], None)));
        assert_eq!(read_page(730, r#"{"success":false,"error":"no"}"#, &Extras::new()), Err(failed("no")));
        assert!(read_page(730, "null", &Extras::new()).is_err());
    }
}
