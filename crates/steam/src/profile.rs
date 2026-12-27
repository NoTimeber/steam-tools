//! Steam 社区个人资料:读、改名称、简介、国家/地区,换头像。用账号自己的网页登录发「编辑个人资料」页上同样的请求。
//!
//! 没有文档,写法照 node-steamcommunity 的 `editProfile`、`uploadAvatar`。保存时整张表一起提交,
//! 漏掉的会被清空,所以要先读出现在的样子,只换要改的几项。

use std::sync::OnceLock;

use reqwest::header::LOCATION;
use reqwest::multipart::{Form, Part};
use reqwest::{Client, RequestBuilder, StatusCode};
use serde_json::Value;
use url::Url;
use url::form_urlencoded::Serializer;

use crate::history::parse::decode;
use crate::transport::Proxy;
use crate::web;

const COMMUNITY: &str = "https://steamcommunity.com";
const REDIRECTS: usize = 5;
/// Steam 允许的名称长度,字
pub const NAME_MAX: usize = 32;
/// 头像图片最大多大;原图几十 KB
const PICTURE_MAX: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProfileError {
    #[error("网页登录已失效")]
    NeedLogin,
    #[error("Steam 限流了这个出口 IP（HTTP 429），过一会再试，或给这个账号换个代理")]
    RateLimited,
    #[error("{0}")]
    Failed(String),
}

fn failed(text: impl Into<String>) -> ProfileError {
    ProfileError::Failed(text.into())
}

/// 资料里的所在地,都是 Steam 的代码;空是没填。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    /// 两位国家代码
    pub country: String,
    pub state: String,
    pub city: String,
}

/// 编辑页上现在填的内容。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub summary: String,
    pub place: Place,
    real_name: String,
    custom_url: String,
    hide_awards: Option<String>,
    /// 保存要发到哪
    save_to: String,
}

/// 头像的地址。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Avatar {
    /// 64 像素
    pub medium: String,
    /// 184 像素
    pub full: String,
}

/// 用一个账号的网页登录改它自己的资料。
pub struct Editor {
    client: Client,
    base: String,
    steam_id: String,
    cookie: String,
    session_id: String,
}

struct Reply {
    url: Url,
    text: String,
}

impl Editor {
    pub fn new(proxy: Option<&Proxy>, steam_id: &str, cookie: &str) -> Result<Self, ProfileError> {
        let session_id = cookie.split(';').find_map(|pair| pair.trim().strip_prefix("sessionid=")).unwrap_or_default();
        if steam_id.is_empty() || session_id.is_empty() {
            return Err(ProfileError::NeedLogin);
        }
        Ok(Self {
            client: web::client(proxy).map_err(|error| failed(web::explain(&error)))?,
            base: COMMUNITY.to_owned(),
            steam_id: steam_id.to_owned(),
            cookie: cookie.to_owned(),
            session_id: session_id.to_owned(),
        })
    }

    /// 改成别的地址,测试用。
    pub fn set_base(&mut self, base: &str) {
        base.clone_into(&mut self.base);
    }

    /// 现在的资料;从没设置过社区资料的账号是 `None`,先 [`Editor::set_up`]。
    pub async fn read(&self) -> Result<Option<Profile>, ProfileError> {
        let reply = self.page("edit/info").await?;
        let Some(config) = config(&reply.text) else {
            // 登录着的页面里总有自己的 SteamID
            return if reply.text.contains(&self.steam_id) { Ok(None) } else { Err(ProfileError::NeedLogin) };
        };
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let place = &config["LocationData"];
        let path = reply.url.path().trim_end_matches('/').trim_end_matches("/info");
        Ok(Some(Profile {
            name: text(&config["strPersonaName"]),
            summary: text(&config["strSummary"]),
            place: Place {
                country: text(&place["locCountryCode"]),
                state: text(&place["locStateCode"]),
                city: scalar(&place["locCityCode"]).unwrap_or_default(),
            },
            real_name: text(&config["strRealName"]),
            custom_url: text(&config["strCustomURL"]),
            hide_awards: scalar(&config["ProfilePreferences"]["hide_profile_awards"]),
            save_to: format!("{}{path}", self.base),
        }))
    }

