//! 付款发出去了、还不知道结果的交易。付款前就写下,有了明确结果才删,所以中途关了软件也还在。

use serde::{Deserialize, Serialize};

use crate::{Result, Store, account_key};

const KEY: &str = "desktop.buygame.unsure";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsurePayment {
    /// 账号名
    pub name: String,
    pub transaction: String,
    /// 为什么不知道结果
    pub reason: String,
}

impl Store {
    pub fn unsure_payments(&self) -> Result<Vec<UnsurePayment>> {
        Ok(self.setting(KEY)?.unwrap_or_default())
    }

    /// 这个账号有没有还没核实的付款。
    pub fn has_unsure_payment(&self, name: &str) -> Result<bool> {
        let key = account_key(name);
        Ok(self.unsure_payments()?.iter().any(|payment| account_key(&payment.name) == key))
    }

    /// 同一笔交易再存一次就是换原因。
    pub fn save_unsure_payment(&self, payment: UnsurePayment) -> Result<()> {
        let mut payments = self.unsure_payments()?;
        match payments.iter_mut().find(|known| known.transaction == payment.transaction) {
            Some(known) => *known = payment,
            None => payments.push(payment),
        }
        self.set_setting(KEY, &payments)
    }

    pub fn remove_unsure_payment(&self, transaction: &str) -> Result<()> {
        let mut payments = self.unsure_payments()?;
        payments.retain(|payment| payment.transaction != transaction);
        self.set_setting(KEY, &payments)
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
        assert!(!store.has_unsure_payment("fake").unwrap());
        store.save_unsure_payment(payment("1", "a")).unwrap();
        store.save_unsure_payment(payment("2", "b")).unwrap();
        store.save_unsure_payment(payment("1", "c")).unwrap();
        assert_eq!(store.unsure_payments().unwrap(), [payment("1", "c"), payment("2", "b")]);
        store.remove_unsure_payment("1").unwrap();
        assert!(store.has_unsure_payment("FAKE").unwrap());
        store.remove_unsure_payment("2").unwrap();
        assert!(!store.has_unsure_payment("fake").unwrap());
        store.set_setting(KEY, &"坏的").unwrap();
        assert!(store.has_unsure_payment("fake").is_err(), "读不出来不能当成没有");
    }
}
