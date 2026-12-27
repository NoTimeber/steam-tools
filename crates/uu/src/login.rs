//! 短信登录拿 token。多数手机号收验证码;有的要用本机发一条指定内容的短信。

use reqwest::RequestBuilder;
use serde_json::{Value, json};

use crate::{CS2_HOST, Result, code, failed, field, http, message, random, real_uk, send, text};

/// 发出验证码之后到登录之间要留着的:设备编号和请求头前后要一样。
pub struct Login {
    http: reqwest::Client,
    base: String,
    phone: String,
    device: String,
    headers: Vec<(&'static str, String)>,
    pub step: Step,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// 验证码已发到手机
    Code,
    /// 要用这个手机号发短信:内容、发到哪个号码
    SendSms { content: String, to: String },
}

impl Login {
    pub async fn start(phone: &str) -> Result<Self> {
        Self::start_at(http()?, CS2_HOST, phone).await
    }

    async fn start_at(http: reqwest::Client, base: &str, phone: &str) -> Result<Self> {
        let device = random(10);
        let info = json!({
            "deviceId": device, "deviceType": device, "hasSteamApp": 1,
            "requestTag": random(32).to_uppercase(), "systemName ": "Android", "systemVersion": "15",
        });
        let uk = real_uk(&http, base).await.unwrap_or_else(|| random(65));
        // 没有 Device-Info 会被风控拒绝,还谎称手机号格式不对
        let headers = vec![
            ("uk", uk),
            ("authorization", "Bearer ".to_owned()),
            ("user-agent", "okhttp/3.14.9".to_owned()),
            ("App-Version", "5.28.3".to_owned()),
            ("AppType", "4".to_owned()),
            ("deviceType", "1".to_owned()),
            ("package-type", "uuyp".to_owned()),
            ("DeviceToken", device.clone()),
            ("DeviceId", device.clone()),
            ("platform", "android".to_owned()),
            ("accept-encoding", "gzip".to_owned()),
            ("Gameid", "730".to_owned()),
            ("Device-Info", info.to_string()),
        ];
        let phone = phone.trim().to_owned();
        let mut login = Self { http, base: base.to_owned(), phone, device, headers, step: Step::Code };
        let body = json!({"Area": 86, "Mobile": login.phone, "Sessionid": login.device, "Code": ""});
        let sent = login.post("/api/user/Auth/SendSignInSmsCode", &body).await?;
        if text(field(&sent, "Msg", "msg")).contains("成功") {
            return Ok(login);
        }
        let request = login.http.get(format!("{}/api/user/Auth/GetSmsUpSignInConfig", login.base));
        let config = send(login.dress(request)).await.unwrap_or_default();
        let (content, to) = (text(&config["Data"]["SmsUpContent"]), text(&config["Data"]["SmsUpNumber"]));
        if code(&config) != Some(0) || content.is_empty() || to.is_empty() {
            return Err(failed(format!("验证码没发出：{}", message(&sent))));
        }
        login.step = Step::SendSms { content, to };
        Ok(login)
    }

    /// 登录,返回 token。要自己发短信的那种不用填 `code`。
    pub async fn finish(&self, code: &str) -> Result<String> {
        let (path, code) = match self.step {
            Step::Code => ("/api/user/Auth/SmsSignIn", code.trim()),
            Step::SendSms { .. } => ("/api/user/Auth/SmsUpSignIn", ""),
        };
        let body = json!({
            "Area": 86, "Code": code, "DeviceName": self.device, "Sessionid": self.device, "Mobile": self.phone,
        });
        let reply = self.post(path, &body).await?;
        let token = text(&reply["Data"]["Token"]);
        if token.is_empty() { Err(failed(format!("悠悠登录失败：{}", message(&reply)))) } else { Ok(token) }
    }

    fn dress(&self, request: RequestBuilder) -> RequestBuilder {
        self.headers.iter().fold(request, |request, (name, value)| request.header(*name, value))
    }

    async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        send(self.dress(self.http.post(format!("{}{path}", self.base)).json(body))).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::server;

    async fn start(replies: Vec<Value>) -> (Result<Login>, tokio::task::JoinHandle<Vec<(String, Value)>>) {
        let (base, task) = server(replies).await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        (Login::start_at(http, &base, " 13800000000 ").await, task)
    }

    #[tokio::test]
    async fn code_login() {
        let token = json!({"Code": 0, "Data": {"Token": "T1"}});
        let wrong = json!({"Code": 1, "Msg": "验证码错误"});
        let (login, task) = start(vec![json!("no uk"), json!({"Code": 0, "Msg": "发送成功"}), wrong, token]).await;
        let login = login.unwrap();
        assert_eq!(login.step, Step::Code);
        assert_eq!(login.finish("1").await, Err(failed("悠悠登录失败：验证码错误")));
        assert_eq!(login.finish(" 123456 ").await.unwrap(), "T1");
        let seen = task.await.unwrap();
        assert_eq!(seen[1].1["Mobile"], "13800000000");
        assert!(seen[3].0.starts_with("post /api/user/auth/smssignin") && seen[3].0.contains("device-info: "));
        assert_eq!((&seen[3].1["Code"], &seen[3].1["Sessionid"]), (&json!("123456"), &seen[1].1["Sessionid"]));
    }

    #[tokio::test]
    async fn some_phones_send_a_message_instead() {
        let refused = json!({"Code": 5, "Msg": "请使用上行短信"});
        let config = json!({"Code": 0, "Data": {"SmsUpContent": "UU123", "SmsUpNumber": "1069"}});
        let token = json!({"Data": {"Token": "T2"}});
        let (login, task) = start(vec![json!("x"), refused.clone(), config, token]).await;
        let login = login.unwrap();
        assert_eq!(login.step, Step::SendSms { content: "UU123".into(), to: "1069".into() });
        assert_eq!(login.finish("ignored").await.unwrap(), "T2");
        assert_eq!(task.await.unwrap()[3].1["Code"], "");
        let (login, _task) = start(vec![json!("x"), refused, json!({"Code": 1})]).await;
        assert_eq!(login.err(), Some(failed("验证码没发出：请使用上行短信")));
    }
}