    /// 开通社区资料,等于在网页上点「设置个人资料」。
    pub async fn set_up(&self) -> Result<(), ProfileError> {
        self.page("edit?welcomed=1").await.map(drop)
    }

    /// 现在的头像;Steam 没给出地址是 `None`。
    pub async fn avatar(&self) -> Result<Option<Avatar>, ProfileError> {
        let xml = self.page("?xml=1").await?.text;
        let tag = |name: &str| {
            let (_, rest) = xml.split_once(&format!("<{name}>"))?;
            let inner = rest.split_once(&format!("</{name}>"))?.0.trim();
            let url = inner.strip_prefix("<![CDATA[").and_then(|url| url.strip_suffix("]]>")).unwrap_or(inner).trim();
            url.starts_with("http").then(|| url.to_owned())
        };
        Ok(tag("avatarFull").map(|full| Avatar { medium: tag("avatarMedium").unwrap_or_else(|| full.clone()), full }))
    }

    /// 下载头像图片;公开的,不带登录。
    pub async fn picture(&self, url: &str) -> Result<Vec<u8>, ProfileError> {
        let error = |error: reqwest::Error| failed(format!("头像没下载下来：{}", web::explain(&error)));
        let reply = self.client.get(url).send().await.map_err(error)?;
        if !reply.status().is_success() {
            return Err(failed(format!("头像没下载下来：HTTP {}", reply.status().as_u16())));
        }
        let bytes = reply.bytes().await.map_err(error)?;
        if bytes.len() > PICTURE_MAX || kind(&bytes).is_none() {
            return Err(failed("头像没下载下来：不是图片"));
        }
        Ok(bytes.to_vec())
    }

    fn form(&self, profile: &Profile) -> String {
        let mut form = Serializer::new(String::new());
        form.append_pair("sessionID", &self.session_id).append_pair("type", "profileSave");
        for link in 1..=3 {
            form.append_pair(&format!("weblink_{link}_title"), "").append_pair(&format!("weblink_{link}_url"), "");
        }
        form.extend_pairs([
            ("personaName", &profile.name),
            ("real_name", &profile.real_name),
            ("customURL", &profile.custom_url),
            ("country", &profile.place.country),
            ("state", &profile.place.state),
            ("city", &profile.place.city),
            ("summary", &profile.summary),
        ]);
        if let Some(hide) = &profile.hide_awards {
            form.append_pair("hide_profile_awards", hide);
        }
        form.append_pair("json", "1").finish()
    }

    /// 保存整份资料。重发一次结果一样,失败了可以再试。
    pub async fn save(&self, profile: &Profile) -> Result<(), ProfileError> {
        let request = self
            .client
            .post(&profile.save_to)
            .header("Content-Type", "application/x-www-form-urlencoded; charset=UTF-8")
            .header("Referer", format!("{}/info", profile.save_to))
            .body(self.form(profile));
        let reply = self.submit(request).await?;
        if accepted(&reply) { Ok(()) } else { Err(refused(&reply["errmsg"])) }
    }

    /// 换头像;图片要是 PNG、JPG 或 GIF。
    pub async fn upload(&self, picture: Vec<u8>) -> Result<(), ProfileError> {
        let (extension, mime) = kind(&picture).ok_or_else(|| failed("头像要是 PNG、JPG 或 GIF 图片"))?;
        let size = picture.len().to_string();
        let part = Part::bytes(picture).file_name(format!("avatar.{extension}")).mime_str(mime);
        let form = Form::new()
            .text("MAX_FILE_SIZE", size)
            .text("type", "player_avatar_image")
            .text("sId", self.steam_id.clone())
            .text("sessionid", self.session_id.clone())
            .text("doSub", "1")
            .text("json", "1")
            .part("avatar", part.map_err(|error| failed(web::explain(&error)))?);
        let request = self
            .client
            .post(format!("{}/actions/FileUploader", self.base))
            .header("Referer", format!("{}/profiles/{}/edit/avatar", self.base, self.steam_id))
            .multipart(form);
        let reply = self.submit(request).await?;
        if accepted(&reply) { Ok(()) } else { Err(refused(&reply["message"])) }
    }

