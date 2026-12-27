//! 批量改 Steam 个人资料:读现在的样子、一个个慢慢改、改之前存下原样好还原。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use cpui::{Bitmap, ClipboardImage};
use steam::profile::{Editor, Place, Profile, ProfileError};
use store::{ProfileBackup, account_key};
use tokio::task::spawn_blocking;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

use super::{Core, Event, Shared, art, home, online, pool};
use crate::log::Level;

const AT_ONCE: usize = 2;
/// Steam 的头像最大就是这么大,本机先裁好缩好再传
const AVATAR: u32 = 184;
/// 界面上的小图也留这么大,画的时候才缩:高分屏上 72 个点的格子有 144 个像素甚至更多
const THUMB: u32 = AVATAR;
/// 还原列表里的原头像每个账号一张,一直留着,只画 36 个点,不用那么大
const SAVED: u32 = 96;
const FILE_MAX: u64 = 20 * 1024 * 1024;
/// 连着几个账号被限流就不往下改了
const LIMITED_MAX: u32 = 2;

/// 要改成什么;`None` 的不动。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Want {
    pub name: Option<String>,
    pub avatar: Option<PathBuf>,
    pub summary: Option<String>,
    /// 国家代码,空是不显示
    pub country: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    Change(Want),
    /// 改回最近一次修改前的样子
    Restore,
}

/// 一个账号现在的资料。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    pub name: String,
    pub summary: String,
    pub country: String,
    pub avatar: Option<Bitmap>,
    /// 还没设置过社区资料
    pub blank: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum State {
    /// 还没点开始
    #[default]
    Waiting,
    Queued,
    Running,
    Done,
    Failed(String),
    /// 点了停止或被限流,没有动它
    Skipped,
}

pub enum ProfileEvent {
    /// 账号键、现在的资料
    Read(String, Result<Look, String>),
    /// 图片位置、小图;打不开是错误
    Thumb(PathBuf, Result<Bitmap, String>),
    /// 随机画好的头像;中途存不下去时带原因
    Made(Vec<PathBuf>, Option<String>),
    /// 哪一次、账号键、改到哪了
    Progress(i64, String, State),
}

enum Fault {
    Limited(String),
    Other(String),
}

impl From<ProfileError> for Fault {
    fn from(error: ProfileError) -> Self {
        match error {
            ProfileError::RateLimited => Self::Limited(error.to_string()),
            ProfileError::NeedLogin => Self::Other("网页登录已失效，请重新登录这个账号".to_owned()),
            ProfileError::Failed(text) => Self::Other(text),
        }
    }
}

impl From<String> for Fault {
    fn from(text: String) -> Self {
        Self::Other(text)
    }
}

impl Fault {
    fn text(self) -> String {
        match self {
            Self::Limited(text) | Self::Other(text) => text,
        }
    }

    fn after(self, done: &str) -> Self {
        match self {
            Self::Limited(text) => Self::Limited(format!("{done}{text}")),
            Self::Other(text) => Self::Other(format!("{done}{text}")),
        }
    }
}

/// 要写上去的内容。
#[derive(Default)]
struct Edit {
    name: Option<String>,
    summary: Option<String>,
    place: Option<Place>,
    avatar: Option<Vec<u8>>,
}

impl Core {
    /// 读这些账号现在的资料,只读,每个发一次 [`ProfileEvent::Read`]。
    pub fn read_profiles(&mut self, names: Vec<String>, stop: &CancellationToken) {
        let items = names.into_iter().map(|name| (name, stop.clone())).collect();
        self.for_each(items, AT_ONCE, async |shared, (name, stop): (String, CancellationToken)| {
            if !stop.is_cancelled() {
                let look = shared.look(&name).await.map_err(Fault::text);
                shared.send(Event::Profile(ProfileEvent::Read(account_key(&name), look)));
            }
        });
    }

