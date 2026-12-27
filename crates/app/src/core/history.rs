//! 读消费记录和商店国家。

use std::sync::Arc;

use chrono::{Datelike, Local};
use steam::history::{self, Access, HistoryError};
use store::account_key;

use super::{Core, Event, Shared, online, pool};
use crate::log::Level;
use crate::money;

impl Core {
    /// 从新到旧读完一个账号的消费记录:每页发一次 [`Event::HistoryPage`],最后发 [`Event::HistoryDone`]。
    /// 不在线的用上次登录留下的网页 cookie。
    pub fn load_history(&mut self, name: String) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let key = account_key(&name);
            let result = shared.history(&name, &key).await;
            shared.send(Event::HistoryDone(key, result));
        });
    }
}

impl Shared {
    async fn history(&self, name: &str, key: &str) -> Result<bool, String> {
        let currency = {
            let store = self.store();
            let session = store.session(name).map_err(|error| error.to_string())?.unwrap_or_default();
            if session.cookie_header.is_empty() && !online::is_live(self, name) {
                return Err("这个账号没有网页会话，先登录一次再读".to_owned());
            }
            let accounts = store.accounts().map_err(|error| error.to_string())?;
            accounts.into_iter().find(|account| account.key() == key).and_then(|account| account.currency)
        };
        let session = self.web_session(name).await?;
        let proxy = self.proxy_for(name)?.map(|(proxy, slot)| pool::endpoint(&proxy, slot.index));
        let access =
            Access { proxy: proxy.as_ref(), steam_id: &session.steam_id, cookie_header: &session.cookie_header };
        let currency = currency.map_or("", money::iso);
        let on_page = |entries| self.send(Event::HistoryPage(key.to_owned(), entries));
        history::read(&access, currency, Local::now().year(), on_page).await.map_err(|error| match error {
            HistoryError::NeedLogin(_) => self.web_expired(name),
            error => error.to_string(),
        })
    }

    async fn store_country(&self, name: &str) -> Result<String, String> {
        let session = self.web_session(name).await?;
        let proxy = self.proxy_for(name)?.map(|(proxy, slot)| pool::endpoint(&proxy, slot.index));
        let access =
            Access { proxy: proxy.as_ref(), steam_id: &session.steam_id, cookie_header: &session.cookie_header };
        history::country(&access).await.map_err(|error| error.to_string())
    }
}

/// 登录后查一次账号的商店国家:美元钱包从币种看不出来。
pub async fn learn_country(shared: Arc<Shared>, name: String) {
    match shared.store_country(&name).await {
        Ok(country) if !country.is_empty() => {
            let saved = shared.store().update_profile(&name, "", &country);
            match saved {
                Ok(()) => shared.send(Event::Changed),
                Err(error) => shared.log(Level::Error, format!("{name}：{error}")),
            }
        }
        Ok(_) => {}
        Err(error) => shared.log(Level::Warn, format!("{name}：没查到商店国家：{error}")),
    }
}
