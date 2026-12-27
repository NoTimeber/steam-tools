//! 搜商品:CS2 中英文名和 TF2 英文名的词库(随程序打包),以及市场商品链接。
//!
//! 词库展开后有几 MB,谁都不用时就释放,下次再展开。

use std::cmp::Ordering;
use std::io::Read;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use flate2::read::GzDecoder;
use url::Url;

use super::{COMMUNITY, CS2, MarketError, TF2, failed};
use crate::web;

const PACKED: &[u8] = include_bytes!("../../data/market-names.tsv.gz");
/// 一次最多给几条;两个游戏都有结果时 TF2 至少留几个位置
const LIMIT: usize = 30;
const TF2_SLOTS: usize = 10;
/// 分组页好几 MB,只要开头的标题
const HEAD_MAX: usize = 512 * 1024;

/// 市场上的一种商品。
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Product {
    pub app: u32,
    /// 英文市场名
    pub name: String,
    /// 词库里没有为空
    pub zh: String,
}

impl Product {
    pub fn label(&self) -> &str {
        if self.zh.is_empty() { &self.name } else { &self.zh }
    }

    /// 名字后面的小字:有中文时是英文名,CS2 以外标上游戏。
    pub fn note(&self) -> String {
        let english = if self.zh.is_empty() { "" } else { &self.name };
        let game = match self.app {
            CS2 if english.is_empty() => {
                return "词库里没有，按英文名使用（要和 Steam 英文名完全一致）".to_owned();
            }
            CS2 => return english.to_owned(),
            TF2 => "TF2".to_owned(),
            app => format!("其它游戏（appid {app}）"),
        };
        if english.is_empty() { game } else { format!("{english} · {game}") }
    }

    pub fn url(&self) -> String {
        listing_url(self.app, &self.name)
    }
}

pub fn listing_url(app: u32, name: &str) -> String {
    let mut url = Url::parse(COMMUNITY).expect("固定地址");
    url.path_segments_mut().expect("固定地址").extend(["market", "listings", &app.to_string(), name]);
    url.into()
}

struct Table {
    app: u32,
    text: String,
    /// 和 `text` 行对行,搜索用:小写、括号不分全角半角
    folded: String,
}

pub struct Names([Table; 2]);

/// 中文名里 StatTrak、纪念品、★ 用全角括号,磨损用半角,搜的时候不分。
fn fold(text: &str) -> String {
    text.to_lowercase().replace('（', "(").replace('）', ")")
}

/// 英文名、中文名、nameid。
fn fields(line: &str) -> (&str, &str, &str) {
    let mut parts = line.split('\t');
    let mut next = || parts.next().unwrap_or_default();
    (next(), next(), next())
}

impl Table {
    fn new(app: u32, text: &str) -> Self {
        Self { app, text: text.to_owned(), folded: fold(text) }
    }

    /// 按英文名二分查找,返回那一行。
    fn line(&self, name: &str) -> Option<&str> {
        let bytes = self.text.as_bytes();
        let (mut low, mut high) = (0, bytes.len());
        while low < high {
            let middle = (low + high) / 2;
            let start = bytes[low..middle].iter().rposition(|byte| *byte == b'\n').map_or(low, |at| low + at + 1);
            let end = bytes[middle..].iter().position(|byte| *byte == b'\n').map_or(bytes.len(), |at| middle + at);
            let line = &self.text[start..end];
            match fields(line).0.cmp(name) {
                Ordering::Equal => return Some(line),
                Ordering::Less => low = end + 1,
                Ordering::Greater => high = start,
            }
        }
        None
    }

    /// 几个词都要出现;完全一致、开头一致、名字短的排前面。
    fn search(&self, query: &str) -> Vec<(u8, Product)> {
        let query = fold(query.trim());
        let words: Vec<&str> = query.split_whitespace().collect();
        if words.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<(u8, usize, &str)> = Vec::new();
        for (line, folded) in self.text.lines().zip(self.folded.lines()) {
            let (en, zh, _) = fields(folded);
            if !words.iter().all(|word| en.contains(word) || zh.contains(word)) {
                continue;
            }
            let rank = if en == query || zh == query {
                0
            } else if en.starts_with(&query) || zh.starts_with(&query) {
                1
            } else {
                2
            };
            found.push((rank, if zh.is_empty() { en } else { zh }.chars().count(), line));
        }
        found.sort();
        found.truncate(LIMIT);
        let product = |line| {
            let (name, zh, _) = fields(line);
            Product { app: self.app, name: name.to_owned(), zh: zh.to_owned() }
        };
        found.into_iter().map(|(rank, _, line)| (rank, product(line))).collect()
    }
}

