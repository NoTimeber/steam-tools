//! 手机确认(mobileconf):读待确认列表,确认或拒绝。

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use reqwest::{Client, StatusCode};
use serde_json::Value;
use tokio::time::sleep;
use url::form_urlencoded::Serializer;

use crate::transport::Proxy;
use crate::{totp, web};

const COMMUNITY: &str = "https://steamcommunity.com";
/// 同一个出口的两次请求至少隔这么久,太密会 429
const GAP: Duration = Duration::from_secs(5);
/// 回 429 后依次等多久再试
const RETRY_WAITS: [Duration; 2] = [Duration::from_secs(10), Duration::from_secs(20)];

#[derive(Debug, thiserror::Error)]
pub enum ConfirmError {
    #[error("这个账号没有导入 maFile（identity_secret），不能手机确认")]
    NoSecret,
    #[error("Steam 网页登录已失效，请重新登录这个账号")]
    NeedLogin,
    #[error("Steam 手机确认接口限流，过几分钟再试，或给这个账号换个代理")]
    RateLimited,
    #[error("Steam 拒绝了手机确认请求：{0}")]
    Refused(String),
    #[error("手机确认请求失败：{0}")]
    Http(String),
}

/// 一条待确认的内容。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Confirmation {
    pub id: String,
    /// 对应的报价、上架或求购的编号
    pub creator: String,
    nonce: String,
    pub kind: i64,
    /// Steam 给的类型名(英文)
    pub type_name: String,
    pub headline: String,
    pub summary: Vec<String>,
    /// 创建时间(秒),没有为 0
    pub created_at: i64,
    pub warning: String,
}

impl Confirmation {
    pub fn kind_label(&self) -> &str {
        match self.kind {
            1 => "测试",
            2 => "交易报价",
            3 => "市场上架",
            4 => "功能变更",
            5 => "更换手机号",
            6 => "账户恢复",
            9 => "创建 API Key",
            11 => "加入家庭组",
            12 => "市场求购",
            _ if self.type_name.is_empty() => "其他",
            _ => &self.type_name,
        }
    }
}

