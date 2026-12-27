//! 读库存和下载物品小图。

use std::collections::HashMap;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use cpui::Bitmap;
use steam::cs2::Extras;
use steam::inventory::{self, InventoryError, Item};
use steam::web;
use store::account_key;
use tokio::sync::{Semaphore, oneshot};
use tokio::time::{sleep, timeout};

use super::online::Order;
use super::{Core, Event, Shared, online, pool};

const GC_TIMEOUT: Duration = Duration::from_secs(20);
/// 刚登录时网页 cookie 可能还没换好,等它几秒
const COOKIE_TRIES: u32 = 10;
const ICONS_AT_ONCE: usize = 6;

/// 账号任务收到的“连上 CS2 GC,把物品的磨损和冷却给我”。
pub type Ask = oneshot::Sender<Result<Arc<Extras>, String>>;

impl Core {
    /// 先让账号进 CS2、连上 GC(交易冷却和磨损靠它),再读社区库存。
    pub fn load_inventory(&mut self, name: String) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let result = shared.inventory(&name).await;
            shared.send(Event::Inventory(account_key(&name), result));
        });
    }

    /// 下载小图,每张发一次 [`Event::Icon`]。
    pub fn load_icons(&mut self, urls: Vec<String>) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let Ok(client) = web::picture_client() else { return };
            let slots = Arc::new(Semaphore::new(ICONS_AT_ONCE));
            for url in urls {
                let (shared, client, slots) = (Arc::clone(&shared), client.clone(), Arc::clone(&slots));
                tokio::spawn(async move {
                    let _slot = slots.acquire_owned().await;
                    let bytes = inventory::icon(&client, &url).await;
                    let bitmap = bytes.and_then(|bytes| Bitmap::from_png(&bytes).ok());
                    shared.send(Event::Icon(url, bitmap));
                });
            }
        });
    }
}

impl Shared {
    async fn inventory(&self, name: &str) -> Result<Vec<Item>, String> {
        let key = account_key(name);
        let offline = || "账号不在线，登录后再看库存".to_owned();
        let orders = {
            let live = self.live.lock().unwrap_or_else(PoisonError::into_inner);
            live.get(&key).map(online::Live::orders).ok_or_else(offline)?
        };
        let (ask, answer) = oneshot::channel();
        orders.send(Order::Extras(ask)).map_err(|_| offline())?;
        let extras = match timeout(GC_TIMEOUT, answer).await {
            Ok(Ok(Ok(extras))) => extras,
            Ok(Ok(Err(reason))) => return Err(format!("CS2 GC 没连上（{reason}），过会再刷新库存")),
            Ok(Err(_)) => return Err("和 Steam 的连接断了，重连后再刷新库存".to_owned()),
            Err(_) => return Err("CS2 GC 没连上（超时），交易冷却和磨损要靠它，过会再刷新库存".to_owned()),
        };
        let session = self.web_session(name).await?;
        let proxy = self.proxy_for(name)?.map(|(proxy, slot)| pool::endpoint(&proxy, slot.index));
        let result = inventory::fetch(proxy.as_ref(), &session.steam_id, &session.cookie_header, &extras).await;
        result.map_err(|error| {
            if error == InventoryError::NeedLogin && online::refresh_web(self, name) {
                return "网页登录过期了，正在自动刷新，过几秒再试".to_owned();
            }
            error.to_string()
        })
    }

    async fn web_session(&self, name: &str) -> Result<store::Session, String> {
        for _ in 0..COOKIE_TRIES {
            let session = self.store().session(name).map_err(|error| error.to_string())?.unwrap_or_default();
            if !session.cookie_header.is_empty() {
                return Ok(session);
            }
            sleep(Duration::from_secs(1)).await;
        }
        Err("网页登录还没好，过几秒再试".to_owned())
    }
}

/// 界面上用的小图:没有的在下载,`None` 是下载失败。
pub type Icons = HashMap<String, Option<Bitmap>>;

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use store::Store;

    use super::*;

    /// 要联网:STEAM_TOOLS_ICON 是一张公开的物品小图地址。
    #[test]
    #[ignore = "要联网"]
    fn real_icons_decode() {
        let url = std::env::var("STEAM_TOOLS_ICON").unwrap();
        let mut core = Core::new(Store::in_memory().unwrap());
        core.load_icons(vec![url.clone()]);
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(30) {
            for event in core.drain() {
                if let Event::Icon(found, bitmap) = event {
                    assert_eq!(found, url);
                    assert!(bitmap.unwrap().size().0 > 0);
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("没下载到");
    }
}