/// 输的是名字还是链接。
#[derive(Debug, PartialEq, Eq)]
pub enum Link {
    /// 就是这一件
    Item(Product),
    /// 新版市场的分组页(同一皮肤的各磨损都在一起),要读页面标题才知道名字
    Group { app: u32, id: String },
}

/// 认出商品链接;不是链接是 `None`。
pub fn link(text: &str) -> Option<Link> {
    let (_, rest) = text.split_once("/market/listings/")?;
    let (app, name) = rest.split_once('/')?;
    let app = app.parse().ok().filter(|app| *app > 0)?;
    let name = name.split(['/', '?', '#']).next().filter(|name| !name.is_empty())?;
    let grouped =
        name.strip_prefix(['G', 'g']).is_some_and(|id| id.len() >= 8 && id.bytes().all(|b| b.is_ascii_hexdigit()));
    if grouped {
        return Some(Link::Group { app, id: name.to_owned() });
    }
    // 链接里「+」就是加号;解不开(比如「100%」)时原样保留
    let name = url::form_urlencoded::parse(format!("n={}", name.replace('+', "%2B").replace('&', "%26")).as_bytes())
        .next()
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default();
    let zh = Names::load().zh(app, &name);
    Some(Link::Item(Product { app, name, zh }))
}

impl Names {
    pub fn load() -> Arc<Self> {
        static LOADED: Mutex<Weak<Names>> = Mutex::new(Weak::new());
        let mut loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(names) = loaded.upgrade() {
            return names;
        }
        let mut text = String::new();
        // 随程序打包的数据,测试里核对过
        GzDecoder::new(PACKED).read_to_string(&mut text).expect("随包的词库");
        let (cs2, tf2) = text.split_once("\n\n").expect("随包的词库");
        let names = Arc::new(Self([Table::new(CS2, cs2), Table::new(TF2, tf2)]));
        *loaded = Arc::downgrade(&names);
        names
    }

    fn line(&self, app: u32, name: &str) -> (&str, &str, &str) {
        let table = self.0.iter().find(|table| table.app == app);
        table.and_then(|table| table.line(name)).map(fields).unwrap_or_default()
    }

    /// 中文名,没有为空。
    pub fn zh(&self, app: u32, name: &str) -> String {
        self.line(app, name).1.to_owned()
    }

    /// 查盘口要的 item_nameid,没有为空。
    pub(super) fn name_id(&self, app: u32, name: &str) -> &str {
        self.line(app, name).2
    }

    /// 中文或英文搜。输的像英文全名又哪都没有时(新出的饰品),附一个按原文用的。
    pub fn search(&self, query: &str) -> Vec<Product> {
        let query = query.trim();
        let [cs2, tf2] = self.0.each_ref().map(|table| table.search(query));
        let tf2_room = tf2.len().min(TF2_SLOTS.max(LIMIT - cs2.len()));
        let mut found: Vec<_> = cs2.into_iter().take(LIMIT - tf2_room).chain(tf2.into_iter().take(tf2_room)).collect();
        // 稳定排序:只把完全一致的提到最前
        found.sort_by_key(|(rank, _)| *rank != 0);
        let mut found: Vec<Product> = found.into_iter().map(|(_, product)| product).collect();
        let latin = !query.chars().any(|letter| ('\u{3400}'..='\u{9fff}').contains(&letter));
        if latin && query.len() >= 3 && !found.iter().any(|product| product.name == query) {
            found.push(Product { app: CS2, name: query.to_owned(), zh: String::new() });
        }
        found
    }

    fn search_in(&self, app: u32, query: &str) -> Vec<Product> {
        let table = self.0.iter().find(|table| table.app == app);
        table.map_or_else(Vec::new, |table| table.search(query).into_iter().map(|(_, product)| product).collect())
    }
}

/// 读分组页的标题,在词库里搜这一组的各件。页面是公开的,不带账号的 cookie,也不走代理。
pub async fn search_group(app: u32, id: &str) -> Result<Vec<Product>, MarketError> {
    if app != CS2 && app != TF2 {
        return Err(failed("词库里只有 CS2、TF2 的物品，这个分组链接认不出是哪一件，请粘贴带英文名的商品链接"));
    }
    let wrong = |error: reqwest::Error| {
        failed(format!("这是新版市场的分组链接，没读到分组名（{}），请直接输名字搜", web::explain(&error)))
    };
    let client = web::picture_client().map_err(wrong)?;
    let request = client.get(listing_url(app, id)).header("Accept", "text/html");
    let mut reply = request.send().await.map_err(wrong)?.error_for_status().map_err(wrong)?;
    let mut head = Vec::new();
    while let Some(chunk) = reply.chunk().await.map_err(wrong)? {
        head.extend_from_slice(&chunk);
        if head.len() > HEAD_MAX || String::from_utf8_lossy(&head).contains("</title>") {
            break;
        }
    }
    let name = group_name(&String::from_utf8_lossy(&head));
    if name.is_empty() {
        return Err(failed("这是新版市场的分组链接，页面里没有分组名，请直接输名字搜"));
    }
    Ok(Names::load().search_in(app, &name))
}

