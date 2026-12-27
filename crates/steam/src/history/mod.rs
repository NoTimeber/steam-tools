//! 账号的 Steam 消费记录(商店「购买记录」页)和商店国家。Steam 没有给接口,用账号自己的网页登录读网页。
//!
//! 第一页是整页 HTML,脚本里的 `g_historyCursor` 是下一页的游标;之后每页 POST 一次,返回 `{html, cursor}`。
//! 都没有文档,写法照网页版;Steam 改版时要跟着改。

pub(crate) mod parse;

use std::time::Duration;

use reqwest::header::{LOCATION, SET_COOKIE};
use reqwest::{Client, Method, StatusCode};
use serde_json::Value;
use tokio::time::sleep;
use url::Url;
use url::form_urlencoded::Serializer;

use crate::transport::Proxy;
use crate::web;
use parse::{Cursor, Hints};
pub use parse::{Entry, Kind, Money};

const STORE: &str = "https://store.steampowered.com";
const REDIRECTS: usize = 5;
const PAGES_MAX: u32 = 300;
/// 超时、限流、Steam 出错时再试几次
const RETRIES: u32 = 2;

#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error("{0}：网页登录已失效")]
    NeedLogin(String),
    #[error("{label}：{reason}")]
    Failed { label: String, reason: String, retryable: bool },
}

/// 用谁的登录去读。
pub struct Access<'a> {
    pub proxy: Option<&'a Proxy>,
    pub steam_id: &'a str,
    pub cookie_header: &'a str,
}

/// 读的节奏,测试时改小。
struct Pace {
    page_gap: Duration,
    retry: Duration,
    pages_max: u32,
}

const PACE: Pace = Pace { page_gap: Duration::from_millis(1200), retry: Duration::from_secs(5), pages_max: PAGES_MAX };

/// 从新到旧读完所有记录,每读到一页就交给 `on_page`。返回 true 表示到了页数上限,更早的没读。
/// `currency` 是账号钱包的币种代码,用来分清「¥」是人民币还是日元;`year` 是今年,日期没写年份时用。
pub async fn read(
    access: &Access<'_>,
    currency: &str,
    year: i32,
    on_page: impl FnMut(Vec<Entry>),
) -> Result<bool, HistoryError> {
    let mut store = StorePages::new(STORE, access)?;
    read_from(&mut store, access.steam_id, &Hints { currency, year }, &PACE, on_page).await
}

/// 账号在 Steam 上设的商店国家(两位代码);页面上没写为空。
pub async fn country(access: &Access<'_>) -> Result<String, HistoryError> {
    let label = "账户页";
    let html = StorePages::new(STORE, access)?.page("/account/", label).await?;
    if !html.contains("account_pulldown") && !mentions(&html, access.steam_id) {
        return Err(HistoryError::NeedLogin(label.to_owned()));
    }
    Ok(parse::country(&html))
}

fn mentions(html: &str, steam_id: &str) -> bool {
    !steam_id.is_empty() && html.contains(steam_id)
}

async fn read_from(
    store: &mut StorePages,
    steam_id: &str,
    hints: &Hints<'_>,
    pace: &Pace,
    mut on_page: impl FnMut(Vec<Entry>),
) -> Result<bool, HistoryError> {
    let label = "消费记录页";
    let mut tries = 0;
    let html = loop {
        match store.page("/account/history/?l=schinese", label).await {
            Err(HistoryError::Failed { retryable: true, .. }) if tries < RETRIES => {
                tries += 1;
                sleep(pace.retry * tries).await;
            }
            other => break other?,
        }
    };
    let known = ["wallet_history_table", "account_pulldown", "g_historyCursor"];
    if !known.iter().any(|mark| html.contains(mark)) && !mentions(&html, steam_id) {
        return Err(HistoryError::NeedLogin(label.to_owned()));
    }
    on_page(parse::entries(&html, hints));
    let mut cursor = parse::page_cursor(&html);
    // 防跨站的串,要和 cookie 里的一样
    let session_id = store.cookie("sessionid").map(str::to_owned).or_else(|| parse::session_id(&html));
    let session_id = session_id.unwrap_or_default();
    let mut seen = Vec::new();
    let mut pages = 1;
    while let Some(at) = cursor {
        if pages >= pace.pages_max {
            return Ok(true);
        }
        if seen.contains(&at) {
            // 游标没往前走,别一直转圈
            return Ok(false);
        }
        sleep(pace.page_gap).await;
        pages += 1;
        let label = format!("第 {pages} 页消费记录");
        let mut tries = 0;
        let reply = loop {
            match store.more(&at, &session_id, &label).await {
                Err(HistoryError::Failed { retryable: true, .. }) if tries < RETRIES => {
                    tries += 1;
                    sleep(pace.retry * tries).await;
                }
                other => break other?,
            }
        };
        let Some(html) = reply["html"].as_str() else {
            return Err(failed(&label, "Steam 没有给出内容", false));
        };
        let entries = parse::entries(html, hints);
        let empty = entries.is_empty();
        on_page(entries);
        if empty {
            return Ok(false);
        }
        cursor = Cursor::of(&reply["cursor"]);
        seen.push(at);
    }
    Ok(false)
}