    /// 读图片做成小图,每张发一次 [`ProfileEvent::Thumb`]。
    pub fn load_thumbs(&mut self, paths: Vec<PathBuf>) {
        self.for_each(paths, AT_ONCE, async |shared, path: PathBuf| {
            let file = path.clone();
            let work = spawn_blocking(move || square(&read_picture(&file)?, THUMB));
            let thumb = work.await.unwrap_or_else(|_| Err("图片打不开".to_owned()));
            shared.send(Event::Profile(ProfileEvent::Thumb(path, thumb)));
        });
    }

    /// 随机画几张头像,存在软件旁边的 avatars 文件夹。
    pub fn make_avatars(&mut self, count: usize, style: art::Style) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move {
            let work = spawn_blocking(move || {
                let folder = home().join("avatars");
                if let Err(error) = std::fs::create_dir_all(&folder) {
                    return (Vec::new(), Some(format!("头像文件夹建不了：{error}")));
                }
                let mut made = Vec::new();
                for _ in 0..count {
                    match art::make(&folder, AVATAR, style) {
                        Ok(path) => made.push(path),
                        Err(error) => return (made, Some(error)),
                    }
                }
                (made, None)
            });
            let (made, error) = work.await.unwrap_or_else(|_| (Vec::new(), Some("头像没画成".to_owned())));
            shared.send(Event::Profile(ProfileEvent::Made(made, error)));
        });
    }

    /// 一个个改,中间隔 `gap`。`run` 是这次修改的编号(开始的时间,毫秒);重试沿用原来的,免得盖掉原样。
    pub fn change_profiles(&mut self, run: i64, jobs: Vec<(String, Job)>, gap: Duration, stop: CancellationToken) {
        let shared = Arc::clone(&self.shared);
        self.spawn(async move { shared.change_all(run, jobs, gap, &stop, None).await });
    }
}

impl Shared {
    async fn change_all(
        &self,
        run: i64,
        jobs: Vec<(String, Job)>,
        gap: Duration,
        stop: &CancellationToken,
        base: Option<&str>,
    ) {
        let (mut limited, mut first) = (0, true);
        for (name, job) in jobs {
            let progress = |state| self.send(Event::Profile(ProfileEvent::Progress(run, account_key(&name), state)));
            if !first && limited < LIMITED_MAX {
                tokio::select! {
                    () = sleep(gap) => {}
                    () = stop.cancelled() => {}
                }
            }
            first = false;
            if limited >= LIMITED_MAX || stop.is_cancelled() {
                progress(State::Skipped);
                continue;
            }
            progress(State::Running);
            let result = match &job {
                Job::Change(want) => self.change(run, &name, want, base).await,
                Job::Restore => self.restore_profile(&name, base).await,
            };
            limited = if matches!(result, Err(Fault::Limited(_))) { limited + 1 } else { 0 };
            if limited == LIMITED_MAX {
                self.log(Level::Warn, "设置个人资料：连着被 Steam 限流，后面的账号先不改了，过一会再重试");
            }
            progress(match result {
                Ok(()) => State::Done,
                Err(fault) => State::Failed(fault.text()),
            });
        }
    }

    async fn editor(&self, name: &str, base: Option<&str>) -> Result<(Editor, String), Fault> {
        let session = self.store().session(name).map_err(|error| error.to_string())?.unwrap_or_default();
        if session.cookie_header.is_empty() && !online::is_live(self, name) {
            return Err(Fault::Other("这个账号没有网页会话，先登录一次".to_owned()));
        }
        let session = self.web_session(name).await?;
        let proxy = self.proxy_for(name)?.map(|(proxy, slot)| pool::endpoint(&proxy, slot.index));
        let mut editor = Editor::new(proxy.as_ref(), &session.steam_id, &session.cookie_header)?;
        if let Some(base) = base {
            editor.set_base(base);
        }
        Ok((editor, session.cookie_header))
    }

