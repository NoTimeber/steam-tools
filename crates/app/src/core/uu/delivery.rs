//! 一轮发货:先把「待发送报价」的发出去,再把「待您确认报价」的核对、接受、手机确认。

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ::uu::{Detail, Order, UuError};
use chrono::Local;
use steam::offer::Expected;

use super::{Outcome, Record};
use crate::log::Level;

/// 两笔订单之间
const ORDER_GAP: Duration = Duration::from_secs(5);
/// 悠悠确认之后隔一会再去 Steam 接受
const ACCEPT_GAP: Duration = Duration::from_millis(1500);
const SENT_GAP: Duration = Duration::from_millis(1500);
const SENT_CHECKS: u32 = 5;
/// 处理过的订单在悠悠那边可能还挂着一阵,这段时间不再碰
const COOLDOWN: Duration = Duration::from_secs(300);

/// 发货要用到的外部动作,测试时换成假的。
pub trait Desk {
    async fn orders(&self) -> Result<Vec<Order>, UuError>;
    async fn detail(&self, order: &str) -> Result<Detail, UuError>;
    async fn send_offer(&self, order: &str) -> Result<(), UuError>;
    async fn offer_sent(&self, order: &str) -> Result<bool, UuError>;
    async fn confirm_offer(&self, order: &str, offer: &str) -> Result<(), UuError>;
    /// 在 Steam 上核对、接受并手机确认
    async fn accept(&self, expected: &Expected) -> Result<(), String>;
    async fn wait(&self, time: Duration);
    /// 开关关了、token 删了:做完手上这笔就停
    fn stopped(&self) -> bool;
    fn note(&self, level: Level, text: String);
    fn record(&self, record: Record);
}

/// 处理过的订单,免得同一笔做两次。所有账号共用。
#[derive(Default)]
pub struct Ledger(Mutex<HashMap<String, Handled>>);

enum Handled {
    Done,
    Until(Instant),
}

impl Ledger {
    fn is_free(&self, order: &str) -> bool {
        match self.0.lock().unwrap_or_else(PoisonError::into_inner).get(order) {
            None => true,
            Some(Handled::Done) => false,
            Some(Handled::Until(at)) => *at <= Instant::now(),
        }
    }

    fn mark(&self, order: &str, handled: Handled) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(order.to_owned(), handled);
    }
}

pub async fn pass(desk: &impl Desk, ledger: &Ledger, app: u32) -> Result<(), UuError> {
    let orders = desk.orders().await?;
    let unsent: Vec<&Order> = orders.iter().filter(|order| order.needs_offer()).collect();
    for (at, order) in unsent.iter().enumerate() {
        if at > 0 {
            desk.wait(ORDER_GAP).await;
        }
        if desk.stopped() {
            return Ok(());
        }
        send(desk, order).await?;
    }
    let (ready, cooling): (Vec<&Order>, Vec<&Order>) =
        orders.iter().filter(|order| order.needs_confirm()).partition(|order| ledger.is_free(&order.number));
    if ready.is_empty() {
        let text = match cooling.len() {
            0 => "没有要确认的报价".to_owned(),
            count => format!("{count} 笔刚处理过，过几分钟再看"),
        };
        desk.note(Level::Info, text);
        return Ok(());
    }
    desk.note(Level::Info, format!("有 {} 笔报价要确认，开始发货", ready.len()));
    for (at, order) in ready.iter().enumerate() {
        if at > 0 {
            desk.wait(ORDER_GAP).await;
        }
        if desk.stopped() {
            return Ok(());
        }
        deliver(desk, ledger, app, order).await?;
    }
    Ok(())
}

/// 让悠悠发出报价;发出后下一轮再确认。登录失效时返回错误,后面的都不用试了。
async fn send(desk: &impl Desk, order: &Order) -> Result<(), UuError> {
    let title = format!("订单 {}「{}」", order.number, order.item);
    desk.note(Level::Info, format!("{title}{}，让悠悠发出报价", order.state));
    match desk.send_offer(&order.number).await {
        Ok(()) => {}
        Err(UuError::LoginExpired) => return Err(UuError::LoginExpired),
        Err(error) => {
            desk.note(Level::Warn, format!("{title}{error}"));
            return Ok(());
        }
    }
    for _ in 0..SENT_CHECKS {
        desk.wait(SENT_GAP).await;
        match desk.offer_sent(&order.number).await {
            Ok(true) => {
                desk.note(Level::Success, format!("{title}报价发出了，下一轮确认"));
                return Ok(());
            }
            Ok(false) => {}
            Err(error) => {
                desk.note(Level::Warn, format!("{title}{error}"));
                return Ok(());
            }
        }
    }
    desk.note(Level::Warn, format!("{title}等了一会，报价还没发出"));
    Ok(())
}

