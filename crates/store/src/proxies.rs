//! 代理池配置:代理、代理组、账号绑定、账户分组关联的代理组。整份加密存在 settings 表,
//! JSON 结构和 Node 版相同(version 2)。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::groups::{clean_name, new_id};
use crate::{Error, Result, Store, account_key};

const SETTING: &str = "proxy.config";
const PURPOSE: &str = "proxy.config";
const VERSION: u32 = 2;
/// 用户名、主机里编号的位置
const INDEX: &str = "{n}";
const MAX_PROXIES: usize = 5000;
const MAX_POOL: u32 = 100_000;
const MAX_LOGINS: u32 = 10_000;
const NOTES_MAX: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    #[default]
    Http,
    Https,
}

impl Protocol {
    pub fn name(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// 一个固定出口 IP
    #[default]
    Static,
    /// 一个入口,提供商换出口 IP
    Rotating,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    /// 旧版的 blocked 是连得上但 Steam 页面打不开,现在只看连通
    #[serde(alias = "blocked")]
    Healthy,
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub status: CheckStatus,
    #[serde(default)]
    pub latency_ms: u64,
    #[serde(default)]
    pub ip: String,
    #[serde(default)]
    pub country: String,
    #[serde(default)]
    pub ips: Vec<String>,
    #[serde(default)]
    pub samples: u32,
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub checked_at: i64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Proxy {
    pub id: String,
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    #[serde(rename = "type")]
    pub kind: Kind,
    pub username: String,
    pub password: String,
    /// 轮换代理有几个 IP,每个账号固定用一个;0 为每个新连接都换
    pub pool_size: u32,
    /// 每分钟最多开始几次登录,0 不限
    pub logins_per_minute: u32,
    pub enabled: bool,
    pub notes: String,
    pub group_ids: Vec<String>,
    pub created_at: i64,
    pub check: Option<Check>,
}

impl Default for Proxy {
    fn default() -> Self {
        Self {
            id: String::new(),
            protocol: Protocol::Http,
            host: String::new(),
            port: 0,
            kind: Kind::Static,
            username: String::new(),
            password: String::new(),
            pool_size: 0,
            logins_per_minute: 0,
            enabled: true,
            notes: String::new(),
            group_ids: Vec::new(),
            created_at: 0,
            check: None,
        }
    }
}

/// 填好编号、可以直接连的代理地址。
#[derive(Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
}

impl Proxy {
    /// webshare 的「用户名-rotate」换成「用户名-编号」就是固定的一个 IP。
    fn username_template(&self) -> String {
        let has_index = self.username.contains(INDEX) || self.host.contains(INDEX);
        let cut = self.username.len().saturating_sub("-rotate".len());
        let rotate = self.username.get(cut..).is_some_and(|tail| tail.eq_ignore_ascii_case("-rotate"));
        if self.kind == Kind::Rotating && self.pool_size > 0 && !has_index && rotate {
            format!("{}-{INDEX}", &self.username[..cut])
        } else {
            self.username.clone()
        }
    }

    /// 按账号固定 IP:轮换、填了 IP 数量、知道编号写在哪。
    pub fn is_sticky(&self) -> bool {
        self.kind == Kind::Rotating
            && self.pool_size > 0
            && (self.host.contains(INDEX) || self.username_template().contains(INDEX))
    }

    pub fn endpoint(&self, index: u32) -> Endpoint {
        let fill = |text: &str| {
            if self.is_sticky() { text.replace(INDEX, &index.max(1).to_string()) } else { text.to_owned() }
        };
        Endpoint {
            protocol: self.protocol,
            host: fill(&self.host),
            port: self.port,
            username: fill(&self.username_template()),
            password: self.password.clone(),
        }
    }

    pub fn address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    fn same_endpoint(&self, other: &Self) -> bool {
        self.protocol == other.protocol
            && self.host.eq_ignore_ascii_case(&other.host)
            && self.port == other.port
            && self.username == other.username
    }

    fn same_connection(&self, other: &Self) -> bool {
        self.same_endpoint(other)
            && self.password == other.password
            && self.kind == other.kind
            && self.pool_size == other.pool_size
    }