    fn signed(&self, request: RequestBuilder) -> RequestBuilder {
        request.header("Accept-Language", "zh-CN,zh;q=0.9").header("Cookie", &self.cookie)
    }

    /// 自己资料下面的一页;设了自定义网址的会跳到 `/id/…`,跟着走。
    async fn page(&self, path: &str) -> Result<Reply, ProfileError> {
        let bad = |error: url::ParseError| failed(error.to_string());
        let mut url = Url::parse(&format!("{}/profiles/{}/{path}", self.base, self.steam_id)).map_err(bad)?;
        for _ in 0..REDIRECTS {
            let reply = self.signed(self.client.get(url.clone())).send().await;
            let reply = reply.map_err(|error| failed(web::explain(&error)))?;
            if !reply.status().is_redirection() {
                check(reply.status())?;
                let text = reply.text().await.map_err(|error| failed(web::explain(&error)))?;
                return Ok(Reply { url, text });
            }
            let to = reply.headers().get(LOCATION).and_then(|to| to.to_str().ok()).unwrap_or_default();
            let next = url.join(to).map_err(bad)?;
            if next.path().starts_with("/login") {
                return Err(ProfileError::NeedLogin);
            }
            // cookie 只能给社区自己
            if next.origin() != url.origin() {
                return Err(failed("被 Steam 带去了别的页面"));
            }
            url = next;
        }
        Err(failed("跳转太多次"))
    }

    async fn submit(&self, request: RequestBuilder) -> Result<Value, ProfileError> {
        let request = self
            .signed(request)
            .header("Accept", "application/json, text/plain, */*")
            .header("Origin", COMMUNITY)
            .header("X-Requested-With", "XMLHttpRequest");
        let lost = |error: reqwest::Error| failed(format!("没收到 Steam 的回应（{}），可以重试", web::explain(&error)));
        let reply = request.send().await.map_err(lost)?;
        if reply.status().is_redirection() {
            let to = reply.headers().get(LOCATION).and_then(|to| to.to_str().ok()).unwrap_or_default();
            let login = to.contains("/login");
            return Err(if login { ProfileError::NeedLogin } else { failed("被 Steam 带去了别的页面") });
        }
        let status = reply.status();
        let text = reply.text().await.map_err(lost)?;
        // 出错时有的带着 JSON 说明原因
        match serde_json::from_str::<Value>(&text) {
            Ok(value) if value.is_object() && status != StatusCode::TOO_MANY_REQUESTS => Ok(value),
            _ => {
                check(status)?;
                Err(failed("Steam 返回的内容看不懂"))
            }
        }
    }
}

fn check(status: StatusCode) -> Result<(), ProfileError> {
    match status {
        status if status.is_success() => Ok(()),
        StatusCode::TOO_MANY_REQUESTS => Err(ProfileError::RateLimited),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(ProfileError::NeedLogin),
        status => Err(failed(format!("Steam 回了 HTTP {}", status.as_u16()))),
    }
}

/// `success` 是 1 或 true 才算成了。
fn accepted(reply: &Value) -> bool {
    reply["success"] == 1 || reply["success"] == true
}