async fn deliver(desk: &impl Desk, ledger: &Ledger, app: u32, order: &Order) -> Result<(), UuError> {
    let title = format!("订单 {}「{}」", order.number, order.item);
    let record = |outcome, reason: String| {
        desk.record(Record {
            at: Local::now(),
            order: order.number.clone(),
            item: order.item.clone(),
            outcome,
            reason,
        });
    };
    let detail = match desk.detail(&order.number).await {
        Ok(detail) => detail,
        Err(error) => {
            desk.note(Level::Error, format!("{title}{error}"));
            record(Outcome::Failed, error.to_string());
            return if error == UuError::LoginExpired { Err(error) } else { Ok(()) };
        }
    };
    if detail.offer_id.is_empty() {
        let reason = "还没有报价编号（没发出或已取消），跳过";
        desk.note(Level::Warn, format!("{title}{reason}"));
        record(Outcome::Skipped, reason.to_owned());
        return Ok(());
    }
    ledger.mark(&order.number, Handled::Until(Instant::now() + COOLDOWN));
    if let Err(error) = desk.confirm_offer(&order.number, &detail.offer_id).await {
        // 悠悠没确认上也接着去 Steam:可能之前确认过了,而且 Steam 那边还会核对
        desk.note(Level::Warn, format!("{title}{error}，继续去 Steam 接受"));
    }
    desk.wait(ACCEPT_GAP).await;
    let expected = Expected {
        id: detail.offer_id,
        partner: detail.buyer,
        app,
        assets: Some(detail.asset_id).filter(|id| !id.is_empty()).into_iter().collect(),
    };
    match desk.accept(&expected).await {
        Ok(()) => {
            ledger.mark(&order.number, Handled::Done);
            desk.note(Level::Success, format!("{title}发货成功"));
            record(Outcome::Done, String::new());
        }
        Err(reason) => {
            desk.note(Level::Error, format!("{title}没发出去：{reason}"));
            record(Outcome::Failed, reason);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    #[derive(Default)]
    struct Fake {
        orders: Vec<Order>,
        /// 报价编号
        offer: &'static str,
        asset: &'static str,
        expired: bool,
        confirm_fails: bool,
        accept_fails: bool,
        sent_after: Cell<u32>,
        /// 做完几笔之后关掉开关
        stop_after: Option<usize>,
        calls: RefCell<Vec<String>>,
        records: RefCell<Vec<(String, Outcome)>>,
        notes: RefCell<Vec<String>>,
    }

    impl Fake {
        fn call(&self, text: String) {
            self.calls.borrow_mut().push(text);
        }
    }

    impl Desk for Fake {
        async fn orders(&self) -> Result<Vec<Order>, UuError> {
            Ok(self.orders.clone())
        }
        async fn detail(&self, order: &str) -> Result<Detail, UuError> {
            self.call(format!("detail {order}"));
            if self.expired {
                return Err(UuError::LoginExpired);
            }
            Ok(Detail { offer_id: self.offer.into(), buyer: "765".into(), asset_id: self.asset.into() })
        }
        async fn send_offer(&self, order: &str) -> Result<(), UuError> {
            self.call(format!("send {order}"));
            Ok(())
        }
        async fn offer_sent(&self, _: &str) -> Result<bool, UuError> {
            self.call("sent?".into());
            self.sent_after.set(self.sent_after.get().saturating_sub(1));
            Ok(self.sent_after.get() == 0)
        }
        async fn confirm_offer(&self, order: &str, offer: &str) -> Result<(), UuError> {
            self.call(format!("confirm {order} {offer}"));
            if self.confirm_fails { Err(UuError::Failed("已确认过".into())) } else { Ok(()) }
        }
        async fn accept(&self, expected: &Expected) -> Result<(), String> {
            self.call(format!("accept {} {} {} {:?}", expected.id, expected.partner, expected.app, expected.assets));
            if self.accept_fails { Err("对不上".into()) } else { Ok(()) }
        }
        async fn wait(&self, time: Duration) {
            self.call(format!("wait {}", time.as_millis()));
        }
        fn stopped(&self) -> bool {
            self.stop_after.is_some_and(|count| self.records.borrow().len() >= count)
        }
        fn note(&self, _: Level, text: String) {
            self.notes.borrow_mut().push(text);
        }
        fn record(&self, record: Record) {
            self.records.borrow_mut().push((record.order, record.outcome));
        }
    }

    fn waiting(numbers: &[&str]) -> Fake {
        let orders = numbers.iter().map(|number| Order::new(number, "AK", 1103, "待您确认报价")).collect();
        Fake { orders, offer: "555", ..Fake::default() }
    }

    #[tokio::test]
    async fn each_order_is_delivered_once() {
        let (desk, ledger) = (Fake { asset: "42", ..waiting(&["A", "B"]) }, Ledger::default());
        pass(&desk, &ledger, 730).await.unwrap();
        let accept = "accept 555 765 730 [\"42\"]";
        assert_eq!(
            *desk.calls.borrow(),
            [
                "detail A",
                "confirm A 555",
                "wait 1500",
                accept,
                "wait 5000",
                "detail B",
                "confirm B 555",
                "wait 1500",
                accept
            ]
        );
        assert_eq!(*desk.records.borrow(), [("A".into(), Outcome::Done), ("B".into(), Outcome::Done)]);
        desk.calls.borrow_mut().clear();
        pass(&desk, &ledger, 730).await.unwrap();
        assert!(desk.calls.borrow().is_empty());
    }

    #[tokio::test]
    async fn failures_cool_down_and_do_not_stop_the_rest() {
        let (desk, ledger) =
            (Fake { accept_fails: true, confirm_fails: true, ..waiting(&["A", "B"]) }, Ledger::default());
        pass(&desk, &ledger, 440).await.unwrap();
        assert_eq!(*desk.records.borrow(), [("A".into(), Outcome::Failed), ("B".into(), Outcome::Failed)]);
        assert!(desk.calls.borrow().contains(&"accept 555 765 440 []".to_owned()));
        assert!(!ledger.is_free("A"));
        ledger.mark("A", Handled::Until(Instant::now()));
        assert!(ledger.is_free("A"), "冷却过了可以再试");
    }

    #[tokio::test]
    async fn stops_or_skips_when_it_should() {
        let desk = Fake { stop_after: Some(1), ..waiting(&["A", "B"]) };
        pass(&desk, &Ledger::default(), 730).await.unwrap();
        assert_eq!(desk.records.borrow().len(), 1);

        let desk = Fake { offer: "", ..waiting(&["A"]) };
        let ledger = Ledger::default();
        pass(&desk, &ledger, 730).await.unwrap();
        assert_eq!((desk.records.borrow()[0].1, desk.calls.borrow().len()), (Outcome::Skipped, 1));
        assert!(ledger.is_free("A"));

        let desk = Fake { expired: true, ..waiting(&["A", "B"]) };
        assert_eq!(pass(&desk, &ledger, 730).await, Err(UuError::LoginExpired));
        assert_eq!(*desk.calls.borrow(), ["detail A"]);
    }

    #[tokio::test]
    async fn offers_are_sent_first() {
        let orders = vec![Order::new("S", "AK", 1101, "待发送报价"), Order::new("X", "AK", 1, "待买家处理")];
        let desk = Fake { orders: orders.clone(), sent_after: Cell::new(2), ..Fake::default() };
        pass(&desk, &Ledger::default(), 730).await.unwrap();
        assert_eq!(*desk.calls.borrow(), ["send S", "wait 1500", "sent?", "wait 1500", "sent?"]);
        let desk = Fake { orders, sent_after: Cell::new(99), ..Fake::default() };
        pass(&desk, &Ledger::default(), 730).await.unwrap();
        assert_eq!(desk.calls.borrow().iter().filter(|call| *call == "sent?").count(), 5);
        assert!(desk.notes.borrow().iter().any(|note| note.contains("还没发出")));
    }
}
