//! 给账号挑代理,和按代理限制登录速度。分配只记在内存里,重启后重新分。

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use steam::transport;
use store::account_key;
use store::proxies::{Candidates, CheckStatus, Config, Protocol, Proxy};
use tokio::time::{Instant, sleep};

const WINDOW: Duration = Duration::from_secs(60);
/// 排队时最多隔这么久重看一次限制(设置可能改了)
const RECHECK: Duration = Duration::from_secs(5);

/// 账号用着的代理和编号;不按账号固定 IP 的编号为 0。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub proxy_id: String,
    pub index: u32,
}

type Window = Arc<tokio::sync::Mutex<VecDeque<Instant>>>;

#[derive(Default)]
pub struct Pool {
    slots: Mutex<HashMap<String, Slot>>,
    windows: Mutex<HashMap<String, Window>>,
}

pub fn endpoint(proxy: &Proxy, index: u32) -> transport::Proxy {
    let endpoint = proxy.endpoint(index);
    transport::Proxy {
        https: endpoint.protocol == Protocol::Https,
        host: endpoint.host,
        port: endpoint.port,
        username: endpoint.username,
        password: endpoint.password,
    }
}

fn random(below: usize) -> usize {
    let mut bytes = [0; 8];
    // 只用来分散负载,失败时总挑第一个也行
    let _ = getrandom::fill(&mut bytes);
    (u64::from_le_bytes(bytes) % below.max(1) as u64) as usize
}

fn still_valid(slot: &Slot, usable: &[&Proxy]) -> bool {
    usable.iter().any(|proxy| {
        proxy.id == slot.proxy_id
            && if proxy.is_sticky() { (1..=proxy.pool_size).contains(&slot.index) } else { slot.index == 0 }
    })
}

/// 健康或没测过的优先;按「账号数 / IP 数」挑最空的,固定 IP 的再挑用的人最少的编号。
fn pick(others: &[&Slot], usable: &[&Proxy]) -> Slot {
    let healthy = |proxy: &&&Proxy| proxy.check.as_ref().is_none_or(|check| check.status == CheckStatus::Healthy);
    let good: Vec<&Proxy> = usable.iter().filter(healthy).copied().collect();
    let candidates = if good.is_empty() { usable } else { &good };
    let load = |proxy: &Proxy| {
        let used = others.iter().filter(|slot| slot.proxy_id == proxy.id).count();
        used as f64 / if proxy.is_sticky() { f64::from(proxy.pool_size) } else { 1.0 }
    };
    let least = candidates.iter().map(|proxy| load(proxy)).fold(f64::INFINITY, f64::min);
    let lightest: Vec<&Proxy> = candidates.iter().copied().filter(|proxy| load(proxy) <= least).collect();
    let proxy = lightest[random(lightest.len())];
    let index = if proxy.is_sticky() {
        let mut users: HashMap<u32, usize> = HashMap::new();
        for slot in others.iter().filter(|slot| slot.proxy_id == proxy.id) {
            *users.entry(slot.index).or_default() += 1;
        }
        let start = random(proxy.pool_size as usize) as u32;
        (0..proxy.pool_size)
            .map(|step| (start + step) % proxy.pool_size + 1)
            .min_by_key(|index| users.get(index).copied().unwrap_or(0))
            .unwrap_or(1)
    } else {
        0
    };
    Slot { proxy_id: proxy.id.clone(), index }
}

impl Pool {
    /// 这个账号用哪个代理;None 为直连。绑定的代理全停用时报错,不退回直连。
    pub fn resolve(&self, config: &Config, account: &str, group: &str) -> Result<Option<(Proxy, Slot)>, String> {
        let usable = match config.candidates(account, group) {
            Candidates::Direct => return Ok(None),
            Candidates::Refused(count) => {
                return Err(format!("绑定的 {count} 个代理都已停用，请到代理管理启用，或改这个账号的代理设置"));
            }
            Candidates::Proxies(usable) => usable,
        };
        let key = account_key(account);
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = match slots.get(&key) {
            Some(slot) if still_valid(slot, &usable) => slot.clone(),
            _ => {
                let others: Vec<&Slot> = slots.iter().filter(|(other, _)| **other != key).map(|(_, s)| s).collect();
                let slot = pick(&others, &usable);
                slots.insert(key, slot.clone());
                slot
            }
        };
        let proxy = usable.into_iter().find(|proxy| proxy.id == slot.proxy_id).expect("从可用的里挑的");
        Ok(Some((proxy.clone(), slot)))
    }

