//! 「获取 Token」窗口:短信登录,或粘贴已有的。

use ::uu::login::Step;
use cpui::Ui;

use super::Cx;
use crate::core::uu::UuEvent;
use crate::log::Level;

pub const DIALOG: &str = "uu-token";

#[derive(Default)]
pub struct TokenForm {
    phone: String,
    code: String,
    pasted: String,
    /// 验证码发出后要做的
    step: Option<Step>,
    busy: bool,
    error: String,
    /// 做完了,下一帧关窗口并提示
    done: Option<String>,
}

fn is_phone(text: &str) -> bool {
    (6..=15).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_digit())
}

impl TokenForm {
    pub fn open(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>) {
        cx.core.cancel_uu_login();
        // 上一次的请求还没回来时,等它回来
        *self = Self { busy: self.busy, ..Self::default() };
        ui.open_dialog(DIALOG);
    }

    pub fn handle(&mut self, event: UuEvent, cx: &mut Cx<'_>) {
        match event {
            UuEvent::Changed => {}
            UuEvent::Login(Ok(step)) => (self.busy, self.step) = (false, Some(step)),
            UuEvent::Got(Ok(text)) => {
                self.busy = false;
                cx.log.push(Level::Success, &text);
                self.done = Some(text);
            }
            UuEvent::Login(Err(error)) | UuEvent::Got(Err(error)) => {
                self.busy = false;
                cx.log.push(Level::Error, &error);
                self.error = error;
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        if let Some(text) = self.done.take() {
            ui.close_dialog(DIALOG);
            ui.toast(text).success();
            *self = Self::default();
        }
        ui.dialog(DIALOG).title("获取 UU Token").children(|ui| {
            ui.column().w_fill().gap(12).children(|ui| {
                ui.text("拿到 Token 后，按它在悠悠绑定的 SteamID 自动找「账户管理」里的账号。发哪个游戏由账号那行的开关决定。")
                    .text_sm()
                    .muted();
                if !self.error.is_empty() {
                    ui.alert(&self.error).danger();
                }
                ui.text("短信登录").font_semibold();
                self.login(ui, cx);
                ui.separator();
                ui.text("粘贴 Token").font_semibold();
                ui.text_input(&mut self.pasted).placeholder("eyJ…").password().w_fill();
                let pasted = self.pasted.trim().to_owned();
                let ready = !pasted.is_empty() && !self.busy;
                ui.row().w_fill().children(|ui| {
                    ui.spacer();
                    if ui.button("校验并保存").outline().disabled(!ready).clicked() {
                        self.begin();
                        cx.core.paste_uu(pasted);
                    }
                });
            });
        });
    }

    fn begin(&mut self) {
        self.busy = true;
        self.error.clear();
    }

    fn login(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let (mut entered, label, ready) = match &self.step {
            None => {
                let input = ui.text_input(&mut self.phone).placeholder("手机号（+86）").max_length(15).w_fill();
                (input.submitted(), "发送验证码", is_phone(self.phone.trim()))
            }
            Some(Step::Code) => {
                ui.text(format_args!("验证码已发到 {}", self.phone.trim())).text_sm().muted();
                let input = ui.text_input(&mut self.code).placeholder("短信验证码").max_length(8).w_fill();
                (input.submitted(), "登录并绑定", !self.code.trim().is_empty())
            }
            Some(Step::SendSms { content, to }) => {
                let text = format!("用这个手机号发短信，内容 {content}，发到 {to}。发出后点下面的按钮。");
                ui.alert(text).title("这个手机号要自己发一条短信").warning();
                (false, "我已发送，登录并绑定", true)
            }
        };
        ui.row().w_fill().gap(8).children(|ui| {
            ui.spacer();
            if self.step.is_some() && ui.button("换手机号").ghost().disabled(self.busy).clicked() {
                cx.core.cancel_uu_login();
                (self.step, self.error) = (None, String::new());
                self.code.clear();
                return;
            }
            entered |= ui.button(label).primary().loading(self.busy).disabled(!ready).clicked();
            if !entered || !ready || self.busy {
                return;
            }
            self.begin();
            if self.step.is_none() {
                cx.core.start_uu_login(self.phone.trim().to_owned());
            } else {
                cx.core.finish_uu_login(self.code.trim().to_owned());
            }
        });
    }
}
