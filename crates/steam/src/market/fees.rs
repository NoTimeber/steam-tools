//! 市场手续费,照 Steam 网页脚本(economy_common.js)的算法,取整和修正都一样。金额是钱包币种的分。
//!
//! 买家付 = 到手 + Steam 手续费 + 发行商手续费,两项各至少 1 分,所以买家最少付 3 分。

const STEAM: f64 = 0.05;
/// CS2、TF2 都是这个
const PUBLISHER: f64 = 0.10;

/// 买家最少付多少
pub const MIN_BUYER: i64 = 3;

/// 想到手 `receive` 分,买家要付多少。
pub fn buyer_pays(receive: i64) -> i64 {
    let part = |rate: f64| (receive as f64 * rate).max(1.0).floor() as i64;
    receive + part(STEAM) + part(PUBLISHER)
}

/// 买家付 `buyer` 分,卖家到手多少;付得太少没有到手是 `None`。
/// 有的价正算凑不出来,这时按小一点的到手算,差额归 Steam。
pub fn receive_from(buyer: i64) -> Option<i64> {
    if buyer < MIN_BUYER {
        return None;
    }
    let mut receive = (buyer as f64 / (STEAM + PUBLISHER + 1.0)) as i64;
    while buyer_pays(receive) > buyer {
        receive -= 1;
    }
    while buyer_pays(receive + 1) <= buyer {
        receive += 1;
    }
    Some(receive)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_steam_page() {
        // (买家付, 到手),从网页版的测试抄来
        for (buyer, receive) in [(3, 1), (115, 100), (100, 88), (1000, 870), (23, 20), (22, 19), (150, 131)] {
            assert_eq!(receive_from(buyer), Some(receive), "{buyer}");
        }
        assert_eq!(receive_from(2), None);
        assert_eq!((buyer_pays(100), buyer_pays(20)), (115, 23));
    }

    #[test]
    fn both_directions_agree() {
        for receive in 1..=20_000 {
            assert_eq!(receive_from(buyer_pays(receive)), Some(receive));
        }
        for buyer in MIN_BUYER..=20_000 {
            assert!(buyer_pays(receive_from(buyer).unwrap()) <= buyer);
        }
    }
}
