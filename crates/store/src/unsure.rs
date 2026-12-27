//! 付款发出去了、还不知道结果的交易。付款前就写下,有了明确结果才删,所以中途关了软件也还在。

use serde::{Deserialize, Serialize};

use crate::{Result, Store, account_key};

/// 哪一种付款;两种分开记,互不拦。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paying {
    /// 商店里买整款游戏
    Game,
    /// 游戏内购
    InGame,
}

impl Paying {
    fn key(self) -> &'static str {
        match self {
            Self::Game => "desktop.buygame.unsure",
            Self::InGame => "desktop.purchase.unsure",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsurePayment {
    /// 账号名
    pub name: String,
    /// 交易号;内购的是自己编的编号
    pub transaction: String,
    /// 为什么不知道结果
    pub reason: String,
}

impl Store {
    pub fn unsure_payments(&self, paying: Paying) -> Result<Vec<UnsurePayment>> {
        Ok(self.setting(paying.key())?.unwrap_or_default())
    }

    /// 这个账号有没有还没核实的付款。
    pub fn has_unsure_payment(&self, paying: Paying, name: &str) -> Result<bool> {
        let key = account_key(name);
        Ok(self.unsure_payments(paying)?.iter().any(|payment| account_key(&payment.name) == key))
    }

    /// 同一笔交易再存一次就是换原因。
    pub fn save_unsure_payment(&self, paying: Paying, payment: UnsurePayment) -> Result<()> {
        let mut payments = self.unsure_payments(paying)?;
        match payments.iter_mut().find(|known| known.transaction == payment.transaction) {
            Some(known) => *known = payment,
            None => payments.push(payment),
        }
        self.set_setting(paying.key(), &payments)
    }

    pub fn remove_unsure_payment(&self, paying: Paying, transaction: &str) -> Result<()> {
        let mut payments = self.unsure_payments(paying)?;
        payments.retain(|payment| payment.transaction != transaction);
        self.set_setting(paying.key(), &payments)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsure_payments_stay_until_removed() {
        let store = Store::in_memory().unwrap();
        let payment = |transaction: &str, reason: &str| UnsurePayment {
            name: "Fake".into(),
            transaction: transaction.into(),
            reason: reason.into(),
        };
        assert!(!store.has_unsure_payment(Paying::Game, "fake").unwrap());
        store.save_unsure_payment(Paying::Game, payment("1", "a")).unwrap();
        store.save_unsure_payment(Paying::Game, payment("2", "b")).unwrap();
        store.save_unsure_payment(Paying::Game, payment("1", "c")).unwrap();
        assert_eq!(store.unsure_payments(Paying::Game).unwrap(), [payment("1", "c"), payment("2", "b")]);
        store.remove_unsure_payment(Paying::Game, "1").unwrap();
        assert!(store.has_unsure_payment(Paying::Game, "FAKE").unwrap());
        assert!(!store.has_unsure_payment(Paying::InGame, "fake").unwrap(), "两种分开记");
        store.remove_unsure_payment(Paying::Game, "2").unwrap();
        assert!(!store.has_unsure_payment(Paying::Game, "fake").unwrap());
        store.set_setting(Paying::Game.key(), &"坏的").unwrap();
        assert!(store.has_unsure_payment(Paying::Game, "fake").is_err(), "读不出来不能当成没有");
    }
}