fn failed(label: &str, reason: impl Into<String>, retryable: bool) -> HistoryError {
    HistoryError::Failed { label: label.to_owned(), reason: reason.into(), retryable }
}

/// 带着账号 cookie 看商店网页。商店第一次访问会 302 回自己并补发 cookie,带上再来一次才给内容,
/// 所以自己跟着跳转、自己攒 cookie。
struct StorePages {
    client: Client,
    base: Url,
    cookies: Vec<(String, String)>,
}

impl StorePages {
    fn new(base: &str, access: &Access<'_>) -> Result<Self, HistoryError> {
        let client = web::client(access.proxy).map_err(|error| failed("商店", web::explain(&error), false))?;
        let base = Url::parse(base).map_err(|error| failed("商店", error.to_string(), false))?;
        let mut pages = Self { client, base, cookies: Vec::new() };
        access.cookie_header.split(';').for_each(|pair| pages.put_cookie(pair));
        Ok(pages)
    }

    fn put_cookie(&mut self, pair: &str) {
        let Some((name, value)) = pair.split_once('=') else { return };
        let (name, value) = (name.trim(), value.trim().to_owned());
        match self.cookies.iter_mut().find(|(known, _)| known == name) {
            Some((_, old)) => *old = value,
            None => self.cookies.push((name.to_owned(), value)),
        }
    }

    fn cookie(&self, name: &str) -> Option<&str> {
        self.cookies.iter().find(|(known, _)| known == name).map(|(_, value)| value.as_str())
    }

    async fn page(&mut self, path: &str, label: &str) -> Result<String, HistoryError> {
        self.send(Method::GET, path, None, label).await
    }

    async fn more(&mut self, cursor: &Cursor, session_id: &str, label: &str) -> Result<Value, HistoryError> {
        let form = Serializer::new(String::new())
            .extend_pairs([
                ("cursor[wallet_txnid]", cursor.txn.as_str()),
                ("cursor[timestamp_newest]", &cursor.newest),
                ("cursor[balance]", &cursor.balance),
                ("cursor[currency]", &cursor.currency),
                ("sessionid", session_id),
            ])
            .finish();
        let text = self.send(Method::POST, "/account/AjaxLoadMoreHistory/?l=schinese", Some(form), label).await?;
        serde_json::from_str(&text).map_err(|_| failed(label, "返回的内容看不懂", false))
    }

