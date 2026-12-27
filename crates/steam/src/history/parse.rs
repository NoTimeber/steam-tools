//! 从购买记录网页里读出一行行记录。

use serde_json::Value;

/// 没写在页面上、要靠账号资料补的。
pub struct Hints<'a> {
    pub currency: &'a str,
    pub year: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Purchase,
    Gift,
    InGame,
    MarketBuy,
    MarketSell,
    Wallet,
    Refund,
    Conversion,
    Other,
}

impl Kind {
    pub const ALL: [Self; 9] = [
        Self::Purchase,
        Self::Gift,
        Self::InGame,
        Self::MarketBuy,
        Self::MarketSell,
        Self::Wallet,
        Self::Refund,
        Self::Conversion,
        Self::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Purchase => "商店购买",
            Self::Gift => "礼物购买",
            Self::InGame => "游戏内购买",
            Self::MarketBuy => "市场买入",
            Self::MarketSell => "市场卖出",
            Self::Wallet => "钱包充值",
            Self::Refund => "退款",
            Self::Conversion => "货币转换",
            Self::Other => "其它",
        }
    }

    /// 花钱的;卖出、充值、退款、货币转换不算
    pub fn is_spending(self) -> bool {
        matches!(self, Self::Purchase | Self::Gift | Self::InGame | Self::MarketBuy)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Money {
    /// 页面上的原文
    pub text: String,
    /// 带正负号;看不懂为 `None`
    pub amount: Option<f64>,
    /// 币种代码;认不出为空
    pub currency: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// 2026-10-15;看不懂为空
    pub date: String,
    pub date_text: String,
    pub items: Vec<String>,
    pub kind_text: String,
    pub kind: Kind,
    /// 几笔市场交易合成的这一行;不是市场交易为 0
    pub market_count: u32,
    /// 付款方式,分开付的一种一行
    pub payment: Vec<String>,
    pub refunded: bool,
    pub total: Option<Money>,
    pub wallet_change: Option<Money>,
    pub wallet_balance: Option<Money>,
}

/// 下一页从哪里开始。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor {
    pub txn: String,
    pub newest: String,
    pub balance: String,
    pub currency: String,
}

impl Cursor {
    pub fn of(value: &Value) -> Option<Self> {
        let text = |key: &str, empty: &str| match &value[key] {
            Value::String(text) if !text.is_empty() => text.clone(),
            Value::Number(number) => number.to_string(),
            _ => empty.to_owned(),
        };
        if value["wallet_txnid"].is_null() && value["timestamp_newest"].is_null() {
            return None;
        }
        Some(Self {
            txn: text("wallet_txnid", ""),
            newest: text("timestamp_newest", "0"),
            balance: text("balance", ""),
            currency: text("currency", "0"),
        })
    }
}

pub fn page_cursor(html: &str) -> Option<Cursor> {
    let rest = html.split_once("g_historyCursor")?.1.trim_start().strip_prefix('=')?.trim_start();
    let value = serde_json::Deserializer::from_str(rest).into_iter::<Value>().next()?.ok()?;
    Cursor::of(&value)
}

pub fn session_id(html: &str) -> Option<String> {
    let rest = html.split_once("g_sessionID")?.1.trim_start().strip_prefix('=')?.trim_start();
    Some(rest.strip_prefix('"')?.split_once('"')?.0.to_owned())
}

/// 账户页里的商店国家。
pub fn country(html: &str) -> String {
    let marks = ["&quot;COUNTRY&quot;:&quot;", "\"COUNTRY\":\"", "\"countrycode\":\""];
    let mut codes = marks.iter().filter_map(|mark| html.split_once(mark)?.1.get(..2));
    codes.find(|code| code.bytes().all(|byte| byte.is_ascii_alphabetic())).unwrap_or_default().to_uppercase()
}