/// Steam 说的原因,去掉里面的 HTML 标签。
fn refused(reason: &Value) -> ProfileError {
    let mut text = String::new();
    let mut in_tag = false;
    for c in reason.as_str().unwrap_or_default().chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                text.push(' ');
            }
            c if !in_tag => text.push(c),
            _ => {}
        }
    }
    let text = decode(&text).split_whitespace().collect::<Vec<_>>().join(" ");
    failed(if text.is_empty() {
        "Steam 没有接受，也没说原因".to_owned()
    } else {
        format!("Steam 没有接受：{text}")
    })
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(on) => Some(u8::from(*on).to_string()),
        _ => None,
    }
}

/// 编辑页把现在的资料放在 `#profile_edit_config` 的 `data-profile-edit` 里,是转义过的 JSON。
fn config(html: &str) -> Option<Value> {
    let (_, rest) = html.split_once("data-profile-edit=")?;
    let quote = rest.chars().next().filter(|quote| matches!(quote, '"' | '\''))?;
    let value: Value = serde_json::from_str(&decode(rest[1..].split(quote).next()?)).ok()?;
    value["strPersonaName"].as_str().filter(|name| !name.is_empty())?;
    Some(value)
}

/// 按文件头认图片:扩展名和类型。
fn kind(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some(("png", "image/png")),
        [0xff, 0xd8, 0xff, ..] => Some(("jpg", "image/jpeg")),
        [b'G', b'I', b'F', b'8', ..] => Some(("gif", "image/gif")),
        _ => None,
    }
}

/// 资料里能选的国家/地区:代码和中文名,按中文名排。
pub fn countries() -> &'static [(&'static str, &'static str)] {
    static LIST: OnceLock<Vec<(&str, &str)>> = OnceLock::new();
    LIST.get_or_init(|| {
        include_str!("../data/countries.tsv").lines().filter_map(|line| line.split_once('\t')).collect()
    })
}

/// 代码 → 中文名;空是「不显示」,不认识的原样返回。
pub fn country_name(code: &str) -> &str {
    if code.is_empty() {
        return "不显示";
    }
    countries().iter().find(|(known, _)| *known == code).map_or(code, |(_, name)| name)
}

#[cfg(test)]
mod tests {
    use tokio::task::JoinHandle;

    use super::*;
    use crate::market::tests::serve;

    const ID: &str = "76561190000000001";

    async fn steam(replies: Vec<(u16, String)>) -> (Editor, JoinHandle<Vec<String>>) {
        let (base, task) = serve(replies).await;
        let mut editor = Editor::new(None, ID, "steamLoginSecure=x; sessionid=sid").unwrap();
        editor.client = Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        editor.base = base;
        (editor, task)
    }