    pub fn slot(&self, key: &str) -> Option<Slot> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner).get(key).cloned()
    }

    pub fn slots(&self) -> HashMap<String, Slot> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// 等到这个代理能再开始一次登录。`limit` 现取现用,0 不限;要等时先调一次 `waiting`。
    pub async fn login_turn(&self, proxy_id: &str, limit: impl Fn() -> u32, waiting: impl FnOnce()) {
        let window = {
            let mut windows = self.windows.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(windows.entry(proxy_id.to_owned()).or_default())
        };
        let mut waiting = Some(waiting);
        // tokio 的锁按先来后到放行,拿着它等就是排队
        let mut starts = match window.try_lock() {
            Ok(starts) => starts,
            Err(_) => {
                waiting.take().expect("还没用过")();
                window.lock().await
            }
        };
        loop {
            let now = Instant::now();
            while starts.front().is_some_and(|at| *at + WINDOW <= now) {
                starts.pop_front();
            }
            let limit = limit() as usize;
            if limit == 0 || starts.len() < limit {
                starts.push_back(now);
                return;
            }
            if let Some(waiting) = waiting.take() {
                waiting();
            }
            let free = starts[starts.len() - limit] + WINDOW;
            sleep((free - now).min(RECHECK)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use store::proxies::{Binding, Kind};

    use super::*;

    fn config(count: usize) -> Config {
        let mut config = Config::default();
        for index in 0..count {
            let proxy = Proxy { host: format!("p{index}.com"), port: 80, ..Proxy::default() };
            config.save_proxy(proxy).unwrap();
        }
        config
    }

    #[test]
    fn accounts_spread_out_and_keep_their_proxy() {
        let config = config(3);
        let pool = Pool::default();
        let mut used = Vec::new();
        for name in ["a", "b", "c"] {
            let (proxy, slot) = pool.resolve(&config, name, "").unwrap().unwrap();
            assert_eq!(pool.resolve(&config, name, "").unwrap().unwrap().1, slot);
            assert!(!used.contains(&proxy.id));
            used.push(proxy.id);
        }
        assert!(pool.resolve(&Config::default(), "a", "").unwrap().is_none());
    }

    #[test]
    fn sticky_indexes_do_not_repeat_and_disabled_binding_refuses() {
        let mut config = Config::default();
        let sticky = Proxy {
            host: "p.com".into(),
            port: 80,
            username: "u-rotate".into(),
            kind: Kind::Rotating,
            pool_size: 4,
            ..Proxy::default()
        };
        config.save_proxy(sticky).unwrap();
        let pool = Pool::default();
        let mut seen: Vec<u32> =
            ["a", "b", "c", "d"].iter().map(|n| pool.resolve(&config, n, "").unwrap().unwrap().1.index).collect();
        seen.sort_unstable();
        assert_eq!(seen, [1, 2, 3, 4]);
        let id = config.proxies[0].id.clone();
        config.bind(&["a".into()], Some(&Binding::Bind { proxy_ids: vec![id], group_ids: vec![] }));
        config.proxies[0].enabled = false;
        assert!(pool.resolve(&config, "a", "").is_err());
        assert!(pool.resolve(&config, "b", "").unwrap().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn logins_wait_for_the_window() {
        let pool = Pool::default();
        let started = Instant::now();
        let mut queued = 0;
        for _ in 0..5 {
            pool.login_turn("p", || 2, || queued += 1).await;
        }
        assert_eq!(started.elapsed().as_secs(), 120);
        assert_eq!(queued, 2);
    }
}