/// 一个账号的手机确认。
pub struct Confirmer {
    client: Client,
    base: String,
    exit: String,
    gap: Duration,
    waits: [Duration; 2],
    steam_id: String,
    identity_secret: String,
    cookie: String,
    device_ids: Vec<String>,
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.trim().to_owned(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn number(value: &Value) -> i64 {
    value.as_i64().or_else(|| value.as_str()?.parse().ok()).unwrap_or(0)
}

fn confirmation_of(raw: &Value) -> Confirmation {
    let summary = match &raw["summary"] {
        Value::Array(lines) => lines.iter().map(text).collect(),
        other => vec![text(other)],
    };
    Confirmation {
        id: text(&raw["id"]),
        creator: text(&raw["creator_id"]),
        nonce: text(&raw["nonce"]),
        kind: number(&raw["type"]),
        type_name: text(&raw["type_name"]),
        headline: text(&raw["headline"]),
        summary: summary.into_iter().filter(|line: &String| !line.is_empty()).collect(),
        created_at: number(&raw["creation_time"]).max(0),
        warning: text(&raw["warn"]),
    }
}

/// maFile 坏了的时候 device_id 会是别的东西
fn valid_device_id(id: &str) -> bool {
    id.strip_prefix("android:")
        .is_some_and(|rest| rest.len() >= 8 && rest.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
}

/// 排队:返回要等多久。`hold` 是额外的冷却。
fn reserve(exit: &str, gap: Duration) -> Duration {
    static NEXT: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Mutex::default);
    let mut next = NEXT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let now = Instant::now();
    next.retain(|_, at| *at > now);
    let at = next.get(exit).copied().unwrap_or(now);
    next.insert(exit.to_owned(), at + gap);
    at - now
}

impl Confirmer {
    pub fn new(
        proxy: Option<&Proxy>,
        steam_id: &str,
        identity_secret: &str,
        device_id: &str,
        cookie: &str,
    ) -> Result<Self, ConfirmError> {
        if identity_secret.is_empty() {
            return Err(ConfirmError::NoSecret);
        }
        if steam_id.is_empty() || cookie.is_empty() {
            return Err(ConfirmError::NeedLogin);
        }
        let computed = totp::device_id(steam_id);
        let mut device_ids = vec![computed];
        if valid_device_id(device_id) && device_ids[0] != device_id {
            device_ids.insert(0, device_id.to_owned());
        }
        Ok(Self {
            client: web::client(proxy).map_err(|error| ConfirmError::Http(web::explain(&error)))?,
            base: COMMUNITY.to_owned(),
            exit: proxy.map_or(String::new(), |proxy| format!("{}:{}:{}", proxy.username, proxy.host, proxy.port)),
            gap: GAP,
            waits: RETRY_WAITS,
            steam_id: steam_id.to_owned(),
            identity_secret: identity_secret.to_owned(),
            cookie: cookie.to_owned(),
            device_ids,
        })
    }

    pub async fn list(&mut self) -> Result<Vec<Confirmation>, ConfirmError> {
        loop {
            match self.call("getlist", "conf", &[]).await {
                Ok(reply) => {
                    let list = reply["conf"].as_array().map(Vec::as_slice).unwrap_or_default();
                    return Ok(list.iter().map(confirmation_of).collect());
                }
                // 设备 ID 不对时也是这样被拒,换另一个试
                Err(ConfirmError::Refused(_)) if self.device_ids.len() > 1 => {
                    self.device_ids.remove(0);
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// 确认或拒绝几条。只处理传进来的这些。
    pub async fn respond(&self, items: &[Confirmation], accept: bool) -> Result<(), ConfirmError> {
        let op = if accept { "allow" } else { "cancel" };
        let mut extra = vec![("op", op)];
        match items {
            [] => return Ok(()),
            [one] => {
                extra.extend([("cid", one.id.as_str()), ("ck", one.nonce.as_str())]);
                self.call("ajaxop", op, &extra).await?;
            }
            many => {
                for item in many {
                    extra.extend([("cid[]", item.id.as_str()), ("ck[]", item.nonce.as_str())]);
                }
                self.call("multiajaxop", op, &extra).await?;
            }
        }
        Ok(())
    }

    async fn call(&self, path: &str, tag: &str, extra: &[(&str, &str)]) -> Result<Value, ConfirmError> {
        for wait in self.waits {
            match self.once(path, tag, extra).await {
                Err(ConfirmError::RateLimited) => sleep(wait).await,
                other => return other,
            }
        }
        self.once(path, tag, extra).await
    }

    async fn once(&self, path: &str, tag: &str, extra: &[(&str, &str)]) -> Result<Value, ConfirmError> {
        sleep(reserve(&self.exit, self.gap)).await;
        // 签名时间取发出前那一刻
        let time = totp::now();
        let key = totp::confirmation_key(&self.identity_secret, time, tag).ok_or(ConfirmError::NoSecret)?;
        let time = time.to_string();
        let query = Serializer::new(String::new())
            .extend_pairs([
                ("p", self.device_ids[0].as_str()),
                ("a", &self.steam_id),
                ("k", &key),
                ("t", &time),
                ("m", "react"),
                ("tag", tag),
            ])
            .extend_pairs(extra)
            .finish();
        let url = format!("{}/mobileconf/{path}", self.base);
        let request = if path == "multiajaxop" {
            self.client.post(url).header("Content-Type", "application/x-www-form-urlencoded; charset=UTF-8").body(query)
        } else {
            self.client.get(format!("{url}?{query}"))
        };
        let reply = request
            .header("Accept", "application/json, text/plain, */*")
            .header("Accept-Language", "en-US,en;q=0.9")
            .header("Cookie", &self.cookie)
            .send()
            .await
            .map_err(|error| ConfirmError::Http(web::explain(&error)))?;
        let status = reply.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            return Err(ConfirmError::RateLimited);
        }
        if status.is_redirection() || status == StatusCode::UNAUTHORIZED {
            return Err(ConfirmError::NeedLogin);
        }
        if !status.is_success() {
            return Err(ConfirmError::Http(format!("HTTP {status}")));
        }
        let body = reply.text().await.map_err(|error| ConfirmError::Http(web::explain(&error)))?;
        let json: Value = serde_json::from_str(&body).map_err(|_| ConfirmError::Http("返回的不是 JSON".to_owned()))?;
        if json["needauth"].as_bool() == Some(true) {
            return Err(ConfirmError::NeedLogin);
        }
        if json["success"].as_bool() != Some(true) && json["success"].as_i64() != Some(1) {
            // message 往往只是通用标题,原因在 detail
            let words = [text(&json["message"]), text(&json["detail"])].join(" ");
            let words = words.trim();
            return Err(ConfirmError::Refused(if words.is_empty() {
                "没说原因".to_owned()
            } else {
                words.to_owned()
            }));
        }
        Ok(json)
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    /// 依次用 `replies` 回答每个请求,返回收到的请求。
    async fn server(replies: Vec<(u16, &'static str)>) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = tokio::spawn(async move {
            let mut seen = Vec::new();
            for (status, body) in replies {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buffer = vec![0; 8192];
                let mut length = 0;
                loop {
                    length += socket.read(&mut buffer[length..]).await.unwrap();
                    let text = String::from_utf8_lossy(&buffer[..length]).to_lowercase();
                    if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                        let size = head.split("content-length: ").nth(1).and_then(|t| t.lines().next()?.parse().ok());
                        if rest.len() >= size.unwrap_or(0) {
                            break;
                        }
                    }
                }
                seen.push(String::from_utf8_lossy(&buffer[..length]).into_owned());
                let reply =
                    format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                socket.write_all(reply.as_bytes()).await.unwrap();
            }
            seen
        });
        (base, seen)
    }

    fn confirmer(base: String) -> Confirmer {
        let mut confirmer =
            Confirmer::new(None, "76561198000000001", "ZmFrZQ==", "android:from-mafile", "steamLoginSecure=x").unwrap();
        confirmer.client = Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        (confirmer.base, confirmer.gap, confirmer.waits) = (base, Duration::ZERO, [Duration::ZERO; 2]);
        confirmer
    }

    const LIST: &str = r#"{"success":true,"conf":[
        {"id":"11","nonce":"n1","type":2,"headline":"Alice","summary":["You give 1 item"],"creation_time":1700000000},
        {"id":12,"nonce":"n2","type":99,"type_name":"New Thing","summary":null}]}"#;

    #[tokio::test]
    async fn switches_device_id_then_answers_only_the_given_items() {
        let refused = r#"{"success":false,"message":"Oh nooooooes!","detail":"bad device"}"#;
        let ok = r#"{"success":true}"#;
        let (base, seen) = server(vec![(200, refused), (429, ""), (200, LIST), (200, ok), (200, ok)]).await;
        let mut confirmer = confirmer(base);
        let list = confirmer.list().await.unwrap();
        assert_eq!((list[0].kind_label(), list[1].kind_label()), ("交易报价", "New Thing"));
        confirmer.respond(&list[..1], false).await.unwrap();
        confirmer.respond(&list, true).await.unwrap();
        let seen = seen.await.unwrap();
        assert!(seen[0].contains("p=android%3Afrom-mafile"));
        assert!(seen[2].contains(&format!("p={}", totp::device_id("76561198000000001").replace(':', "%3A"))));
        assert!(seen[3].starts_with("GET /mobileconf/ajaxop?") && seen[3].contains("op=cancel&cid=11&ck=n1 "));
        assert!(seen[4].starts_with("POST /mobileconf/multiajaxop"));
        assert!(seen[4].ends_with("op=allow&cid%5B%5D=11&ck%5B%5D=n1&cid%5B%5D=12&ck%5B%5D=n2"));
    }

    #[tokio::test]
    async fn redirect_or_needauth_asks_to_log_in_again() {
        for reply in [(302, ""), (200, r#"{"success":false,"needauth":true}"#)] {
            let (base, _seen) = server(vec![reply]).await;
            assert!(matches!(confirmer(base).list().await, Err(ConfirmError::NeedLogin)));
        }
    }
}