    fn edit_page() -> String {
        let config = serde_json::json!({
            "strPersonaName": "老 \"名字\" & <3", "strRealName": "真名", "strSummary": "第一行\n第二行",
            "strCustomURL": "my-url", "ProfilePreferences": {"hide_profile_awards": 1},
            "LocationData": {"locCountryCode": "CN", "locStateCode": "22", "locCityCode": 9876},
        });
        let config = config.to_string().replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
        format!(r#"<html><div id="profile_edit_config" data-profile-edit="{config}" data-x="1"></div></html>"#)
    }

    #[tokio::test]
    async fn saving_keeps_everything_else() {
        let saved = (200, r#"{"success":1,"errmsg":""}"#.to_owned());
        let (editor, task) = steam(vec![(302, "/id/my-url/edit/info".into()), (200, edit_page()), saved]).await;
        let mut profile = editor.read().await.unwrap().unwrap();
        assert_eq!((profile.name.as_str(), profile.summary.as_str()), ("老 \"名字\" & <3", "第一行\n第二行"));
        assert_eq!(profile.place, Place { country: "CN".into(), state: "22".into(), city: "9876".into() });
        profile.name = "新名字".into();
        editor.save(&profile).await.unwrap();
        let seen = task.await.unwrap();
        assert!(seen[0].starts_with(&format!("GET /profiles/{ID}/edit/info ")));
        assert!(seen[2].starts_with("POST /id/my-url/edit "), "{}", seen[2]);
        let body = seen[2].split_once("\r\n\r\n").unwrap().1;
        let sent: Vec<(String, String)> = url::form_urlencoded::parse(body.as_bytes()).into_owned().collect();
        for (name, value) in [
            ("sessionID", "sid"),
            ("type", "profileSave"),
            ("personaName", "新名字"),
            ("real_name", "真名"),
            ("customURL", "my-url"),
            ("country", "CN"),
            ("state", "22"),
            ("city", "9876"),
            ("summary", "第一行\n第二行"),
            ("hide_profile_awards", "1"),
            ("json", "1"),
        ] {
            assert!(sent.contains(&(name.into(), value.into())), "{name}");
        }
    }

    #[tokio::test]
    async fn avatars_are_read_and_uploaded() {
        let xml = "<profile><avatarIcon><![CDATA[https://a/x.jpg]]></avatarIcon>\
            <avatarMedium><![CDATA[https://a/x_medium.jpg]]></avatarMedium>\
            <avatarFull><![CDATA[https://a/x_full.jpg]]></avatarFull></profile>";
        let good = r#"{"success":true,"images":{"full":"https://a/y_full.jpg"}}"#;
        let bad = r#"{"success":false,"message":"图片&amp;太大<br>请换一张"}"#;
        let replies = vec![(200, xml.into()), (200, "<profile/>".into()), (200, good.into()), (200, bad.into())];
        let (editor, task) = steam(replies).await;
        let avatar = editor.avatar().await.unwrap().unwrap();
        assert_eq!((avatar.medium.as_str(), avatar.full.as_str()), ("https://a/x_medium.jpg", "https://a/x_full.jpg"));
        assert_eq!(editor.avatar().await, Ok(None));
        // 假服务器按文本收,图片内容用能当文本的 GIF
        editor.upload(b"GIF89a fake".to_vec()).await.unwrap();
        assert_eq!(editor.upload(b"GIF89a fake".to_vec()).await, Err(failed("Steam 没有接受：图片&太大 请换一张")));
        assert!(editor.upload(b"text".to_vec()).await.is_err(), "不是图片不发");
        let seen = task.await.unwrap();
        assert!(seen[2].starts_with("POST /actions/FileUploader "));
        for part in [
            "name=\"type\"\r\n\r\nplayer_avatar_image",
            &format!("name=\"sId\"\r\n\r\n{ID}"),
            "name=\"sessionid\"\r\n\r\nsid",
            "name=\"doSub\"\r\n\r\n1",
            "name=\"MAX_FILE_SIZE\"\r\n\r\n11",
            "name=\"avatar\"; filename=\"avatar.gif\"\r\nContent-Type: image/gif\r\n\r\nGIF89a fake",
        ] {
            assert!(seen[2].contains(part), "{part}\n{}", seen[2]);
        }
    }

    #[tokio::test]
    async fn says_what_went_wrong() {
        let blank = format!("<html>{ID} 还没有设置个人资料</html>");
        let (editor, _task) = steam(vec![
            (200, blank),
            (302, "/login/home/?goto=".into()),
            (200, "<html>登录</html>".into()),
            (429, String::new()),
            (302, "https://example.com/".into()),
        ])
        .await;
        assert_eq!(editor.read().await, Ok(None));
        for expected in [
            ProfileError::NeedLogin,
            ProfileError::NeedLogin,
            ProfileError::RateLimited,
            failed("被 Steam 带去了别的页面"),
        ] {
            assert_eq!(editor.read().await, Err(expected));
        }
        assert!(Editor::new(None, ID, "steamLoginSecure=x").is_err());
    }

    #[test]
    fn countries_have_names() {
        assert!(countries().len() > 200);
        assert_eq!((country_name("CN"), country_name(""), country_name("ZZ")), ("中国", "不显示", "ZZ"));
    }
}