/// 每个 `<tag …>…</tag>` 的属性和内容,不管嵌套。
fn blocks<'h>(html: &'h str, tag: &str) -> Vec<(&'h str, &'h str)> {
    // 只变 ASCII 字母的大小写,位置不变
    let lower = html.to_ascii_lowercase();
    let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(start) = lower[from..].find(&open).map(|at| from + at + open.len()) {
        from = start;
        if lower[start..].starts_with(|next: char| next.is_ascii_alphanumeric()) {
            continue;
        }
        let Some(body) = lower[start..].find('>').map(|at| start + at + 1) else { break };
        let Some(end) = lower[body..].find(&close).map(|at| body + at) else { break };
        found.push((&html[start..body - 1], &html[body..end]));
        from = end + close.len();
    }
    found
}

fn class_of(attributes: &str) -> &str {
    let Some((_, rest)) = attributes.split_once("class") else { return "" };
    let Some(rest) = rest.trim_start().strip_prefix('=') else { return "" };
    let rest = rest.trim_start();
    let Some(quote) = rest.chars().next().filter(|quote| matches!(quote, '"' | '\'')) else { return "" };
    rest[1..].split(quote).next().unwrap_or_default()
}

pub(crate) fn decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let entity = rest[1..].split_once(';').map(|(code, _)| code).filter(|code| code.len() <= 10);
        let decoded = entity.and_then(|code| match code {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => {
                let number = code.strip_prefix('#')?;
                let value = match number.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                    None => number.parse().ok()?,
                };
                char::from_u32(value).filter(|decoded| *decoded != '\0')
            }
        });
        match (decoded, entity) {
            (Some(decoded), Some(code)) => {
                out.push(decoded);
                rest = &rest[code.len() + 2..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

struct CellLine {
    text: String,
    /// 在付款方式那一块里
    payment: bool,
}

/// 单元格按块级标签拆成行,去掉标签和多余的空白。
fn cell_lines(html: &str) -> Vec<CellLine> {
    let mut lines = Vec::new();
    // 打开着的每一层块级标签是不是在付款方式里
    let mut stack: Vec<bool> = Vec::new();
    let mut buffer = String::new();
    let mut payment = false;
    let mut flush = |buffer: &mut String, payment: bool| {
        let text = decode(buffer).split_whitespace().collect::<Vec<_>>().join(" ");
        if !text.is_empty() {
            lines.push(CellLine { text, payment });
        }
        buffer.clear();
    };
    let mut rest = html;
    while !rest.is_empty() {
        let Some(tag) = rest.strip_prefix('<') else {
            if buffer.trim().is_empty() {
                payment = stack.last().copied().unwrap_or(false);
            }
            let end = rest.find('<').unwrap_or(rest.len());
            buffer.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        };
        if let Some(comment) = tag.strip_prefix("!--") {
            rest = comment.split_once("-->").map_or("", |(_, after)| after);
            continue;
        }
        let (inside, after) = tag.split_once('>').unwrap_or((tag, ""));
        rest = after;
        let closing = inside.starts_with('/');
        let name_and_more = inside.trim_start_matches('/');
        let end = name_and_more.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(name_and_more.len());
        match name_and_more[..end].to_ascii_lowercase().as_str() {
            "br" => flush(&mut buffer, payment),
            "div" | "p" | "li" => {
                flush(&mut buffer, payment);
                if closing {
                    stack.pop();
                } else if !inside.ends_with('/') {
                    let inherited = stack.last().copied().unwrap_or(false);
                    let here = class_of(name_and_more).split_whitespace().any(|class| class == "wth_payment");
                    stack.push(inherited || here);
                }
            }
            _ => {}
        }
    }
    flush(&mut buffer, payment);
    lines
}

/// (符号, 币种)。长的在前:`ARS$` 里有 `S$`。
const SIGNS: [(&str, &str); 24] = [
    ("CDN$", "CAD"),
    ("NZ$", "NZD"),
    ("HK$", "HKD"),
    ("NT$", "TWD"),
    ("Mex$", "MXN"),
    ("COL$", "COP"),
    ("CLP$", "CLP"),
    ("ARS$", "ARS"),
    ("A$", "AUD"),
    ("S$", "SGD"),
    ("R$", "BRL"),
    ("$U", "UYU"),
    ("S/.", "PEN"),
    ("€", "EUR"),
    ("£", "GBP"),
    // 俄语的 р 和拉丁字母 p 都出现过
    ("уб", "RUB"),
    ("₴", "UAH"),
    ("₸", "KZT"),
    ("₺", "TRY"),
    ("zł", "PLN"),
    ("₱", "PHP"),
    ("฿", "THB"),
    ("₫", "VND"),
    ("₩", "KRW"),
];
const MORE_SIGNS: [(&str, &str); 3] = [("₹", "INR"), ("₪", "ILS"), ("₡", "CRC")];
/// 单独成词才算的
const WORDS: [(&str, &str); 11] = [
    ("TL", "TRY"),
    ("CHF", "CHF"),
    ("Rp", "IDR"),
    ("RM", "MYR"),
    ("SR", "SAR"),
    ("AED", "AED"),
    ("QR", "QAR"),
    ("KD", "KWD"),
    ("kr", "NOK"),
    ("R", "ZAR"),
    ("USD", "USD"),
];

fn currency_of(text: &str, hint: &str) -> String {
    let found = if text.contains("JP¥") || text.contains('円') {
        "JPY"
    } else if text.contains(['¥', '￥']) {
        match hint {
            "JPY" | "CNY" => hint,
            _ if has_two_decimals(text) => "CNY",
            _ => "JPY",
        }
    } else if let Some((_, currency)) = SIGNS.iter().chain(&MORE_SIGNS).find(|(sign, _)| text.contains(sign)) {
        currency
    } else {
        let mut words = text.split(|c: char| !c.is_alphabetic());
        let named = words.find_map(|word| WORDS.iter().find(|(name, _)| *name == word));
        named.map_or(if text.contains('$') { "USD" } else { hint }, |(_, currency)| currency)
    };
    found.to_owned()
}

fn has_two_decimals(text: &str) -> bool {
    let bytes = text.as_bytes();
    (1..bytes.len()).any(|at| {
        matches!(bytes[at], b'.' | b',')
            && bytes[at - 1].is_ascii_digit()
            && bytes[at + 1..].iter().take_while(|byte| byte.is_ascii_digit()).count() == 2
    })
}

/// `1.234,56`、`1,234.56`、`1 234,56`、`4,--` 都认;只有一种分隔符时,后面正好 3 位的当千分位(科威特第纳尔除外)。
fn number_of(text: &str, currency: &str) -> Option<f64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let digits: String = text[start..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || c.is_whitespace() || matches!(c, '.' | ',' | '\''))
        .filter(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
        .collect();
    let digits = digits.trim_end_matches(['.', ',']);
    let decimal = match (digits.rfind('.'), digits.rfind(',')) {
        (Some(dot), Some(comma)) => Some(dot.max(comma)),
        (None, None) => None,
        (dot, comma) => {
            let at = dot.or(comma)?;
            let single = digits.matches(['.', ',']).count() == 1;
            Some(at).filter(|at| single && (digits.len() - at - 1 != 3 || currency == "KWD"))
        }
    };
    let plain: String = digits
        .char_indices()
        .filter_map(|(at, c)| match c {
            '.' | ',' => (Some(at) == decimal).then_some('.'),
            digit => Some(digit),
        })
        .collect();
    plain.parse().ok()
}

pub fn money(text: &str, hint: &str) -> Option<Money> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().all(|c| matches!(c, '-' | '–' | '—')) {
        return None;
    }
    let currency = currency_of(&text, hint);
    let negative = text.chars().take_while(|c| !c.is_ascii_digit()).any(|c| matches!(c, '-' | '−'));
    let amount = number_of(&text, &currency).map(|amount| if negative { -amount } else { amount });
    Some(Money { text, amount, currency })
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

/// `2026 年 10 月 15 日`、`15 Oct, 2026`、`Oct 15, 2026`、`2026-10-15`;没写年份用 `year`。
pub fn date(text: &str, year: i32) -> String {
    let numbers: Vec<&str> = text.split(|c: char| !c.is_ascii_digit()).filter(|part| !part.is_empty()).collect();
    let named = text
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter_map(|word| word.get(..3))
        .find_map(|word| MONTHS.iter().position(|month| word.eq_ignore_ascii_case(month)));
    let (year, month, day) = match (&numbers[..], named) {
        ([year, month, day, ..], None) if year.len() == 4 => (year.parse().ok(), month.parse().ok(), day.parse().ok()),
        ([month, day], None) if text.contains('月') => (Some(year), month.parse().ok(), day.parse().ok()),
        ([day, written, ..], Some(month)) if written.len() == 4 => {
            (written.parse().ok(), Some(month + 1), day.parse().ok())
        }
        ([day], Some(month)) => (Some(year), Some(month + 1), day.parse::<usize>().ok()),
        _ => return String::new(),
    };
    match (year, month, day) {
        (Some(year @ 2001..), Some(month @ 1..=12), Some(day @ 1..=31)) => format!("{year}-{month:02}-{day:02}"),
        _ => String::new(),
    }
}

/// 市场交易看钱包是多了还是少了;买钱包资金算充值。
fn classify(text: &str, items: &[&str], change: Option<&Money>) -> Kind {
    let lower = text.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    if says(&["退款", "refund"]) {
        Kind::Refund
    } else if says(&["转换", "轉換", "conver"]) {
        Kind::Conversion
    } else if says(&["游戏内", "遊戲內", "in-game"]) {
        Kind::InGame
    } else if says(&["市场", "市集", "market"]) {
        let earned = change.and_then(|money| money.amount).is_some_and(|amount| amount > 0.0);
        if earned { Kind::MarketSell } else { Kind::MarketBuy }
    } else if says(&["礼物", "禮物", "gift"]) {
        Kind::Gift
    } else if says(&["购买", "購買", "purchase"]) {
        let funds = |item: &&str| ["钱包", "錢包", "wallet"].iter().any(|word| item.to_lowercase().contains(word));
        if items.iter().any(funds) { Kind::Wallet } else { Kind::Purchase }
    } else if says(&["钱包", "錢包", "wallet", "充值", "add funds"]) {
        Kind::Wallet
    } else {
        Kind::Other
    }
}

/// 整页或「加载更多」里的记录;表头和「加载更多」那行跳过。
pub fn entries(html: &str, hints: &Hints<'_>) -> Vec<Entry> {
    blocks(html, "tr").into_iter().filter_map(|(_, body)| entry(body, hints)).collect()
}

fn entry(body: &str, hints: &Hints<'_>) -> Option<Entry> {
    let mut cells: Vec<(&str, Vec<CellLine>)> = Vec::new();
    for (attributes, cell) in blocks(body, "td") {
        let class = class_of(attributes).split_whitespace().find(|class| class.starts_with("wht_"));
        if let Some(class) = class.filter(|class| !cells.iter().any(|(known, _)| known == class)) {
            cells.push((class, cell_lines(cell)));
        }
    }
    let lines = |class: &str| cells.iter().find(|(known, _)| *known == class).map_or(&[][..], |(_, lines)| lines);
    let join =
        |lines: &mut dyn Iterator<Item = &CellLine>| lines.map(|line| line.text.as_str()).collect::<Vec<_>>().join(" ");
    let (kinds, items) = (lines("wht_type"), lines("wht_items"));
    let kind_text = join(&mut kinds.iter().filter(|line| !line.payment));
    let date_text = join(&mut lines("wht_date").iter());
    if kind_text.is_empty() && items.is_empty() {
        return None;
    }
    let read = |class: &str| money(&join(&mut lines(class).iter()), hints.currency);
    let wallet_change = read("wht_wallet_change");
    let names: Vec<&str> = items.iter().filter(|line| !line.payment).map(|line| line.text.as_str()).collect();
    let kind = classify(&kind_text, &names, wallet_change.as_ref());
    let count: String = kind_text.chars().take_while(char::is_ascii_digit).collect();
    let market = matches!(kind, Kind::MarketBuy | Kind::MarketSell);
    let refunded = ["wht_refunded", "wth_refunded", "wht_item_refunded", "wth_item_refunded"];
    Some(Entry {
        date: date(&date_text, hints.year),
        date_text,
        items: items.iter().map(|line| line.text.clone()).collect(),
        kind,
        market_count: if market { count.parse().unwrap_or(1) } else { 0 },
        payment: kinds.iter().filter(|line| line.payment).map(|line| line.text.clone()).collect(),
        refunded: kind == Kind::Refund || refunded.iter().any(|mark| body.contains(mark)),
        total: read("wht_total"),
        wallet_change,
        wallet_balance: read("wht_wallet_balance"),
        kind_text,
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    // 照 Steam 购买记录页的结构编的样本
    pub const MARKET: &str = r#"
<tr class="wallet_table_row wallet_table_row_amt_change " onclick="HandleTransactionClick( event, 'x' )">
	<td class="wht_date">2026 年 10 月 14 日</td>
	<td class="wht_items">
		<div>Counter-Strike 2</div>
		<div class="wth_payment">Steam 社区市场</div>
	</td>
	<td class="wht_type ">
		<div>3 笔市场交易</div>
		<div class="wth_payment">
		</div>
	</td>
	<td class="wht_total ">
		¥ 12.50
	</td>
	<td class="wht_wallet_change wallet_column">+¥ 12.50</td>
	<td class="wht_wallet_balance wallet_column">¥ 112.50</td>
</tr>"#;
    pub const SPLIT: &str = r#"
<tr class="wallet_table_row">
	<td class="wht_date">2026 年 10 月 1 日</td>
	<td class="wht_items"><div>Half-Life: Alyx</div><div>Portal 2 &amp; DLC</div></td>
	<td class="wht_type "><div>购买</div><div class="wth_payment"><div>¥ 10.00 Steam 钱包</div><div>¥ 58.00 支付宝</div></div></td>
	<td class="wht_total ">¥ 68.00</td>
	<td class="wht_wallet_change wallet_column">-¥ 10.00</td>
	<td class="wht_wallet_balance wallet_column">¥ 100.00</td>
</tr>"#;
    pub const TOP_UP: &str = r#"
<tr class="wallet_table_row">
	<td class="wht_date">2026 年 9 月 30 日</td>
	<td class="wht_items"><div>¥ 110.00 钱包资金</div></td>
	<td class="wht_type "><div>购买</div><div class="wth_payment">微信支付</div></td>
	<td class="wht_total ">¥ 110.00</td>
	<td class="wht_wallet_change wallet_column">+¥ 110.00</td>
	<td class="wht_wallet_balance wallet_column">¥ 110.00</td>
</tr>"#;
    pub const MORE_2: &str = r#"
<tr class="wallet_table_row">
	<td class="wht_date">2026 年 9 月 2 日</td>
	<td class="wht_items"><div>Dota 2</div></td>
	<td class="wht_type wht_refunded"><div>退款</div><div class="wth_payment">Steam 钱包</div></td>
	<td class="wht_total wht_refunded">¥ 20.00</td>
	<td class="wht_wallet_change wallet_column">+¥ 20.00</td>
	<td class="wht_wallet_balance wallet_column">¥ 0.00</td>
</tr>
<tr class="wallet_table_row">
	<td class="wht_date">2026 年 9 月 1 日</td>
	<td class="wht_items"><div>Counter-Strike 2</div><div>武器箱钥匙</div></td>
	<td class="wht_type "><div>游戏内购买</div><div class="wth_payment">Steam 钱包</div></td>
	<td class="wht_total ">¥ 17.00</td>
	<td class="wht_wallet_change wallet_column">-¥ 17.00</td>
	<td class="wht_wallet_balance wallet_column">¥ -20.00</td>
</tr>"#;
    pub const MORE_3: &str = r#"
<tr class="wallet_table_row">
	<td class="wht_date">2025 年 12 月 24 日</td>
	<td class="wht_items"><div>Stardew Valley</div></td>
	<td class="wht_type "><div>礼物购买</div><div class="wth_payment">Visa</div></td>
	<td class="wht_total ">¥ 48.00</td>
	<td class="wht_wallet_change wallet_column"></td>
	<td class="wht_wallet_balance wallet_column"></td>
</tr>"#;
    pub const CURSOR: &str = r#"{"wallet_txnid":"9001","timestamp_newest":1759200000,"balance":"11000","currency":23}"#;

    pub fn page(rows: &str, cursor: &str) -> String {
        format!(
            r#"<!DOCTYPE html><html><body><div id="account_pulldown">alpha</div>
<table class="wallet_history_table">
	<thead><tr><th class="wht_date">日期</th><th class="wht_items">物品</th><th class="wht_type">类型</th></tr></thead>
	<tbody>{rows}
	<tr id="more_history"><td colspan="6"><a id="load_more_button" href="javascript:More();">加载更多交易</a></td></tr>
	</tbody>
</table>
<script>
	var g_sessionID = "page-sid";
	var g_historyCursor = {cursor};
</script></body></html>"#
        )
    }

    const NO_HINT: Hints<'_> = Hints { currency: "", year: 2026 };

    #[test]
    fn reads_rows_and_skips_the_rest() {
        let rows = entries(&page(&[MARKET, SPLIT, TOP_UP].concat(), CURSOR), &NO_HINT);
        let yuan = |text: &str, amount| Some(Money { text: text.into(), amount: Some(amount), currency: "CNY".into() });
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[0],
            Entry {
                date: "2026-10-14".into(),
                date_text: "2026 年 10 月 14 日".into(),
                items: vec!["Counter-Strike 2".into(), "Steam 社区市场".into()],
                kind_text: "3 笔市场交易".into(),
                kind: Kind::MarketSell,
                market_count: 3,
                payment: vec![],
                refunded: false,
                total: yuan("¥ 12.50", 12.5),
                wallet_change: yuan("+¥ 12.50", 12.5),
                wallet_balance: yuan("¥ 112.50", 112.5),
            }
        );
        assert_eq!((rows[1].kind, rows[1].market_count), (Kind::Purchase, 0));
        assert_eq!(rows[1].items, ["Half-Life: Alyx", "Portal 2 & DLC"]);
        assert_eq!(rows[1].payment, ["¥ 10.00 Steam 钱包", "¥ 58.00 支付宝"]);
        assert_eq!(rows[1].wallet_change.as_ref().unwrap().amount, Some(-10.0));
        assert_eq!((rows[2].kind, &rows[2].payment[0][..]), (Kind::Wallet, "微信支付"));

        let more = entries(&[MORE_2, MORE_3].concat(), &NO_HINT);
        let brief: Vec<_> = more.iter().map(|row| (row.kind, row.refunded, &row.date[..])).collect();
        assert_eq!(
            brief,
            [
                (Kind::Refund, true, "2026-09-02"),
                (Kind::InGame, false, "2026-09-01"),
                (Kind::Gift, false, "2025-12-24")
            ]
        );
        assert_eq!(more[1].wallet_balance.as_ref().unwrap().amount, Some(-20.0));
        assert_eq!((&more[2].wallet_change, &more[2].wallet_balance), (&None, &None));
    }

    #[test]
    fn partial_refunds_and_single_market_trades() {
        let rows = entries(
            r#"<TR><td class="wht_date">1 Oct, 2026</td><td class='wht_items'><div class="wth_item_refunded">Game</div></td>
<td class="wht_type"><div>Purchase</div></td><td class="wht_total">$4.99</td></TR>
<tr><td class="wht_date">Oct 2, 2026</td><td class="wht_items">Steam Community Market</td>
<td class="wht_type"><div>Market Transaction</div></td><td class="wht_total">$0.03</td>
<td class="wht_wallet_change">-$0.03</td></tr>"#,
            &NO_HINT,
        );
        assert_eq!((rows[0].kind, rows[0].refunded, &rows[0].date[..]), (Kind::Purchase, true, "2026-10-01"));
        assert_eq!((rows[1].kind, rows[1].market_count), (Kind::MarketBuy, 1));
        assert_eq!(rows[1].total.as_ref().unwrap().currency, "USD");
    }

    #[test]
    fn kinds_in_both_languages() {
        let (minus, plus) = (money("-$1.00", ""), money("+$1.00", ""));
        let kind = |text, items: &[&str], change: &Option<Money>| classify(text, items, change.as_ref());
        assert_eq!(kind("Gift Purchase", &["Game"], &minus), Kind::Gift);
        assert_eq!(kind("In-Game Purchase", &["Game"], &minus), Kind::InGame);
        assert_eq!(kind("2 Market Transactions", &[], &minus), Kind::MarketBuy);
        assert_eq!(kind("Market Transaction", &[], &plus), Kind::MarketSell);
        assert_eq!(kind("Purchase", &["$5.00 Wallet Credit"], &plus), Kind::Wallet);
        assert_eq!(kind("货币转换", &[], &None), Kind::Conversion);
        assert_eq!(kind("???", &[], &None), Kind::Other);
    }

    #[test]
    fn money_of_every_region() {
        let cases = [
            ("4,99€", "", 4.99, "EUR"),
            ("4,--€", "", 4.0, "EUR"),
            ("1.234,56 pуб.", "", 1234.56, "RUB"),
            ("$1,234.56", "", 1234.56, "USD"),
            ("-$0.03", "", -0.03, "USD"),
            ("₩ 1,000", "", 1000.0, "KRW"),
            ("¥ 300", "", 300.0, "JPY"),
            ("¥ 3.00", "JPY", 3.0, "JPY"),
            ("¥ 30.00", "", 30.0, "CNY"),
            ("CDN$ 5.00", "", 5.0, "CAD"),
            ("ARS$ 1.234,50", "", 1234.5, "ARS"),
            ("R$ 10,00", "", 10.0, "BRL"),
            ("R 10.00", "", 10.0, "ZAR"),
            ("$U16,00", "", 16.0, "UYU"),
            ("Mex$ 1,234.00", "", 1234.0, "MXN"),
            ("1 234,56 zł", "", 1234.56, "PLN"),
            ("1.234.567₫", "", 1_234_567.0, "VND"),
            ("KD 1.234", "", 1.234, "KWD"),
            ("12.50", "CNY", 12.5, "CNY"),
        ];
        for (text, hint, amount, currency) in cases {
            let expected = Money { text: text.into(), amount: Some(amount), currency: currency.into() };
            assert_eq!(money(text, hint), Some(expected), "{text}");
        }
        assert_eq!((money("", ""), money(" -- ", "")), (None, None));
        assert_eq!(money("待定", "").unwrap().amount, None);
    }

    #[test]
    fn dates_in_both_languages() {
        let cases = [
            ("2026 年 10 月 15 日", "2026-10-15"),
            ("2026年1月5日", "2026-01-05"),
            ("10 月 3 日", "2025-10-03"),
            ("15 Oct, 2026", "2026-10-15"),
            ("Sep 5, 2026", "2026-09-05"),
            ("5 Sept", "2025-09-05"),
            ("2026-10-15", "2026-10-15"),
            ("昨天", ""),
            ("2026 年 13 月 1 日", ""),
        ];
        for (text, expected) in cases {
            assert_eq!(date(text, 2025), expected, "{text}");
        }
    }

    #[test]
    fn cursors_and_countries() {
        let cursor = page_cursor(&page("", CURSOR)).unwrap();
        assert_eq!((&cursor.txn[..], &cursor.newest[..], &cursor.currency[..]), ("9001", "1759200000", "23"));
        assert_eq!((page_cursor(&page("", "null")), page_cursor("<html></html>")), (None, None));
        assert_eq!(country(r#"data-config="{&quot;COUNTRY&quot;:&quot;cn&quot;}""#), "CN");
        assert_eq!(country("<html></html>"), "");
    }
}
