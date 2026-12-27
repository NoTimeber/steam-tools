//! 普通网页请求:客户端、Steam 时间、代理出口 IP 检测。

use std::time::{Duration, Instant};

use reqwest::redirect::Policy;
use reqwest::{Client, StatusCode};
use serde::Deserialize;

use crate::totp;
use crate::transport::Proxy;

/// Steam 对老版本 Chrome 的 UA 直接回 429,要用够新的
pub const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/150.0.0.0 Safari/537.36";
const TIMEOUT: Duration = Duration::from_secs(30);
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
const IP_URLS: [&str; 2] = ["https://ipinfo.io/json", "https://api.ipify.org?format=json"];
const TIME_URL: &str = "https://api.steampowered.com/ITwoFactorService/QueryTime/v1/";

/// 一个网页客户端;不自动跟着跳转(被带去登录页要能看出来)。
pub fn client(proxy: Option<&Proxy>) -> reqwest::Result<Client> {
    let builder = Client::builder()
        .user_agent(USER_AGENT)
        .redirect(Policy::none())
        .timeout(TIMEOUT)
        .pool_max_idle_per_host(1)
        .pool_idle_timeout(Duration::from_secs(60));
    match proxy {
        Some(proxy) => {
            let scheme = if proxy.https { "https" } else { "http" };
            let mut target = reqwest::Proxy::all(format!("{scheme}://{}:{}", proxy.host, proxy.port))?;
            if !proxy.username.is_empty() {
                target = target.basic_auth(&proxy.username, &proxy.password);
            }
            builder.proxy(target).build()
        }
        None => builder.build(),
    }
}

/// 下载公开图片用的客户端:不走代理,CDN 换域名时跟着跳转。
pub fn picture_client() -> reqwest::Result<Client> {
    Client::builder().user_agent(USER_AGENT).redirect(Policy::limited(3)).timeout(TIMEOUT).build()
}

/// 查 Steam 时间并记下和本机的差;失败就继续按本机时间。返回差了几秒。
pub async fn sync_time() -> Option<i64> {
    #[derive(Deserialize)]
    struct Reply {
        response: Time,
    }
    #[derive(Deserialize)]
    struct Time {
        server_time: serde_json::Value,
    }
    let sent = Instant::now();
    let request = client(None).ok()?.post(TIME_URL).header("Content-Length", "0").timeout(CHECK_TIMEOUT);
    let reply: Reply = request.send().await.ok()?.error_for_status().ok()?.json().await.ok()?;
    let server = match reply.response.server_time {
        serde_json::Value::String(text) => text.parse().ok()?,
        other => other.as_i64()?,
    };
    totp::set_offset(0);
    let offset = server + sent.elapsed().as_secs() as i64 / 2 - totp::now();
    totp::set_offset(offset);
    Some(offset)
}

/// 代理检测的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExitCheck {
    pub latency: Duration,
    pub ip: String,
    pub country: String,
    pub ips: Vec<String>,
    pub samples: u32,
}

/// 经代理查出口 IP。`proxies` 是要采样的地址(静态一个,轮换几个),第一个不通就算不通。
pub async fn check_proxy(proxies: &[Proxy]) -> Result<ExitCheck, String> {
    let mut check = ExitCheck::default();
    for (index, proxy) in proxies.iter().enumerate() {
        let started = Instant::now();
        match exit_ip(proxy).await {
            Ok((ip, country)) => {
                check.samples += 1;
                if index == 0 {
                    check.latency = started.elapsed();
                    check.ip.clone_from(&ip);
                    check.country = country;
                }
                if !ip.is_empty() && !check.ips.contains(&ip) {
                    check.ips.push(ip);
                }
            }
            Err(error) if index == 0 => return Err(error),
            Err(_) => {}
        }
    }
    Ok(check)
}

async fn exit_ip(proxy: &Proxy) -> Result<(String, String), String> {
    #[derive(Deserialize)]
    struct Reply {
        #[serde(default)]
        ip: String,
        #[serde(default)]
        country: String,
    }
    let client = client(Some(proxy)).map_err(|error| explain(&error))?;
    let mut last = String::new();
    for url in IP_URLS {
        let reply = client.get(url).timeout(CHECK_TIMEOUT).send().await.map_err(|error| explain(&error))?;
        match reply.status() {
            StatusCode::PROXY_AUTHENTICATION_REQUIRED => return Err("代理账号或密码不对".to_owned()),
            status if !status.is_success() => last = format!("查出口 IP 的网站回了 HTTP {status}"),
            _ => {
                let reply: Reply = reply.json().await.map_err(|error| explain(&error))?;
                return Ok((reply.ip.chars().take(64).collect(), reply.country.chars().take(8).collect()));
            }
        }
    }
    Err(last)
}

/// 网络错误的原因。不带地址:地址里可能有参数和签名。
pub fn explain(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        return "超时".to_owned();
    }
    let mut source: &dyn std::error::Error = error;
    while let Some(next) = source.source() {
        source = next;
    }
    let text = source.to_string();
    if text.contains("407") || text.contains("proxy authentication") {
        "代理账号或密码不对".to_owned()
    } else if std::ptr::eq(source, error as &dyn std::error::Error) {
        "请求失败".to_owned()
    } else {
        text
    }
}
