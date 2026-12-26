//! 连接 Steam CM 服务器。目录服务连不上时退回 cm0(国内常见),和 Node 版的 cm-fallback.ts 一致。

use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use steam_vent::{ConnectionError, ServerDiscoveryError, ServerList};
use tokio::sync::Mutex;
use tokio::time::timeout;

use crate::transport::{ConnectError, connect};

const DISCOVER_TIMEOUT: Duration = Duration::from_secs(8);
const LOGON_TIMEOUT: Duration = Duration::from_secs(20);
const FALLBACK_WS: &str = "cm0.steampowered.com:443";

#[derive(Debug, thiserror::Error)]
pub enum CmError {
    #[error("服务器列表无效：{0}")]
    ServerList(#[from] ServerDiscoveryError),
    #[error("连接 Steam 失败：{0}")]
    Connection(#[from] ConnectionError),
    #[error("{0}")]
    Connect(#[from] ConnectError),
    #[error("连接 Steam 超时")]
    Timeout,
}

/// 匿名连接检测的结果。
#[derive(Debug, Clone)]
pub struct Probe {
    /// 目录服务连不上,用的是备用服务器
    pub used_fallback: bool,
    /// Steam 看到的国家/地区代码
    pub country: String,
    pub elapsed: Duration,
}

fn fallback_list() -> Result<ServerList, CmError> {
    // 只走 WebSocket;ServerList 要求 TCP 列表不为空,这个地址不会被用到
    let unused_tcp = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    Ok(ServerList::new(vec![unused_tcp], vec![FALLBACK_WS.to_owned()])?)
}

/// 取服务器列表;第二个值表示是否用了备用服务器。
pub async fn server_list() -> Result<(ServerList, bool), CmError> {
    match timeout(DISCOVER_TIMEOUT, ServerList::discover()).await {
        Ok(Ok(list)) => Ok((list, false)),
        _ => Ok((fallback_list()?, true)),
    }
}

/// 用匿名身份登录一次,检查本机能不能连上 Steam。不涉及任何账号。
pub async fn probe_anonymous() -> Result<Probe, CmError> {
    let started = Instant::now();
    let (servers, used_fallback) = server_list().await?;
    let login = async {
        let (connection, link) = connect(&address_of(&servers), None).await?;
        Ok::<_, CmError>((connection.anonymous().await?, link))
    };
    let (connection, _link) = timeout(LOGON_TIMEOUT, login).await.map_err(|_| CmError::Timeout)??;
    Ok(Probe { used_fallback, country: connection.ip_country_code().unwrap_or_default(), elapsed: started.elapsed() })
}

const LIST_TTL: Duration = Duration::from_secs(3600);

/// 取一台 CM 服务器(`host:port`),每次换一台。列表缓存一小时,用的是备用服务器就下次重新查。
pub async fn pick_server() -> Result<String, CmError> {
    static CACHE: Mutex<Option<(ServerList, Instant)>> = Mutex::const_new(None);
    let mut cache = CACHE.lock().await;
    if let Some((list, at)) = &*cache
        && at.elapsed() < LIST_TTL
    {
        return Ok(address_of(list));
    }
    let (list, used_fallback) = server_list().await?;
    let address = address_of(&list);
    *cache = (!used_fallback).then(|| (list, Instant::now()));
    Ok(address)
}

fn address_of(list: &ServerList) -> String {
    let url = list.pick_ws();
    url.trim_start_matches("wss://").trim_end_matches("/cmsocket/").to_owned()
}