    async fn send(
        &mut self,
        method: Method,
        path: &str,
        form: Option<String>,
        label: &str,
    ) -> Result<String, HistoryError> {
        let bad = |error: url::ParseError| failed(label, error.to_string(), false);
        let mut url = self.base.join(path).map_err(bad)?;
        for _ in 0..REDIRECTS {
            let cookies: Vec<String> = self.cookies.iter().map(|(name, value)| format!("{name}={value}")).collect();
            let mut request = self
                .client
                .request(method.clone(), url.clone())
                .header("Accept-Language", "en-US,en;q=0.9")
                .header("Cookie", cookies.join("; "));
            request = match &form {
                Some(form) => request
                    .header("Accept", "application/json, text/javascript, */*; q=0.01")
                    .header("Content-Type", "application/x-www-form-urlencoded; charset=UTF-8")
                    .header("X-Requested-With", "XMLHttpRequest")
                    .header("Origin", self.base.as_str().trim_end_matches('/'))
                    .header("Referer", format!("{}account/history/?l=schinese", self.base))
                    .body(form.clone()),
                None => request.header("Accept", "text/html,application/xhtml+xml"),
            };
            let reply = request.send().await.map_err(|error| failed(label, web::explain(&error), true))?;
            for cookie in reply.headers().get_all(SET_COOKIE) {
                if let Ok(cookie) = cookie.to_str() {
                    self.put_cookie(cookie.split(';').next().unwrap_or_default());
                }
            }
            let status = reply.status();
            if status.is_redirection() {
                let to = reply.headers().get(LOCATION).and_then(|to| to.to_str().ok()).unwrap_or_default();
                let next = url.join(to).map_err(bad)?;
                if next.path().starts_with("/login") {
                    return Err(HistoryError::NeedLogin(label.to_owned()));
                }
                // cookie 只能给商店自己
                if form.is_some() || next.origin() != self.base.origin() {
                    return Err(failed(label, "被带去了别的页面", false));
                }
                url = next;
                continue;
            }
            return match status {
                status if status.is_success() => {
                    reply.text().await.map_err(|error| failed(label, web::explain(&error), true))
                }
                StatusCode::TOO_MANY_REQUESTS => Err(failed(label, "请求太频繁，被 Steam 限流了", true)),
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(HistoryError::NeedLogin(label.to_owned())),
                status => Err(failed(label, format!("Steam 回了 HTTP {}", status.as_u16()), status.is_server_error())),
            };
        }
        Err(failed(label, "跳转太多次", false))
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    use super::parse::tests::{CURSOR, MARKET, MORE_2, MORE_3, SPLIT, TOP_UP, page};
    use super::*;

    const FAST: Pace = Pace { page_gap: Duration::ZERO, retry: Duration::ZERO, pages_max: PAGES_MAX };

    fn ok(body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    fn empty(head: &str) -> String {
        format!("HTTP/1.1 {head}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    }

    fn json(value: Value) -> String {
        ok(&value.to_string())
    }

    /// 本机假商店:按顺序给这些回复,最后返回收到的请求。
    async fn store(replies: Vec<String>) -> (String, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let mut seen = Vec::new();
            for reply in replies {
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
                stream.write_all(reply.as_bytes()).await.unwrap();
                seen.push(String::from_utf8(request).unwrap());
            }
            seen
        });
        (base, task)
    }

    async fn run(base: &str, cookies: &str, pace: &Pace) -> (Result<bool, HistoryError>, Vec<Vec<Entry>>) {
        let access = Access { proxy: None, steam_id: "", cookie_header: cookies };
        let mut pages = Vec::new();
        let hints = Hints { currency: "CNY", year: 2026 };
        let mut store = StorePages::new(base, &access).unwrap();
        let result = read_from(&mut store, "", &hints, pace, |page| pages.push(page)).await;
        (result, pages)
    }

    #[tokio::test]
    async fn reads_every_page() {
        let (base, task) = store(vec![
            empty("302 Found\r\nLocation: /account/history/?l=schinese\r\nSet-Cookie: browserid=42; Path=/"),
            ok(&page(&[MARKET, SPLIT, TOP_UP].concat(), CURSOR)),
            empty("429 Too Many Requests"),
            json(serde_json::json!({"html": MORE_2, "cursor": {"wallet_txnid": "9002", "timestamp_newest": 5}})),
            json(serde_json::json!({"html": MORE_3})),
        ])
        .await;
        let (result, pages) = run(&base, "steamLoginSecure=x; sessionid=sid", &FAST).await;
        assert!(!result.unwrap());
        assert_eq!(pages.iter().map(Vec::len).collect::<Vec<_>>(), [3, 2, 1]);
        let seen = task.await.unwrap();
        assert!(seen[1].contains("steamLoginSecure=x; sessionid=sid; browserid=42"));
        assert!(seen[2].starts_with("POST /account/AjaxLoadMoreHistory/?l=schinese"));
        assert!(seen[2].contains("cursor%5Bwallet_txnid%5D=9001"));
        assert!(seen[2].contains("cursor%5Btimestamp_newest%5D=1759200000"));
        assert!(seen[2].ends_with("sessionid=sid"));
        assert!(seen[4].contains("cursor%5Bwallet_txnid%5D=9002"));
    }

    #[tokio::test]
    async fn stops_when_the_cursor_stands_still_or_there_are_too_many() {
        let same: Value = serde_json::from_str(CURSOR).unwrap();
        let reply = json(serde_json::json!({"html": TOP_UP, "cursor": same}));
        let (base, task) = store(vec![ok(&page(MARKET, CURSOR)), reply.clone()]).await;
        let (result, pages) = run(&base, "steamLoginSecure=x", &FAST).await;
        assert!(!result.unwrap());
        assert_eq!(pages.len(), 2);
        assert!(task.await.unwrap()[1].ends_with("sessionid=page-sid"), "cookie 里没有就用页面里的");

        let (base, _task) = store(vec![ok(&page(MARKET, CURSOR))]).await;
        let (result, _) = run(&base, "", &Pace { pages_max: 1, ..FAST }).await;
        assert!(result.unwrap());
    }

    #[tokio::test]
    async fn failures_keep_what_was_read() {
        let busy = empty("429 Too Many Requests");
        let (base, _task) = store(vec![ok(&page(MARKET, CURSOR)), busy.clone(), busy.clone(), busy]).await;
        let (result, pages) = run(&base, "", &FAST).await;
        assert_eq!(result.unwrap_err().to_string(), "第 2 页消费记录：请求太频繁，被 Steam 限流了");
        assert_eq!(pages.len(), 1);

        let elsewhere =
            [ok("<html><body>请登录</body></html>"), empty("302 Found\r\nLocation: /login/?redir=account%2Fhistory")];
        for reply in elsewhere {
            let (base, _task) = store(vec![reply]).await;
            assert!(matches!(run(&base, "", &FAST).await.0, Err(HistoryError::NeedLogin(_))));
        }
        let (base, _task) = store(vec![empty("302 Found\r\nLocation: https://example.com/")]).await;
        assert!(matches!(run(&base, "", &FAST).await.0, Err(HistoryError::Failed { .. })), "cookie 不能发给别的网站");
    }
}