    /// 打开编辑页;网页登录过期了就让在线的账号换一次再试。
    async fn open(&self, name: &str, base: Option<&str>) -> Result<(Editor, Option<Profile>), Fault> {
        let (editor, cookie) = self.editor(name, base).await?;
        match editor.read().await {
            Err(ProfileError::NeedLogin) if self.fresh_login(name, &cookie).await => {
                let (editor, _) = self.editor(name, base).await?;
                let profile = editor.read().await?;
                Ok((editor, profile))
            }
            result => Ok((editor, result?)),
        }
    }

    async fn open_to_edit(&self, name: &str, base: Option<&str>) -> Result<(Editor, Profile), Fault> {
        let (editor, profile) = self.open(name, base).await?;
        if let Some(profile) = profile {
            return Ok((editor, profile));
        }
        editor.set_up().await?;
        let profile = editor.read().await?;
        Ok((editor, profile.ok_or_else(|| "没能开通社区资料，先在网页上设置一次".to_owned())?))
    }

    async fn look(&self, name: &str) -> Result<Look, Fault> {
        let (editor, profile) = self.open(name, None).await?;
        let blank = profile.is_none();
        let profile = profile.unwrap_or_default();
        // 头像看不到不影响别的
        let avatar = match editor.avatar().await {
            Ok(Some(avatar)) => editor.picture(&avatar.medium).await.ok(),
            _ => None,
        };
        let avatar = avatar.and_then(|bytes| square(&decode(&bytes).ok()?, THUMB).ok());
        Ok(Look { name: profile.name, summary: profile.summary, country: profile.place.country, avatar, blank })
    }

    async fn change(&self, run: i64, name: &str, want: &Want, base: Option<&str>) -> Result<(), Fault> {
        let avatar = match want.avatar.clone() {
            // 图片有问题就先别动账号
            Some(path) => {
                let work = spawn_blocking(move || to_png(&square(&read_picture(&path)?, AVATAR)?));
                Some(work.await.map_err(|_| "图片打不开".to_owned())??)
            }
            None => None,
        };
        let (editor, profile) = self.open_to_edit(name, base).await?;
        let mut backup = ProfileBackup {
            run,
            name: want.name.as_ref().map(|_| profile.name.clone()),
            summary: want.summary.as_ref().map(|_| profile.summary.clone()),
            place: want.country.as_ref().map(|_| {
                let Place { country, state, city } = profile.place.clone();
                [country, state, city]
            }),
            avatar: None,
        };
        if avatar.is_some() {
            match editor.avatar().await.map_err(|error| Fault::from(error).after("没存下原来的头像，没有改动："))?
            {
                Some(old) => {
                    let picture = editor.picture(&old.full).await;
                    let picture = picture.map_err(|error| Fault::from(error).after("没存下原来的头像，没有改动："))?;
                    backup.avatar = Some(BASE64_STANDARD.encode(picture));
                }
                None => self.log(Level::Warn, format!("{name}：Steam 没给出原来的头像，换了以后头像不能还原")),
            }
        }
        let saved = self.store().save_profile_backup(name, backup);
        saved.map_err(|error| format!("没存下原来的资料，没有改动：{error}"))?;
        let place = want.country.clone().map(|country| {
            // 换了国家,原来的州省、城市就对不上了
            if country == profile.place.country { profile.place.clone() } else { Place { country, ..Place::default() } }
        });
        let edit = Edit { name: want.name.clone(), summary: want.summary.clone(), place, avatar };
        self.apply(name, &editor, profile, edit).await
    }

    async fn restore_profile(&self, name: &str, base: Option<&str>) -> Result<(), Fault> {
        let backup = self.store().profile_backup(name).map_err(|error| error.to_string())?;
        let backup = backup.ok_or_else(|| "没有存过原来的资料".to_owned())?;
        let avatar = backup.avatar.map(|text| BASE64_STANDARD.decode(text)).transpose();
        let edit = Edit {
            name: backup.name,
            summary: backup.summary,
            place: backup.place.map(|[country, state, city]| Place { country, state, city }),
            avatar: avatar.map_err(|_| "存的头像坏了".to_owned())?,
        };
        let (editor, profile) = self.open_to_edit(name, base).await?;
        self.apply(name, &editor, profile, edit).await?;
        let removed = self.store().remove_profile_backup(name, backup.run);
        Ok(removed.map_err(|error| format!("已经还原，但记录没删掉：{error}"))?)
    }