    /// 检查并整理填的内容。
    fn checked(mut self) -> Result<Self> {
        self.host = self.host.trim().to_owned();
        self.username = self.username.trim().to_owned();
        self.notes = self.notes.trim().chars().take(NOTES_MAX).collect();
        if self.host.is_empty() {
            return Err(Error::invalid("请填写主机"));
        }
        let bracketed = self.host.starts_with('[') && self.host.ends_with(']');
        if !bracketed && self.host.contains(|ch: char| matches!(ch, ':' | '/' | '@') || ch.is_whitespace()) {
            return Err(Error::invalid("主机只填域名或 IP，协议、端口、账号密码分开填"));
        }
        if self.port == 0 {
            return Err(Error::invalid("端口要是 1 到 65535 的整数"));
        }
        if self.kind == Kind::Static {
            self.pool_size = 0;
        }
        if self.pool_size > MAX_POOL {
            return Err(Error::invalid(format!("IP 数量最多 {MAX_POOL}")));
        }
        if self.logins_per_minute > MAX_LOGINS {
            return Err(Error::invalid(format!("每分钟登录次数最多 {MAX_LOGINS}")));
        }
        if self.kind == Kind::Static && (self.host.contains(INDEX) || self.username.contains(INDEX)) {
            return Err(Error::invalid("带 {n} 的地址类型要选“轮换”，并填 IP 数量"));
        }
        if self.kind == Kind::Rotating
            && self.pool_size == 0
            && (self.host.contains(INDEX) || self.username.contains(INDEX))
        {
            return Err(Error::invalid("带 {n} 的地址要填 IP 数量"));
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyGroup {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum Binding {
    Direct,
    #[serde(rename_all = "camelCase")]
    Bind {
        #[serde(default)]
        proxy_ids: Vec<String>,
        #[serde(default)]
        group_ids: Vec<String>,
    },
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    version: u32,
    pub proxies: Vec<Proxy>,
    pub groups: Vec<ProxyGroup>,
    /// 账号键 → 绑定;没有的用代理池
    pub accounts: BTreeMap<String, Binding>,
    /// 账户分组 id → 关联的代理组
    pub account_groups: BTreeMap<String, Vec<String>>,
}

/// 账号能用哪些代理。
#[derive(PartialEq, Eq)]
pub enum Candidates<'a> {
    Direct,
    /// 绑定的代理全停用了:拒绝,不退回直连
    Refused(usize),
    Proxies(Vec<&'a Proxy>),
}

impl Config {
    /// 去掉指向不存在的代理 / 代理组的引用。
    fn tidy(&mut self) {
        self.version = VERSION;
        self.proxies.retain(|proxy| !proxy.id.is_empty() && !proxy.host.is_empty());
        let groups: HashSet<String> = self.groups.iter().map(|group| group.id.clone()).collect();
        let proxies: HashSet<String> = self.proxies.iter().map(|proxy| proxy.id.clone()).collect();
        for proxy in &mut self.proxies {
            proxy.group_ids.retain(|id| groups.contains(id));
        }
        self.accounts.retain(|_, binding| match binding {
            Binding::Direct => true,
            Binding::Bind { proxy_ids, group_ids } => {
                proxy_ids.retain(|id| proxies.contains(id));
                group_ids.retain(|id| groups.contains(id));
                !proxy_ids.is_empty() || !group_ids.is_empty()
            }
        });
        self.account_groups.retain(|_, linked| {
            linked.retain(|id| groups.contains(id));
            !linked.is_empty()
        });
    }

    pub fn find(&self, id: &str) -> Option<&Proxy> {
        self.proxies.iter().find(|proxy| proxy.id == id)
    }

    /// 被账号单独绑定的代理,不进公共池。
    pub fn pinned(&self) -> HashSet<&str> {
        self.accounts
            .values()
            .filter_map(|binding| match binding {
                Binding::Bind { proxy_ids, .. } => Some(proxy_ids),
                Binding::Direct => None,
            })
            .flatten()
            .map(String::as_str)
            .collect()
    }

    /// `account_group`:账号所在的账户分组,没有为空。
    pub fn candidates(&self, account: &str, account_group: &str) -> Candidates<'_> {
        let binding = self.accounts.get(&account_key(account));
        let (proxy_ids, group_ids): (&[String], &[String]) = match binding {
            Some(Binding::Direct) => return Candidates::Direct,
            Some(Binding::Bind { proxy_ids, group_ids }) => (proxy_ids, group_ids),
            None => (&[], &[]),
        };
        let linked = self.account_groups.get(account_group).map_or(&[][..], Vec::as_slice);
        let bound: Vec<&Proxy> = self
            .proxies
            .iter()
            .filter(|proxy| {
                proxy_ids.contains(&proxy.id)
                    || proxy.group_ids.iter().any(|id| group_ids.contains(id) || linked.contains(id))
            })
            .collect();
        if !bound.is_empty() {
            let total = bound.len();
            let enabled: Vec<&Proxy> = bound.into_iter().filter(|proxy| proxy.enabled).collect();
            return if enabled.is_empty() { Candidates::Refused(total) } else { Candidates::Proxies(enabled) };
        }
        let pinned = self.pinned();
        let pool: Vec<&Proxy> =
            self.proxies.iter().filter(|proxy| proxy.enabled && !pinned.contains(proxy.id.as_str())).collect();
        if pool.is_empty() { Candidates::Direct } else { Candidates::Proxies(pool) }
    }

    /// 新建(id 为空)或修改代理。连接方式变了就清掉检测结果。
    pub fn save_proxy(&mut self, proxy: Proxy) -> Result<()> {
        let mut proxy = proxy.checked()?;
        if self.proxies.iter().any(|other| other.id != proxy.id && other.same_endpoint(&proxy)) {
            return Err(Error::invalid("已经有同样的代理了"));
        }
        if let Some(old) = self.proxies.iter_mut().find(|other| other.id == proxy.id) {
            if !old.same_connection(&proxy) {
                proxy.check = None;
            }
            *old = proxy;
        } else {
            if self.proxies.len() >= MAX_PROXIES {
                return Err(Error::invalid(format!("最多 {MAX_PROXIES} 个代理")));
            }
            proxy.id = new_id()?;
            proxy.created_at = chrono::Utc::now().timestamp_millis();
            self.proxies.push(proxy);
        }
        Ok(())
    }

    pub fn remove_proxies(&mut self, ids: &BTreeSet<String>) {
        self.proxies.retain(|proxy| !ids.contains(&proxy.id));
        self.tidy();
    }

    /// 按列表导入;`template` 给出类型、分组等共同的设置。
    pub fn import(&mut self, text: &str, template: &Proxy) -> Result<Imported> {
        let mut result = Imported::default();
        for (index, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let proxy = parse_line(line, template);
            if let Ok(proxy) = &proxy
                && self.proxies.iter().any(|other| other.same_endpoint(proxy))
            {
                result.duplicates += 1;
                continue;
            }
            match proxy.and_then(|proxy| self.save_proxy(proxy)) {
                Ok(()) => result.added += 1,
                Err(error) => result.errors.push((index + 1, error.to_string())),
            }
        }
        Ok(result)
    }

    pub fn save_group(&mut self, id: &str, name: &str, color: &str) -> Result<()> {
        let name = clean_name(name)?;
        let lower = name.to_lowercase();
        if self.groups.iter().any(|group| group.id != id && group.name.to_lowercase() == lower) {
            return Err(Error::invalid(format!("已经有叫“{name}”的代理组了")));
        }
        match self.groups.iter_mut().find(|group| group.id == id) {
            Some(group) => (group.name, group.color) = (name, color.to_owned()),
            None => self.groups.push(ProxyGroup {
                id: new_id()?,
                name,
                color: color.to_owned(),
                created_at: chrono::Utc::now().timestamp_millis(),
            }),
        }
        Ok(())
    }

    pub fn remove_group(&mut self, id: &str) {
        self.groups.retain(|group| group.id != id);
        self.tidy();
    }

    /// `None` 为改回用代理池。
    pub fn bind(&mut self, names: &[String], binding: Option<&Binding>) {
        for name in names {
            match binding {
                Some(binding) => self.accounts.insert(account_key(name), binding.clone()),
                None => self.accounts.remove(&account_key(name)),
            };
        }
        self.tidy();
    }

    /// 把代理平均分给这些账号,每个账号绑一个;已经绑了别的账号的代理后分。
    pub fn distribute(&mut self, names: &[String], proxy_ids: &[String]) -> Result<()> {
        let keys: Vec<String> = names.iter().map(|name| account_key(name)).collect();
        let mut load: HashMap<&str, usize> = proxy_ids.iter().map(|id| (id.as_str(), 0)).collect();
        for (key, binding) in &self.accounts {
            if let Binding::Bind { proxy_ids, .. } = binding
                && !keys.contains(key)
            {
                for id in proxy_ids {
                    if let Some(count) = load.get_mut(id.as_str()) {
                        *count += 1;
                    }
                }
            }
        }
        let mut picks = Vec::new();
        for key in keys {
            let id =
                proxy_ids.iter().min_by_key(|id| load[id.as_str()]).ok_or_else(|| Error::invalid("选至少一个代理"))?;
            *load.get_mut(id.as_str()).expect("上面建的表") += 1;
            picks.push((key, Binding::Bind { proxy_ids: vec![id.clone()], group_ids: Vec::new() }));
        }
        self.accounts.extend(picks);
        self.tidy();
        Ok(())
    }

    pub fn link_account_group(&mut self, account_group: &str, group_ids: Vec<String>) {
        self.account_groups.insert(account_group.to_owned(), group_ids);
        self.tidy();
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Imported {
    pub added: usize,
    pub duplicates: usize,
    /// (行号, 原因);不带那一行的内容,里面可能有密码
    pub errors: Vec<(usize, String)>,
}

fn host_port(text: &str) -> Option<(&str, u16)> {
    let (host, port) = text.split_once(':')?;
    let valid = !host.is_empty() && !host.contains(|ch: char| ch == '@' || ch.is_whitespace());
    if valid && port.bytes().all(|byte| byte.is_ascii_digit()) { Some((host, port.parse().ok()?)) } else { None }
}

fn looks_like_host(host: &str) -> bool {
    host.contains('.') || host.eq_ignore_ascii_case("localhost")
}

fn parse_line(line: &str, template: &Proxy) -> Result<Proxy> {
    let mut proxy = template.clone();
    let mut text = line;
    if let Some((scheme, rest)) = line.split_once("://") {
        proxy.protocol = match scheme.to_lowercase().as_str() {
            "http" => Protocol::Http,
            "https" => Protocol::Https,
            other if other.starts_with("socks") => return Err(Error::invalid("暂不支持 SOCKS5 代理")),
            _ => return Err(Error::invalid("协议只支持 http 和 https")),
        };
        text = rest.trim_end_matches('/');
    }
    let ((host, port), credentials) = if let Some((left, right)) = text.rsplit_once('@') {
        match (host_port(left), host_port(right)) {
            // 标准写法 user:pass@host:port 优先
            (left_host, Some(found)) if looks_like_host(found.0) || left_host.is_none() => (found, left),
            (Some(found), _) => (found, right),
            _ => return Err(Error::invalid("认不出主机和端口")),
        }
    } else if let Some(found) = host_port(text) {
        (found, "")
    } else {
        let mut parts = text.splitn(3, ':');
        let found = match (parts.next(), parts.next()) {
            (Some(host), Some(port)) if !host.is_empty() => port.parse().ok().map(|port| (host, port)),
            _ => None,
        };
        match (found, parts.next()) {
            (Some(found), Some(credentials)) if credentials.contains(':') => (found, credentials),
            _ => return Err(Error::invalid("格式不对，应该像 host:port 或 host:port:user:pass")),
        }
    };
    let (username, password) = credentials.split_once(':').unwrap_or((credentials, ""));
    proxy.host = host.to_owned();
    proxy.port = port;
    proxy.username = username.to_owned();
    proxy.password = password.to_owned();
    proxy.checked()
}

impl Store {
    pub fn proxies(&self) -> Result<Config> {
        let Some(sealed) = self.setting::<String>(SETTING)? else { return Ok(Config::default()) };
        if sealed.is_empty() {
            return Ok(Config::default());
        }
        let value: serde_json::Value = serde_json::from_str(&self.vault.decrypt(&sealed, PURPOSE)?)?;
        if value.get("version").and_then(serde_json::Value::as_u64) != Some(u64::from(VERSION)) {
            return Err(Error::invalid("代理配置是很旧的格式，请先用新一点的网页版打开一次"));
        }
        let mut config: Config = serde_json::from_value(value)?;
        config.tidy();
        Ok(config)
    }

    pub fn set_proxies(&self, config: &Config) -> Result<()> {
        let mut config = config.clone();
        config.tidy();
        let sealed = self.vault.encrypt(&serde_json::to_string(&config)?, PURPOSE)?;
        self.set_setting(SETTING, &sealed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(lines: &str) -> Config {
        let mut config = Config::default();
        assert_eq!(config.import(lines, &Proxy::default()).unwrap().errors, []);
        config
    }

    #[test]
    fn import_accepts_every_common_format() {
        let config =
            with("1.1.1.1:80\n1.1.1.2:81:u:p:w\nhttps://u:p@a.com:82/\nb.com:83@u:p\n# 注释\n\nuser:8080@c.com:84");
        let list: Vec<_> = config
            .proxies
            .iter()
            .map(|p| (p.protocol.name(), p.address(), p.username.as_str(), p.password.as_str()))
            .collect();
        assert_eq!(
            list,
            [
                ("http", "1.1.1.1:80".into(), "", ""),
                ("http", "1.1.1.2:81".into(), "u", "p:w"),
                ("https", "a.com:82".into(), "u", "p"),
                ("http", "b.com:83".into(), "u", "p"),
                ("http", "c.com:84".into(), "user", "8080"),
            ]
        );
        let mut config = config;
        let again = config.import("1.1.1.1:80\nsocks5://a.com:1\nsecret\n1.1.1.1:99999", &Proxy::default()).unwrap();
        assert_eq!((again.added, again.duplicates), (0, 1));
        assert_eq!(again.errors.iter().map(|e| e.0).collect::<Vec<_>>(), [2, 3, 4]);
        assert!(!format!("{again:?}").contains("secret"));
    }

    #[test]
    fn webshare_rotate_becomes_sticky_index() {
        let mut proxy = Proxy { kind: Kind::Rotating, username: "me-rotate".into(), ..Proxy::default() };
        assert!(!proxy.is_sticky());
        assert_eq!(proxy.endpoint(3).username, "me-rotate");
        proxy.pool_size = 10;
        assert!(proxy.is_sticky());
        assert_eq!(proxy.endpoint(3).username, "me-3");
    }

    #[test]
    fn bound_accounts_never_fall_back_to_direct() {
        let mut config = with("a.com:1\nb.com:2");
        let first = config.proxies[0].id.clone();
        let bind = Binding::Bind { proxy_ids: vec![first.clone()], group_ids: vec![] };
        config.bind(&["Alice".into()], Some(&bind));
        let ids = |found: Candidates<'_>| match found {
            Candidates::Proxies(list) => list.iter().map(|p| p.host.clone()).collect::<Vec<_>>(),
            _ => vec![],
        };
        assert_eq!(ids(config.candidates("alice", "")), ["a.com"]);
        assert_eq!(ids(config.candidates("bob", "")), ["b.com"], "绑给账号的代理不进公共池");
        config.proxies[0].enabled = false;
        assert!(config.candidates("alice", "") == Candidates::Refused(1));
        config.remove_proxies(&BTreeSet::from([first]));
        assert_eq!(ids(config.candidates("alice", "")), ["b.com"], "绑定的删光了算没绑定");
        config.bind(&["alice".into()], Some(&Binding::Direct));
        assert!(config.candidates("alice", "") == Candidates::Direct);
    }

    #[test]
    fn distribute_spreads_evenly() {
        let mut config = with("a.com:1\nb.com:2");
        let ids: Vec<String> = config.proxies.iter().map(|p| p.id.clone()).collect();
        let names: Vec<String> = ["a", "b", "c", "d"].map(String::from).into();
        config.distribute(&names, &ids).unwrap();
        for id in &ids {
            let count = config
                .accounts
                .values()
                .filter(|b| matches!(b, Binding::Bind { proxy_ids, .. } if proxy_ids.contains(id)))
                .count();
            assert_eq!(count, 2);
        }
    }

    #[test]
    fn config_survives_storage() {
        let store = Store::in_memory().unwrap();
        let mut config = with("a.com:1:u:p");
        config.save_group("", "美国", "blue").unwrap();
        config.proxies[0].group_ids = vec![config.groups[0].id.clone(), "gone".into()];
        config.link_account_group("g", vec![config.groups[0].id.clone()]);
        store.set_proxies(&config).unwrap();
        let back = store.proxies().unwrap();
        assert_eq!(back.proxies[0].group_ids.len(), 1);
        assert!(matches!(back.candidates("x", "g"), Candidates::Proxies(list) if list.len() == 1));
    }
}
