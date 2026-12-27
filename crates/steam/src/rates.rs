//! 美元汇率,只用来在界面上比较各币种的价格。

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;

pub const SOURCE: &str = "exchange-rate-api";
const URL: &str = "https://open.er-api.com/v6/latest/USD";
const TIMEOUT: Duration = Duration::from_secs(20);

/// 1 美元能换多少:币种 ISO 代码 → 数量。
pub async fn fetch() -> Result<BTreeMap<String, f64>, String> {
    let client = reqwest::Client::builder().user_agent("steam-tools").timeout(TIMEOUT).build();
    let work = async { client?.get(URL).send().await?.error_for_status()?.text().await };
    parse(&work.await.map_err(|error| format!("汇率没查到：{error}"))?)
}

fn parse(text: &str) -> Result<BTreeMap<String, f64>, String> {
    #[derive(Deserialize)]
    struct Reply {
        rates: BTreeMap<String, f64>,
    }
    let mut rates = serde_json::from_str::<Reply>(text).map_err(|_| "汇率的回应认不出来")?.rates;
    rates.retain(|_, rate| rate.is_finite() && *rate > 0.0);
    if rates.is_empty() {
        return Err("汇率的回应里没有汇率".to_owned());
    }
    rates.insert("USD".to_owned(), 1.0);
    Ok(rates)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_rates_are_dropped() {
        let rates = parse(r#"{"result":"success","rates":{"CNY":7.1,"XXX":0,"JPY":150}}"#).unwrap();
        assert_eq!(
            rates.into_iter().collect::<Vec<_>>(),
            [("CNY".to_owned(), 7.1), ("JPY".to_owned(), 150.0), ("USD".to_owned(), 1.0)]
        );
        assert!(parse(r#"{"rates":{}}"#).is_err() && parse("<html>").is_err());
    }
}