    /// 只换要改的几项,别的照原样提交。
    async fn apply(&self, name: &str, editor: &Editor, old: Profile, edit: Edit) -> Result<(), Fault> {
        let mut new = old.clone();
        if let Some(name) = edit.name {
            new.name = name;
        }
        if let Some(summary) = edit.summary {
            new.summary = summary;
        }
        if let Some(place) = edit.place {
            new.place = place;
        }
        let changed = new != old;
        if changed {
            editor.save(&new).await?;
            self.learn_persona(name, &new.name);
        }
        if let Some(avatar) = edit.avatar {
            let done = if changed { "文字资料改好了，头像没换成：" } else { "头像没换成：" };
            editor.upload(avatar).await.map_err(|error| Fault::from(error).after(done))?;
        }
        Ok(())
    }

    /// 详情页的昵称也跟着换。
    fn learn_persona(&self, name: &str, persona: &str) {
        let saved = {
            let store = self.store();
            store.session(name).and_then(|session| match session {
                Some(mut session) => {
                    persona.clone_into(&mut session.persona_name);
                    store.put_session(&session)
                }
                None => Ok(()),
            })
        };
        match saved {
            Ok(()) => self.send(Event::Session),
            Err(error) => self.log(Level::Warn, format!("{name}：新昵称没存到本机：{error}")),
        }
    }
}

fn read_picture(path: &Path) -> Result<Bitmap, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let size = std::fs::metadata(path).map_err(|_| format!("找不到图片 {name}"))?.len();
    if size > FILE_MAX {
        return Err(format!("{name}：图片太大，最多 20 MB"));
    }
    let bytes = std::fs::read(path).map_err(|error| format!("{name}：{error}"))?;
    decode(&bytes).map_err(|error| format!("{name}：{error}"))
}

/// 按文件头认格式,扩展名写错了也能开。
fn decode(bytes: &[u8]) -> Result<Bitmap, String> {
    let bitmap = match bytes {
        [0x89, b'P', b'N', b'G', ..] => Bitmap::from_png(bytes),
        [0xff, 0xd8, ..] => Bitmap::from_jpeg(bytes),
        [b'R', b'I', b'F', b'F', ..] => Bitmap::from_webp(bytes),
        _ => return Err("只支持 JPG、PNG、WebP 图片".to_owned()),
    };
    bitmap.map_err(|_| "图片坏了，打不开".to_owned())
}

/// 居中裁成正方形,缩到边长不超过 `size`;透明的地方垫白色。
pub fn square(image: &Bitmap, size: u32) -> Result<Bitmap, String> {
    let (width, height) = (image.size().0 as usize, image.size().1 as usize);
    let side = width.min(height);
    let size = side.min(size as usize);
    let (left, top) = ((width - side) / 2, (height - side) / 2);
    let pixels = image.rgba();
    // 每个新点盖住哪些原来的点,各盖住多少(以 1/size 个点为单位,加起来是 side)
    let spans: Vec<Vec<(usize, u64)>> = (0..size)
        .map(|at| {
            let (from, to) = (at * side, (at + 1) * side);
            let covered = |source: usize| ((source + 1) * size).min(to) - (source * size).max(from);
            (from / size..to.div_ceil(size)).map(|source| (source, covered(source) as u64)).collect()
        })
        .collect();
    let mut out = Vec::with_capacity(size * size * 4);
    let count = (side * side * 255) as u64;
    for rows in &spans {
        for columns in &spans {
            let mut sum = [0_u64; 3];
            for (row, tall) in rows {
                let line = &pixels[((top + row) * width + left) * 4..];
                for (column, wide) in columns {
                    let pixel = &line[column * 4..][..4];
                    let alpha = u64::from(pixel[3]);
                    for (sum, value) in sum.iter_mut().zip(pixel) {
                        *sum += (u64::from(*value) * alpha + 255 * (255 - alpha)) * tall * wide;
                    }
                }
            }
            out.extend(sum.map(|sum| ((sum + count / 2) / count) as u8));
            out.push(255);
        }
    }
    Bitmap::from_rgba(size as u32, size as u32, out).filter(|_| size > 0).ok_or_else(|| "图片是空的".to_owned())
}