/// 页面标题去掉「 - Steam 社区市场」。
fn group_name(html: &str) -> String {
    let title = super::title(html).unwrap_or_default();
    title.rsplit_once(" - Steam").map_or(title.as_str(), |(name, _)| name).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cs2(name: &str, zh: &str) -> Product {
        Product { app: CS2, name: name.into(), zh: zh.into() }
    }

    #[test]
    fn packed_names_are_sorted_and_found() {
        let names = Names::load();
        for table in &names.0 {
            let lines: Vec<&str> = table.text.lines().map(|line| fields(line).0).collect();
            assert!(lines.is_sorted(), "二分查找要排好序");
            assert_eq!(lines.len(), table.folded.lines().count());
            for name in [lines[0], lines[1], lines[lines.len() / 3], lines[lines.len() - 1]] {
                assert_eq!(table.line(name).map(|line| fields(line).0), Some(name));
            }
            assert_eq!((table.line(""), table.line("zzz")), (None, None));
        }
        assert_eq!(names.zh(CS2, "Kilowatt Case"), "千瓦武器箱");
        assert_eq!(names.name_id(CS2, "Kilowatt Case"), "176413986");
        assert_eq!(names.zh(TF2, "Mann Co. Supply Crate Key"), "曼恩公司补给箱钥匙");
        assert_eq!(names.zh(570, "Kilowatt Case"), "");
    }

    #[test]
    fn search_takes_words_of_either_language() {
        let names = Names::load();
        assert_eq!(names.search("kilowatt case")[0], cs2("Kilowatt Case", "千瓦武器箱"));
        let found = names.search("ak-47 红线 久经");
        assert_eq!(found[0].name, "AK-47 | Redline (Field-Tested)");
        assert!(found.len() <= LIMIT);
        assert_eq!(names.search("mann co. key").iter().filter(|product| product.app == TF2).count(), 1);
        let mixed = names.search("war");
        assert!(mixed.iter().filter(|product| product.app == TF2).count() >= TF2_SLOTS);
        assert_eq!(names.search("Brand New Case 2099").last(), Some(&cs2("Brand New Case 2099", "")));
        assert!(names.search("没有这样的东西").is_empty());
        assert!(names.search("  ").is_empty());
    }

    #[test]
    fn links_name_an_item_or_a_group() {
        let item = |text| match link(text) {
            Some(Link::Item(product)) => (product.app, product.name),
            other => panic!("{text}: {other:?}"),
        };
        let long = "https://steamcommunity.com/market/listings/730/AK-47%20%7C%20Redline%20(Field-Tested)?l=schinese";
        assert_eq!(item(long), (730, "AK-47 | Redline (Field-Tested)".into()));
        assert_eq!(item("/market/listings/440/Mann%20Co.%20Supply%20Crate%20Key#x").0, 440);
        assert_eq!(item("/market/listings/730/A+B&C 100%").1, "A+B&C 100%");
        let group = Link::Group { app: 730, id: "G1807209A023004".into() };
        assert_eq!(link("https://steamcommunity.com/market/listings/730/G1807209A023004"), Some(group));
        for text in ["红线", "https://steamcommunity.com/market/", "/market/listings/0/x", "/market/listings/730/"] {
            assert_eq!(link(text), None, "{text}");
        }
        assert_eq!(listing_url(730, "A | B/?"), "https://steamcommunity.com/market/listings/730/A%20|%20B%2F%3F");
    }

    #[test]
    fn group_titles() {
        assert_eq!(
            group_name("<title>Dreams &amp; Nightmares Case - Steam Community Market</title>"),
            "Dreams & Nightmares Case"
        );
        assert_eq!(group_name("<title>AK-47 | 红线 - Steam 社区市场</title>"), "AK-47 | 红线");
        assert_eq!(group_name("<html></html>"), "");
    }

    #[test]
    fn notes_say_what_is_missing() {
        assert_eq!(cs2("A", "甲").note(), "A");
        assert!(cs2("A", "").note().starts_with("词库里没有"));
        assert_eq!(Product { app: TF2, name: "Key".into(), zh: "钥匙".into() }.note(), "Key · TF2");
        assert_eq!(Product { app: 570, name: "X".into(), zh: String::new() }.note(), "其它游戏（appid 570）");
    }
}
