//! 后台任务:网络操作都在一个共用的 tokio 运行时里跑,结果经通道送回界面。

use std::sync::mpsc::{Receiver, Sender, channel};

use cpui::Waker;
use steam::cm::{self, Probe};
use tokio::runtime::{Builder, Runtime};

pub enum Event {
    ProbeFinished(Result<Probe, String>),
}

pub struct Tasks {
    /// 用到网络时才创建
    runtime: Option<Runtime>,
    sender: Sender<Event>,
    receiver: Receiver<Event>,
}

impl Tasks {
    pub fn new() -> Self {
        let (sender, receiver) = channel();
        Self { runtime: None, sender, receiver }
    }

    pub fn drain(&self) -> Vec<Event> {
        self.receiver.try_iter().collect()
    }

    pub fn probe(&mut self, waker: Waker) -> Result<(), String> {
        let sender = self.sender.clone();
        self.runtime()?.spawn(async move {
            let result = cm::probe_anonymous().await.map_err(|error| error.to_string());
            // 窗口已关时没人收,忽略
            let _ = sender.send(Event::ProbeFinished(result));
            waker.wake();
        });
        Ok(())
    }

    fn runtime(&mut self) -> Result<&Runtime, String> {
        if self.runtime.is_none() {
            let runtime = Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("net")
                .enable_all()
                .build()
                .map_err(|error| format!("后台任务启动失败：{error}"))?;
            self.runtime = Some(runtime);
        }
        Ok(self.runtime.as_ref().expect("上面刚创建"))
    }
}