pub(super) fn to_png(image: &Bitmap) -> Result<Vec<u8>, String> {
    ClipboardImage::from_bitmap(image).map(|image| image.png().to_vec()).ok_or_else(|| "图片处理失败".to_owned())
}

/// 存下的原头像做成小图。
pub fn saved_thumb(backup: &ProfileBackup) -> Option<Bitmap> {
    let bytes = BASE64_STANDARD.decode(backup.avatar.as_ref()?).ok()?;
    square(&decode(&bytes).ok()?, SAVED).ok()
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use store::{NewAccount, Session, Store};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    /// 一个记得住资料的假 Steam。
    #[derive(Default)]
    struct Fake {
        name: String,
        summary: String,
        country: String,
        state: String,
        uploads: Vec<Vec<u8>>,
        picture: Vec<u8>,
        /// 接下来几次上传头像回 500
        broken_uploads: usize,
        limited: bool,
        requests: usize,
    }

    fn find(bytes: &[u8], part: &[u8]) -> Option<usize> {
        bytes.windows(part.len()).position(|window| window == part)
    }

    impl Fake {
        fn answer(&mut self, base: &str, head: &str, body: &[u8]) -> (u16, Vec<u8>) {
            self.requests += 1;
            if self.limited {
                return (429, Vec::new());
            }
            let path = head.split(' ').nth(1).unwrap();
            if path.ends_with("/edit/info") {
                let config = serde_json::json!({
                    "strPersonaName": self.name, "strRealName": "真名", "strSummary": self.summary, "strCustomURL": "",
                    "LocationData": {"locCountryCode": self.country, "locStateCode": self.state, "locCityCode": ""},
                });
                let config = config.to_string().replace('"', "&quot;");
                return (200, format!("<div data-profile-edit=\"{config}\"></div>").into_bytes());
            }
            if path.contains("xml=1") {
                return (200, format!("<avatarFull><![CDATA[{base}/a_full.jpg]]></avatarFull>").into_bytes());
            }
            if path.ends_with("/a_full.jpg") {
                return (200, self.picture.clone());
            }
            if path == "/actions/FileUploader" {
                if self.broken_uploads > 0 {
                    self.broken_uploads -= 1;
                    return (500, Vec::new());
                }
                let from = find(body, b"\x89PNG").unwrap();
                let to = from + find(&body[from..], b"\r\n--").unwrap();
                self.picture = body[from..to].to_vec();
                self.uploads.push(self.picture.clone());
                return (200, br#"{"success":true}"#.to_vec());
            }
            assert!(head.starts_with("POST ") && path.ends_with("/edit"), "{head}");
            for (key, value) in url::form_urlencoded::parse(body) {
                match &*key {
                    "personaName" => self.name = value.into_owned(),
                    "summary" => self.summary = value.into_owned(),
                    "country" => self.country = value.into_owned(),
                    "state" => self.state = value.into_owned(),
                    "real_name" => assert_eq!(value, "真名"),
                    _ => {}
                }
            }
            (200, br#"{"success":1}"#.to_vec())
        }
    }

    async fn serve(fake: Arc<Mutex<Fake>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let address = base.clone();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let (mut request, mut chunk) = (Vec::new(), [0; 4096]);
                let (head, body) = loop {
                    let size = stream.read(&mut chunk).await.unwrap();
                    request.extend_from_slice(&chunk[..size]);
                    let Some(at) = find(&request, b"\r\n\r\n") else { continue };
                    let head = String::from_utf8_lossy(&request[..at]).into_owned();
                    let lower = head.to_lowercase();
                    let length = lower.lines().find_map(|line| line.strip_prefix("content-length: "));
                    if request.len() - at - 4 >= length.map_or(0, |length| length.parse().unwrap()) {
                        break (head, request[at + 4..].to_vec());
                    }
                };
                let (status, reply) = fake.lock().unwrap().answer(&address, &head, &body);
                let head =
                    format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", reply.len());
                stream.write_all(head.as_bytes()).await.unwrap();
                stream.write_all(&reply).await.unwrap();
            }
        });
        base
    }

    fn picture(width: u32, height: u32, color: [u8; 4]) -> Bitmap {
        Bitmap::from_rgba(width, height, color.repeat((width * height) as usize)).unwrap()
    }

    fn core(names: &[&str]) -> Core {
        let store = Store::in_memory().unwrap();
        for name in names {
            let account = NewAccount { name: (*name).into(), password: "x".into(), shared_secret: String::new() };
            store.import_accounts(&[account], "test").unwrap();
            let session = Session {
                account_name: (*name).into(),
                steam_id: "76561190000000001".into(),
                cookie_header: "steamLoginSecure=x; sessionid=sid".into(),
                ..Session::default()
            };
            store.put_session(&session).unwrap();
        }
        Core::new(store)
    }

    fn states(core: &Core) -> Vec<(String, State)> {
        let progress = |event| match event {
            Event::Profile(ProfileEvent::Progress(_, key, state)) if state != State::Running => Some((key, state)),
            _ => None,
        };
        core.drain().into_iter().filter_map(progress).collect()
    }

    /// 改、头像传一半失败、重试、还原,从头走一遍。
    #[tokio::test]
    async fn changes_can_be_retried_and_undone() {
        let old = to_png(&picture(184, 184, [1, 2, 3, 255])).unwrap();
        let fake = Arc::new(Mutex::new(Fake {
            name: "原名".into(),
            summary: "原简介".into(),
            country: "CN".into(),
            state: "22".into(),
            picture: old.clone(),
            broken_uploads: 1,
            ..Fake::default()
        }));
        let base = serve(Arc::clone(&fake)).await;
        let file = std::env::temp_dir().join(format!("steam-tools-avatar-{}.png", std::process::id()));
        std::fs::write(&file, to_png(&picture(400, 300, [200, 0, 0, 255])).unwrap()).unwrap();
        let core = core(&["Fake"]);
        let want =
            Want { name: Some("新名".into()), avatar: Some(file.clone()), summary: None, country: Some("US".into()) };
        let stop = CancellationToken::new();
        let go = async |run, job| {
            core.shared.change_all(run, vec![("Fake".into(), job)], Duration::ZERO, &stop, Some(&base)).await;
            states(&core).remove(0).1
        };
        let State::Failed(reason) = go(1, Job::Change(want.clone())).await else { panic!() };
        assert!(reason.starts_with("文字资料改好了，头像没换成"), "{reason}");
        assert_eq!(go(1, Job::Change(want)).await, State::Done);
        {
            let fake = fake.lock().unwrap();
            assert_eq!((fake.name.as_str(), fake.summary.as_str()), ("新名", "原简介"), "没勾的不动");
            assert_eq!((fake.country.as_str(), fake.state.as_str()), ("US", ""), "换国家要清掉州省");
            let sent = Bitmap::from_png(&fake.uploads[0]).unwrap();
            assert_eq!((sent.size(), &sent.rgba()[..4]), ((184, 184), &[200, 0, 0, 255][..]));
        }
        assert_eq!(core.store().session("Fake").unwrap().unwrap().persona_name, "新名");
        assert_eq!(go(2, Job::Restore).await, State::Done);
        {
            let fake = fake.lock().unwrap();
            assert_eq!((fake.name.as_str(), fake.country.as_str(), fake.state.as_str()), ("原名", "CN", "22"));
            assert_eq!(fake.picture, old, "头像原样传回去");
        }
        assert_eq!(go(3, Job::Restore).await, State::Failed("没有存过原来的资料".into()));

        // 图片没了就什么都不动
        std::fs::remove_file(&file).unwrap();
        let before = fake.lock().unwrap().requests;
        let want = Want { name: Some("别改".into()), avatar: Some(file), ..Want::default() };
        assert!(matches!(go(4, Job::Change(want)).await, State::Failed(reason) if reason.contains("找不到图片")));
        assert_eq!(fake.lock().unwrap().requests, before);
    }

    #[tokio::test]
    async fn stops_when_limited_or_told_to() {
        let fake = Arc::new(Mutex::new(Fake { limited: true, ..Fake::default() }));
        let base = serve(Arc::clone(&fake)).await;
        let core = core(&["a", "b", "c", "d"]);
        let jobs = || -> Vec<(String, Job)> {
            let job = Job::Change(Want { name: Some("新名".into()), ..Want::default() });
            ["a", "b", "c", "d"].map(|name| (name.to_owned(), job.clone())).into()
        };
        let stop = CancellationToken::new();
        core.shared.change_all(1, jobs(), Duration::ZERO, &stop, Some(&base)).await;
        let seen = states(&core);
        assert!(seen[..2].iter().all(|(_, state)| matches!(state, State::Failed(reason) if reason.contains("限流"))));
        assert!(seen[2..].iter().all(|(_, state)| *state == State::Skipped));
        assert_eq!((seen.len(), fake.lock().unwrap().requests), (4, 2));
        stop.cancel();
        core.shared.change_all(2, jobs(), Duration::from_secs(60), &stop, Some(&base)).await;
        assert!(states(&core).iter().all(|(_, state)| *state == State::Skipped));
        assert_eq!(fake.lock().unwrap().requests, 2);
    }

    /// 没登录过的直接说明,不会去等。
    #[tokio::test]
    async fn accounts_without_a_login_fail() {
        let core = Core::new(Store::in_memory().unwrap());
        let jobs = vec![("Fake".to_owned(), Job::Change(Want::default()))];
        core.shared.change_all(1, jobs, Duration::ZERO, &CancellationToken::new(), None).await;
        assert!(matches!(&states(&core)[..], [(_, State::Failed(reason))] if reason.contains("先登录")));
    }

    #[test]
    fn pictures_are_cropped_and_flattened() {
        // 左右两边红,中间蓝:裁掉两边
        let mut pixels = Vec::new();
        for _ in 0..100 {
            pixels.extend([255, 0, 0, 255].repeat(50));
            pixels.extend([0, 0, 255, 255].repeat(100));
            pixels.extend([255, 0, 0, 255].repeat(50));
        }
        let cropped = square(&Bitmap::from_rgba(200, 100, pixels).unwrap(), 64).unwrap();
        assert_eq!(cropped.size(), (64, 64));
        assert!(cropped.rgba().chunks(4).all(|pixel| pixel == [0, 0, 255, 255]));
        // 三个点缩成两个:中间那个各分一半
        let line = [[0, 0, 0, 255], [90, 90, 90, 255], [240, 240, 240, 255]].concat().repeat(3);
        let small = square(&Bitmap::from_rgba(3, 3, line).unwrap(), 2).unwrap();
        assert_eq!((small.rgba()[0], small.rgba()[4]), (30, 190));
        let clear = square(&picture(10, 10, [0, 0, 0, 0]), 64).unwrap();
        assert_eq!((clear.size(), &clear.rgba()[..4]), ((10, 10), &[255; 4][..]), "小图不放大,透明垫白");
        assert!(decode(b"GIF89a").is_err());
    }
}
