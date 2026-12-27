//! 悠悠有品:拿到的 token、账号绑定的 token 和发货开关。表和字段跟 Node 版的 src/store/uu.ts 相同。

use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::db::now_iso;
use crate::{Result, Store, account_key};

const TOKEN_PURPOSE: &str = "uu.token_entry";
const DELIVERY_PURPOSE: &str = "uu.delivery_token";
const SETTINGS: &str = "uu.delivery.settings";
/// 桌面版第一次读悠悠的数据之后就有
const ADOPTED: &str = "uu.desktop.adopted";
const GAMES: [&str; 2] = ["730", "440"];

/// 拿到的一个 token。按悠悠账号发放,不分游戏。不认识的字段原样留着。
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UuToken {
    pub token: String,
    #[serde(deserialize_with = "text")]
    pub user_id: String,
    #[serde(deserialize_with = "text")]
    pub nickname: String,
    #[serde(deserialize_with = "text")]
    pub linked_steam_id: String,
    pub jwt_exp: Option<f64>,
    #[serde(deserialize_with = "text")]
    pub acquired_at: String,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

fn text<'de, D: serde::Deserializer<'de>>(input: D) -> std::result::Result<String, D::Error> {
    Ok(plain(&Value::deserialize(input)?))
}

fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

impl UuToken {
    pub fn new(token: &str, user_id: &str, nickname: &str, linked_steam_id: &str, expires: Option<i64>) -> Self {
        Self {
            token: token.to_owned(),
            user_id: user_id.to_owned(),
            nickname: nickname.to_owned(),
            linked_steam_id: linked_steam_id.to_owned(),
            jwt_exp: expires.map(|at| at as f64),
            acquired_at: now_iso(),
            other: Map::new(),
        }
    }

    /// 悠悠账号的编号;没有时是 token 的哈希。
    pub fn id(&self) -> String {
        if !self.user_id.is_empty() {
            return self.user_id.clone();
        }
        let digest = Sha256::digest(self.token.as_bytes());
        let hex: String = digest[..8].iter().map(|byte| format!("{byte:02x}")).collect();
        format!("h{hex}")
    }
}

/// 一个 Steam 账号绑定的 token 和开关。`config` 是 Node 版存的整份 JSON。
#[derive(Clone, Default)]
pub struct UuBinding {
    pub account: String,
    pub token: String,
    pub config: Map<String, Value>,
}

impl UuBinding {
    pub fn new(account: &str, token: &UuToken) -> Self {
        let config = json!({
            "gameId": "730", "nickname": token.nickname, "userId": token.user_id, "jwtExp": token.jwt_exp,
            "boundAt": now_iso(), "delivery": {}, "listAuto": false, "listConfig": null,
        });
        let Value::Object(config) = config else { unreachable!() };
        Self { account: account.trim().to_owned(), token: token.token.clone(), config }
    }

    pub fn nickname(&self) -> String {
        self.config.get("nickname").map(plain).unwrap_or_default()
    }

    pub fn user_id(&self) -> String {
        self.config.get("userId").map(plain).unwrap_or_default()
    }

    /// token 到期的时间,秒
    pub fn expires(&self) -> Option<i64> {
        self.config.get("jwtExp")?.as_f64().map(|at| at as i64)
    }

    /// 这个游戏的自动发货开着没有。
    pub fn delivers(&self, app: u32) -> bool {
        let app = app.to_string();
        match self.config.get("delivery") {
            Some(Value::Object(games)) => games.get(&app).is_some_and(|game| game["auto"] == true),
            // 早先只有一个游戏一个开关,没写就是开着
            _ => {
                let game = self.config.get("gameId").map(plain).unwrap_or_default();
                let game = if matches!(game.as_str(), "730" | "cs2" | "csgo") { "730" } else { "440" };
                game == app && self.config.get("auto") != Some(&Value::Bool(false))
            }
        }
    }

    pub fn set_delivers(&mut self, app: u32, on: bool) {
        let app = app.to_string();
        let games: Map<String, Value> = GAMES
            .iter()
            .map(|game| {
                let auto = if *game == app { on } else { self.delivers(game.parse().unwrap_or(0)) };
                ((*game).to_owned(), json!({"auto": auto}))
            })
            .collect();
        self.config.remove("auto");
        self.config.insert("delivery".into(), games.into());
    }

    /// CS2 自动上架开着没有。
    pub fn lists(&self) -> bool {
        self.config.get("listAuto") == Some(&Value::Bool(true))
    }

    pub fn set_lists(&mut self, on: bool) {
        self.config.insert("listAuto".into(), on.into());
    }

    /// 上架的设置(黑白名单、最高价等),没有是 null。
    pub fn list_config(&self) -> &Value {
        self.config.get("listConfig").unwrap_or(&Value::Null)
    }
}

impl Store {
    pub fn uu_tokens(&self) -> Result<Vec<UuToken>> {
        let mut statement = self.db.prepare("SELECT data FROM uu_tokens ORDER BY position")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        rows.iter().map(|sealed| Ok(serde_json::from_str(&self.vault.decrypt(sealed, TOKEN_PURPOSE)?)?)).collect()
    }

    /// 同一个悠悠账号的换成新的。
    pub fn save_uu_token(&self, token: &UuToken) -> Result<()> {
        let sealed = self.vault.encrypt(&serde_json::to_string(token)?, TOKEN_PURPOSE)?;
        self.db.execute(
            "INSERT INTO uu_tokens (id, position, linked_steam_id, data, updated_at)
             VALUES (?, (SELECT COALESCE(MAX(position), -1) + 1 FROM uu_tokens), ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET linked_steam_id = excluded.linked_steam_id, data = excluded.data,
                updated_at = excluded.updated_at",
            params![token.id(), token.linked_steam_id, sealed, now_iso()],
        )?;
        Ok(())
    }

    pub fn remove_uu_token(&self, id: &str) -> Result<()> {
        self.db.execute("DELETE FROM uu_tokens WHERE id = ?", [id])?;
        Ok(())
    }

    pub fn uu_bindings(&self) -> Result<Vec<UuBinding>> {
        let mut statement = self.db.prepare("SELECT account_name, token, config FROM uu_delivery ORDER BY position")?;
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(account, token, config)| {
                let token = self.vault.decrypt(&token, DELIVERY_PURPOSE)?;
                Ok(UuBinding { account, token, config: serde_json::from_str(&config)? })
            })
            .collect()
    }

    /// 一个账号只绑一个 token,原来的换掉。
    pub fn save_uu_binding(&self, binding: &UuBinding) -> Result<()> {
        let sealed = self.vault.encrypt(&binding.token, DELIVERY_PURPOSE)?;
        self.db.execute(
            "INSERT INTO uu_delivery (account_name, position, token, config, updated_at)
             VALUES (?, (SELECT COALESCE(MAX(position), -1) + 1 FROM uu_delivery), ?, ?, ?)
             ON CONFLICT(account_name) DO UPDATE SET token = excluded.token, config = excluded.config,
                updated_at = excluded.updated_at",
            params![binding.account, sealed, serde_json::to_string(&binding.config)?, now_iso()],
        )?;
        Ok(())
    }

    /// 解绑,并删掉这个悠悠账号的 token(以前可能存过几条)。
    pub fn remove_uu_binding(&self, binding: &UuBinding) -> Result<()> {
        let user_id = binding.user_id();
        let tokens = self.uu_tokens()?;
        self.transaction(|| {
            for token in &tokens {
                if token.token == binding.token || (!user_id.is_empty() && token.user_id == user_id) {
                    self.remove_uu_token(&token.id())?;
                }
            }
            for other in self.uu_bindings()? {
                if account_key(&other.account) == account_key(&binding.account) {
                    self.db.execute("DELETE FROM uu_delivery WHERE account_name = ?", [&other.account])?;
                }
            }
            Ok(())
        })
    }

    /// 桌面版第一次用这份数据时把自动开关全关掉,返回关了几个账号的。
    /// 开关是从网页版带过来的:网页版可能还开着,两边一起发货会抢同一笔报价。
    pub fn adopt_uu(&self) -> Result<usize> {
        if self.setting::<bool>(ADOPTED)?.is_some() {
            return Ok(0);
        }
        let bindings = self.uu_bindings()?;
        self.transaction(|| {
            let mut stopped = 0;
            for mut binding in bindings {
                if binding.lists() || binding.delivers(730) || binding.delivers(440) {
                    binding.set_delivers(730, false);
                    binding.set_delivers(440, false);
                    binding.set_lists(false);
                    self.save_uu_binding(&binding)?;
                    stopped += 1;
                }
            }
            self.set_setting(ADOPTED, &true)?;
            Ok(stopped)
        })
    }

    /// 多久看一次订单,毫秒;没设过是 `None`。
    pub fn uu_interval(&self) -> Result<Option<u64>> {
        Ok(self
            .setting::<Value>(SETTINGS)?
            .and_then(|settings| settings["pollIntervalMs"].as_f64())
            .map(|ms| ms as u64))
    }

    pub fn set_uu_interval(&self, ms: u64) -> Result<()> {
        self.set_setting(SETTINGS, &json!({"pollIntervalMs": ms}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_kept_one_per_person() {
        let store = Store::in_memory().unwrap();
        let old: UuToken =
            serde_json::from_str(r#"{"token":"a","userId":7,"nickname":null,"jwtExp":null,"x":1}"#).unwrap();
        assert_eq!((old.id().as_str(), old.nickname.as_str(), &old.other["x"]), ("7", "", &json!(1)));
        store.save_uu_token(&old).unwrap();
        store.save_uu_token(&UuToken::new("b", "7", "n", "765", Some(9))).unwrap();
        let nameless = UuToken::new("abc", "", "", "", None);
        assert_eq!(nameless.id(), "hba7816bf8f01cfea");
        store.save_uu_token(&nameless).unwrap();
        let tokens: Vec<_> = store.uu_tokens().unwrap().into_iter().map(|token| token.token).collect();
        assert_eq!(tokens, ["b", "abc"]);
        store.remove_uu_token(&nameless.id()).unwrap();
        assert_eq!(store.uu_tokens().unwrap().len(), 1);
    }

    #[test]
    fn switches_come_back_and_old_ones_are_understood() {
        let store = Store::in_memory().unwrap();
        let token = UuToken::new("t", "7", "n", "", Some(9));
        let mut binding = UuBinding::new("Alice", &token);
        binding.set_delivers(440, true);
        store.save_uu_token(&token).unwrap();
        store.save_uu_binding(&binding).unwrap();
        let back = &store.uu_bindings().unwrap()[0];
        assert_eq!((back.token.as_str(), back.user_id(), back.expires()), ("t", "7".into(), Some(9)));
        assert_eq!((back.delivers(730), back.delivers(440), back.lists()), (false, true, false));
        let old = |config: &str| UuBinding { config: serde_json::from_str(config).unwrap(), ..UuBinding::default() };
        assert!(old(r#"{"gameId":"730"}"#).delivers(730) && !old(r#"{"gameId":"730"}"#).delivers(440));
        assert!(!old(r#"{"gameId":"440","auto":false}"#).delivers(440));
        store.remove_uu_binding(&UuBinding { account: "alice".into(), ..binding }).unwrap();
        assert!(store.uu_bindings().unwrap().is_empty() && store.uu_tokens().unwrap().is_empty());
    }

    #[test]
    fn switches_from_the_web_version_start_off() {
        let store = Store::in_memory().unwrap();
        let mut binding = UuBinding::new("a", &UuToken::default());
        binding.set_delivers(730, true);
        binding.set_lists(true);
        store.save_uu_binding(&binding).unwrap();
        assert_eq!(store.adopt_uu().unwrap(), 1);
        let off = &store.uu_bindings().unwrap()[0];
        assert!(!off.delivers(730) && !off.lists());
        store.save_uu_binding(&binding).unwrap();
        assert_eq!(store.adopt_uu().unwrap(), 0, "之后自己开的不动");
        assert!(store.uu_bindings().unwrap()[0].delivers(730));
        assert_eq!(store.uu_interval().unwrap(), None);
        store.set_uu_interval(90_000).unwrap();
        assert_eq!(store.uu_interval().unwrap(), Some(90_000));
    }
}
