//! 界面骨架:左侧导航、右侧页面、右下角的运行日志。

use std::collections::HashMap;
use std::time::Duration;

use cpui::{App, Appearance, Color, ColorStop, GradientShape, IconName, Rect, Ui};
use store::Store;

use crate::core::{Core, Event, Gc, Snapshot, Status};
use crate::log::{Level, Log};
use crate::logo;
use crate::memory;
use crate::pages::buygame::BuyGamePage;
use crate::pages::list::{self, PAGES, Page};
use crate::pages::purchase::PurchasePage;
use crate::pages::uu::UuPage;
use crate::pages::{Cx, accounts::AccountsPage, inventory::InventoryPage, market::MarketPage, proxies::ProxiesPage};

const APPEARANCES: [(Appearance, &str); 3] =
    [(Appearance::System, "跟随系统"), (Appearance::Light, "浅色"), (Appearance::Dark, "深色")];

const MEMORY_REFRESH: Duration = Duration::from_secs(2);

pub struct ToolApp {
    page: Page,
    appearance: Appearance,
    log: Log,
    core: Core,
    data: Snapshot,
    statuses: HashMap<String, Status>,
    /// 在线账号的 GC 连接
    gcs: HashMap<String, Gc>,
    accounts: AccountsPage,
    proxies: ProxiesPage,
    inventory: InventoryPage,
    market: MarketPage,
    purchase: PurchasePage,
    uu: UuPage,
    buygame: BuyGamePage,
    probing: bool,
    /// 数据打不开的原因;有的话账号和代理都不能用
    broken: Option<String>,
    /// 测试时下一帧要打开的窗口
    #[cfg(test)]
    open_first: Option<&'static str>,
}

impl ToolApp {
    /// `store` 打不开时带着原因启动,界面上说明,不动原来的文件。
    pub fn new(store: store::Result<Store>) -> Self {
        let (store, mut broken) = match store {
            Ok(store) => (store, None),
            Err(error) => (Store::in_memory().expect("内存数据库"), Some(error.to_string())),
        };
        let core = Core::new(store);
        let data = core.snapshot().unwrap_or_else(|error| {
            broken = Some(error.to_string());
            Snapshot::default()
        });
        let mut app = Self {
            page: Page::Accounts,
            appearance: Appearance::System,
            log: Log::default(),
            core,
            data,
            statuses: HashMap::new(),
            gcs: HashMap::new(),
            accounts: AccountsPage::default(),
            proxies: ProxiesPage::default(),
            inventory: InventoryPage::default(),
            market: MarketPage::default(),
            purchase: PurchasePage::default(),
            uu: UuPage::default(),
            buygame: BuyGamePage::default(),
            probing: false,
            broken,
            #[cfg(test)]
            open_first: None,
        };
        app.write(Level::Info, format!("Steam 工具台 v{} 已启动", env!("CARGO_PKG_VERSION")));
        if let Some(error) = &app.broken {
            app.log.push(Level::Error, format!("数据打不开：{error}"));
        }
        app
    }

    /// 把上次在线的账号登回来。
    pub fn restore(&mut self) {
        if self.broken.is_none() {
            self.core.restore();
            self.core.start_uu();
            let Self { core, data, statuses, gcs, log, buygame, purchase, .. } = self;
            let mut cx = Cx { core, data, statuses, gcs, log };
            buygame.restore(&mut cx);
            purchase.restore(&mut cx);
        }
    }

    fn write(&mut self, level: Level, text: impl Into<String>) {
        self.log.push(level, text);
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::ProbeFinished(result) => {
                self.probing = false;
                match result {
                    Ok(probe) => {
                        let route =
                            if probe.used_fallback { "，目录服务不可用，走备用服务器" } else { "" };
                        let country = if probe.country.is_empty() { "未知" } else { &probe.country };
                        let text = format!(
                            "可以连上 Steam，用时 {:.1} 秒，出口地区 {country}{route}",
                            probe.elapsed.as_secs_f64()
                        );
                        self.write(Level::Success, text);
                    }
                    Err(error) => self.write(Level::Error, error),
                }
            }
            Event::Log(level, text) => self.write(level, text),
            Event::Status(key, status) => {
                // 每次上线都从没连开始
                self.gcs.remove(&key);
                self.statuses.insert(key, status);
            }
            Event::Gc(key, gc) => {
                self.gcs.insert(key, gc);
            }
            Event::Changed => {
                self.accounts.changed();
                self.reload();
                let Self { core, data, statuses, gcs, log, uu, .. } = self;
                uu.changed(&mut Cx { core, data, statuses, gcs, log });
            }
            Event::Session => self.accounts.changed(),
            Event::Checked(id) => {
                self.proxies.checked(&id);
                self.reload();
            }
            Event::Icon(url, bitmap) => {
                let Self { core, data, statuses, gcs, log, inventory, market, .. } = self;
                let mut cx = Cx { core, data, statuses, gcs, log };
                inventory.handle(Event::Icon(url.clone(), bitmap.clone()), &mut cx);
                market.handle(Event::Icon(url, bitmap), &mut cx);
            }
            Event::Purchase(event) => {
                let Self { core, data, statuses, gcs, log, purchase, .. } = self;
                purchase.handle(event, &mut Cx { core, data, statuses, gcs, log });
            }
            Event::Uu(event) => {
                let Self { core, data, statuses, gcs, log, uu, .. } = self;
                uu.handle(event, &mut Cx { core, data, statuses, gcs, log });
            }
            Event::Market(_) => {
                let Self { core, data, statuses, gcs, log, market, .. } = self;
                market.handle(event, &mut Cx { core, data, statuses, gcs, log });
            }
            Event::BuyGame(event) => {
                let Self { core, data, statuses, gcs, log, buygame, .. } = self;
                buygame.handle(event, &mut Cx { core, data, statuses, gcs, log });
            }
            Event::Inventory(..) => {
                if let Event::Inventory(key, Ok(items)) = &event {
                    self.accounts.inventory_read(key, items.len());
                }
                let Self { core, data, statuses, gcs, log, inventory, .. } = self;
                inventory.handle(event, &mut Cx { core, data, statuses, gcs, log });
            }
            event @ (Event::Profile(..)
            | Event::Confirmations(..)
            | Event::Responded(..)
            | Event::HistoryPage(..)
            | Event::HistoryDone(..)) => {
                let Self { core, data, statuses, gcs, log, accounts, .. } = self;
                accounts.handle(event, &mut Cx { core, data, statuses, gcs, log });
            }
        }
    }

    fn reload(&mut self) {
        match self.core.snapshot() {
            Ok(data) => self.data = data,
            Err(error) => self.write(Level::Error, format!("读数据失败：{error}")),
        }
    }

    fn sidebar(&mut self, ui: &mut Ui<'_>) {
        ui.column().w(208).h_fill().p(8).gap(2).bg_surface().children(|ui| {
            ui.row().w_fill().px(8).py(10).gap(10).items_center().children(|ui| {
                brand(ui, 28.0);
                ui.heading("Steam 工具台");
            });
            let mut group = "";
            for entry in &PAGES {
                if entry.group != group {
                    group = entry.group;
                    ui.sidebar_label(group);
                }
                ui.sidebar_item(&mut self.page, entry.page, entry.label).icon(entry.icon);
            }
            ui.spacer();
            ui.row().w_fill().px(8).py(6).children(|ui| {
                ui.text(format_args!("v{}", env!("CARGO_PKG_VERSION"))).muted();
            });
        });
    }

    fn content(&mut self, ui: &mut Ui<'_>) {
        let entry = list::find(self.page);
        if self.page == Page::BuyGame && self.broken.is_none() {
            let Self { core, data, statuses, gcs, log, buygame, .. } = self;
            return buygame.show(ui, &mut Cx { core, data, statuses, gcs, log });
        }
        if matches!(
            self.page,
            Page::Accounts
                | Page::Library
                | Page::Proxies
                | Page::Inventory
                | Page::Market
                | Page::Purchase
                | Page::Uu
                | Page::BuyGame
        ) {
            if let Some(error) = &self.broken {
                ui.column().fill().p(24).gap(16).children(|ui| {
                    ui.title(entry.label);
                    ui.alert(error).title("数据打不开，原来的文件没有动过").danger();
                });
                return;
            }
            let Self {
                core, data, statuses, gcs, log, accounts, proxies, inventory, market, purchase, uu, page, ..
            } = self;
            let mut cx = Cx { core, data, statuses, gcs, log };
            match page {
                Page::Accounts => accounts.show(ui, &mut cx),
                Page::Library => accounts.show_library(ui, &mut cx),
                Page::Inventory => inventory.show(ui, &mut cx),
                Page::Market => market.show(ui, &mut cx),
                Page::Purchase => purchase.show(ui, &mut cx),
                Page::Uu => uu.show(ui, &mut cx),
                _ => proxies.show(ui, &mut cx),
            }
            return;
        }
        ui.scroll().fill().p(24).gap(16).children(|ui| {
            ui.title(entry.label);
            match self.page {
                Page::Settings => self.settings(ui),
                _ => {
                    ui.empty("这一页还没迁移过来").icon(entry.icon).description(entry.summary).children(|_| {});
                }
            }
        });
    }

    fn settings(&mut self, ui: &mut Ui<'_>) {
        ui.card().children(|ui| {
            ui.heading("外观");
            if ui.select(&mut self.appearance, &APPEARANCES).changed() {
                ui.set_appearance(self.appearance);
            }
        });
        ui.card().children(|ui| {
            ui.heading("内存占用");
            match memory::usage() {
                Some(usage) => {
                    let (set, private) = (memory::megabytes(usage.working_set), memory::megabytes(usage.private));
                    ui.text(format_args!("工作集 {set:.1} MB，专用内存 {private:.1} MB"));
                }
                None => {
                    ui.text("读不到内存占用").muted();
                }
            }
            ui.request_repaint_after(MEMORY_REFRESH);
        });
        ui.card().children(|ui| {
            ui.heading("Steam 连接检测");
            ui.text("用匿名身份连一次 Steam，不登录任何账号。结果写在右下角的运行日志里。").muted();
            let button = ui.button("检测连接").icon(IconName::Globe).primary().loading(self.probing);
            if button.clicked() && !self.probing {
                self.core.probe();
                self.probing = true;
                self.write(Level::Info, "正在连接 Steam…");
            }
        });
    }
}

fn brand(ui: &mut Ui<'_>, size: f32) {
    let scale = size / logo::GRID;
    ui.canvas(size, size).pointer_events_none().paint(|p| {
        let [from, to] = logo::PLATE_RGB.map(Color::hex);
        let plate = [ColorStop::new(from, 0.0), ColorStop::new(to, 1.0)];
        let radius = logo::PLATE_RADIUS * scale;
        p.fill_gradient(Rect::new(0.0, 0.0, size, size), radius, GradientShape::Linear(135.0), &plate);
        for shape in &logo::SHAPES {
            let rect = Rect::new(shape.x * scale, shape.y * scale, shape.w * scale, shape.h * scale);
            p.rounded(rect, shape.radius * scale, Color::hex(shape.rgb).alpha(shape.alpha));
        }
    });
}

impl App for ToolApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        #[cfg(test)]
        if let Some(dialog) = self.open_first.take() {
            ui.open_dialog(dialog);
        }
        self.core.set_waker(|| ui.waker());
        for event in self.core.drain() {
            self.handle(event);
        }
        ui.row().fill().children(|ui| {
            self.sidebar(ui);
            ui.vertical_separator();
            self.content(ui);
            self.accounts.tidy(&mut self.core);
        });
        self.log.show(ui);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use cpui::{Context, Offscreen, Theme};
    use steam::gc::Game;
    use store::proxies::{Binding, Check, CheckStatus, Proxy};

    use super::*;
    use crate::theme;

    const GC_X: f32 = 755.0;
    const SIZE: (f32, f32) = (1180.0, 760.0);

    /// 一个不显示的窗口,可以点和打字。
    struct Window {
        target: Offscreen,
        context: Context,
        app: ToolApp,
    }

    impl Window {
        fn new(app: ToolApp, theme: Theme) -> Self {
            Self::sized(app, theme, SIZE)
        }

        fn sized(app: ToolApp, mut theme: Theme, size: (f32, f32)) -> Self {
            // 不要动画,画出来就是最后的样子
            theme.motion = 0.0;
            let target = Offscreen::new(size.0, size.1, 1.0).unwrap();
            let mut window = Self { target, context: Context::new(theme), app };
            window.settle();
            window
        }

        /// 多画几帧,布局才稳定。
        fn settle(&mut self) {
            for _ in 0..4 {
                self.context.frame(&mut self.target, &mut self.app);
            }
        }

        fn open(&mut self, dialog: &'static str) {
            self.app.open_first = Some(dialog);
            self.settle();
        }

        fn click(&mut self, x: f32, y: f32) {
            self.context.input.pointer = Some((x, y));
            self.context.frame(&mut self.target, &mut self.app);
            (self.context.input.pressed, self.context.input.down) = (true, true);
            self.context.frame(&mut self.target, &mut self.app);
            (self.context.input.released, self.context.input.down) = (true, false);
            self.context.frame(&mut self.target, &mut self.app);
            self.settle();
        }

        fn type_text(&mut self, text: &str) {
            self.context.input.text = text.to_owned();
            self.settle();
        }

        fn press(&mut self, key: cpui::Key) {
            self.context.input.keys.push(key);
            self.settle();
        }

        /// 等后台做完,最多 20 秒。
        fn wait(&mut self, done: impl Fn(&ToolApp) -> bool) {
            for _ in 0..2000 {
                self.settle();
                if done(&self.app) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("等太久了");
        }

        /// 设了 STEAM_TOOLS_SHOTS 就把画面存成 BMP。
        fn shot(&self, name: &str) -> Vec<u32> {
            let shot = self.target.snapshot();
            if let Some(dir) = std::env::var_os("STEAM_TOOLS_SHOTS") {
                save_bmp(&Path::new(&dir).join(format!("{name}.bmp")), shot.width, shot.height, &shot.pixels);
            }
            shot.pixels.to_vec()
        }
    }

    fn save_bmp(path: &Path, width: u32, height: u32, pixels: &[u32]) {
        let mut out = b"BM".to_vec();
        for value in [54 + pixels.len() as u32 * 4, 0, 54, 40, width, height.wrapping_neg(), 1 | (32 << 16)] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&[0; 24]);
        out.extend(pixels.iter().flat_map(|pixel| pixel.to_le_bytes()));
        std::fs::write(path, out).unwrap();
    }

    #[test]
    fn every_page_renders_differently() {
        let mut window = Window::new(ToolApp::new(Store::in_memory()), theme::themes().0);
        let mut seen = Vec::new();
        for entry in &PAGES {
            window.app.page = entry.page;
            window.settle();
            let pixels = window.shot(&format!("{:?}", entry.page));
            assert!(!seen.contains(&pixels), "{} 和前面的页面画面一样", entry.label);
            seen.push(pixels);
        }
    }

    /// 编的账号和代理。
    fn sample() -> ToolApp {
        let store = Store::in_memory().unwrap();
        let secret = "ZmFrZSBzaGFyZWQgc2VjcmV0IDE=";
        let accounts: Vec<store::NewAccount> = (1..=14)
            .map(|i| store::NewAccount {
                name: format!("demo_user{i:02}"),
                password: "fake".into(),
                shared_secret: if i % 4 == 0 { String::new() } else { secret.into() },
            })
            .collect();
        store.import_accounts(&accounts, "test").unwrap();
        let mafile =
            serde_json::json!({"account_name": "demo_user01", "shared_secret": secret, "identity_secret": secret});
        store.import_mafile("demo_user01", &mafile).unwrap();
        store.update_wallet("demo_user01", true, Some(12.5), Some(1)).unwrap();
        store.update_wallet("demo_user02", true, Some(1888.0), Some(23)).unwrap();
        let group = store.create_group("主号").unwrap();
        store.assign_group(&["demo_user01".into(), "demo_user02".into()], &group.id).unwrap();
        let mut config = store.proxies().unwrap();
        config.save_group("", "美国", "blue").unwrap();
        let (us, now) = (config.groups[0].id.clone(), chrono::Utc::now().timestamp_millis());
        for i in 1..=3 {
            let proxy = Proxy {
                host: format!("p{i}.proxy.example.com"),
                port: 8080,
                group_ids: if i == 1 { vec![us.clone()] } else { Vec::new() },
                ..Proxy::default()
            };
            config.save_proxy(proxy).unwrap();
        }
        let check = |status, error: &str| Check {
            status,
            latency_ms: 183,
            ip: if error.is_empty() { "203.0.113.7".into() } else { String::new() },
            country: "US".into(),
            ips: vec![],
            samples: 1,
            error: error.into(),
            checked_at: now,
        };
        config.proxies[0].check = Some(check(CheckStatus::Healthy, ""));
        config.proxies[1].check = Some(check(CheckStatus::Unreachable, "超时"));
        let id = config.proxies[2].id.clone();
        config.bind(&["demo_user03".into()], Some(&Binding::Bind { proxy_ids: vec![id], group_ids: vec![] }));
        store.set_proxies(&config).unwrap();
        let mut app = ToolApp::new(Ok(store));
        for (key, status) in [
            ("demo_user01", Status::Online),
            ("demo_user02", Status::Connecting),
            ("demo_user03", Status::NeedCode),
            ("demo_user04", Status::Failed("账号或密码不对".into())),
            ("demo_user05", Status::Reconnecting),
        ] {
            app.handle(Event::Status(key.into(), status));
        }
        for (key, gc) in [("demo_user06", Gc::On(Game::Cs2)), ("demo_user07", Gc::Connecting(Game::Tf2))] {
            app.handle(Event::Status(key.into(), Status::Online));
            app.handle(Event::Gc(key.into(), gc));
        }
        app
    }

    #[test]
    fn accounts_and_proxies_show_data() {
        let mut window = Window::new(sample(), theme::themes().0);
        let accounts = window.shot("accounts-data");
        window.app.page = Page::Proxies;
        window.settle();
        assert!(accounts != window.shot("proxies-data"));
    }

    /// 点 GC 列会弹出菜单,连着的也能点。
    #[test]
    fn gc_column_opens_its_menu() {
        for (name, y) in [("off", 386.0), ("on", 586.0), ("connecting", 626.0)] {
            let mut window = Window::new(sample(), theme::themes().0);
            let before = window.shot("gc-column");
            window.click(GC_X, y);
            assert!(before != window.shot(&format!("gc-menu-{name}")));
            assert!(window.app.accounts.picked().is_empty(), "点按钮不该选中这一行");
        }
    }

    #[test]
    fn gc_is_forgotten_when_the_account_goes_offline() {
        let mut app = sample();
        app.handle(Event::Status("demo_user06".into(), Status::Reconnecting));
        app.handle(Event::Status("demo_user06".into(), Status::Online));
        assert!(!app.gcs.contains_key("demo_user06"));
    }

    #[test]
    fn unreadable_data_is_explained() {
        let light = theme::themes().0;
        let empty = Window::new(ToolApp::new(Store::in_memory()), light).shot("accounts-empty");
        let broken = ToolApp::new(Err(store::Error::Missing("C:/x/secrets/master.key".into())));
        assert!(empty != Window::new(broken, light).shot("accounts-broken"));
    }

    #[test]
    fn every_dialog_opens() {
        const DIALOGS: [(Page, &str); 11] = [
            (Page::Accounts, "import"),
            (Page::Accounts, "copy-old"),
            (Page::Accounts, "import-csv"),
            (Page::Accounts, "new-group"),
            (Page::Accounts, "remove-group"),
            (Page::Accounts, "confirmations"),
            (Page::Accounts, "account-proxy"),
            (Page::Accounts, "remove-accounts"),
            (Page::Proxies, "proxy"),
            (Page::Proxies, "proxy-import"),
            (Page::Proxies, "proxy-groups"),
        ];
        for (page, dialog) in DIALOGS {
            let mut window = Window::new(sample(), theme::themes().0);
            window.app.page = page;
            window.settle();
            let corner = |pixels: &[u32]| pixels[5];
            let closed = corner(&window.shot("closed"));
            window.open(dialog);
            // 弹窗打开时整个窗口变暗
            assert!(closed != corner(&window.shot(&format!("dialog-{dialog}"))), "{dialog} 没打开");
        }
    }

    #[test]
    fn rows_and_their_buttons_can_be_clicked() {
        let mut window = Window::new(sample(), theme::themes().1);
        window.shot("accounts-dark");
        // 点行里的空白不算勾选
        window.click(460.0, 386.0);
        assert!(window.app.accounts.picked().is_empty());
        window.click(254.0, 386.0);
        window.click(254.0, 466.0);
        assert_eq!(window.app.accounts.picked(), ["demo_user01", "demo_user03"]);
        window.shot("accounts-picked");
        // 第一行的“登出”
        window.click(1007.0, 386.0);
        assert_eq!(window.app.statuses["demo_user01"], Status::Offline);
        // 第二行的分组菜单
        let before = window.shot("accounts-picked");
        window.click(1031.0, 426.0);
        assert!(before != window.shot("accounts-menu"));
    }

    #[test]
    fn sequence_filters_and_columns_work() {
        let mut window = Window::new(sample(), theme::themes().0);
        // 按序号勾选 2–4
        window.click(390.0, 300.0);
        window.type_text("4");
        window.click(456.0, 300.0);
        window.type_text("2");
        window.click(510.0, 300.0);
        assert_eq!(window.app.accounts.picked(), ["demo_user02", "demo_user03", "demo_user04"]);

        let mut window = Window::new(sample(), theme::themes().0);
        let plain = window.shot("accounts-data");
        window.click(1114.0, 300.0);
        assert!(plain != window.shot("accounts-filter"));
        let mut window = Window::new(sample(), theme::themes().0);
        window.click(1144.0, 300.0);
        assert!(plain != window.shot("accounts-columns"));
        // 点分组标签按这个分组筛
        let mut window = Window::new(sample(), theme::themes().0);
        window.click(522.0, 386.0);
        assert!(plain != window.shot("accounts-filtered"));
    }

    #[test]
    fn names_and_tabs_lead_to_their_pages() {
        let mut window = Window::new(sample(), theme::themes().1);
        window.click(365.0, 386.0);
        let detail = window.shot("opened-account");
        // 面包屑回列表
        window.click(246.0, 35.0);
        assert!(detail != window.shot("opened-list"));
        window.click(329.0, 110.0);
        let groups = window.shot("opened-groups");
        window.click(260.0, 288.0);
        assert!(groups != window.shot("opened-group"));
    }

    #[test]
    fn accounts_can_be_typed_in() {
        let mut window = Window::new(ToolApp::new(Store::in_memory()), theme::themes().0);
        window.open("import");
        window.type_text("alice----pw1\nbob----pw2");
        window.shot("import-typed");
        // “导入”按钮
        window.click(798.0, 516.0);
        let names: Vec<&str> = window.app.data.rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["alice", "bob"]);
        window.shot("import-done");
    }

    #[test]
    fn account_details_and_groups_show() {
        let mut window = Window::new(sample(), theme::themes().0);
        window.app.accounts.open_account("demo_user01", false);
        window.settle();
        let overview = window.shot("account-detail");
        for (level, text) in [(Level::Info, "正在登录"), (Level::Success, "登录成功"), (Level::Error, "掉线了")]
        {
            window.app.write(level, format!("demo_user01：{text}"));
        }
        window.app.accounts.open_account("demo_user01", true);
        window.settle();
        assert!(overview != window.shot("account-log"));

        window.app.accounts.open_groups(None);
        window.settle();
        let list = window.shot("groups");
        let id = window.app.data.groups[0].id.clone();
        window.app.accounts.open_groups(Some(&id));
        window.settle();
        let editor = window.shot("group-edit");
        assert!(list != editor);
        window.open("add-accounts");
        assert!(editor != window.shot("group-add"));
    }

    #[test]
    fn purchase_history_is_shown_as_it_arrives() {
        use steam::history::{Entry, Kind, Money};

        let mut window = Window::new(sample(), theme::themes().0);
        window.app.accounts.show_history("demo_user01");
        window.open("history");
        let entries = |page: usize| -> Vec<Entry> {
            let kinds = Kind::ALL.into_iter().enumerate();
            let entry = |(at, kind): (usize, Kind)| {
                let money = |amount: f64| {
                    Some(Money { text: format!("¥ {amount:.2}"), amount: Some(amount), currency: "CNY".into() })
                };
                Entry {
                    date: format!("2026-{:02}-{:02}", 12 - page, 20 - at),
                    date_text: String::new(),
                    items: vec!["Counter-Strike 2".into(), format!("物品 {at}")],
                    kind_text: kind.label().into(),
                    kind,
                    market_count: if kind == Kind::MarketBuy { 3 } else { 0 },
                    payment: vec!["Steam 钱包".into()],
                    refunded: at == 0,
                    total: money(12.5 * (at + 1) as f64),
                    wallet_change: money(if kind.is_spending() { -8.0 } else { 8.0 }),
                    wallet_balance: money(100.0),
                }
            };
            kinds.map(entry).collect()
        };
        window.app.handle(Event::HistoryPage("demo_user01".into(), entries(0)));
        window.settle();
        let first = window.shot("history-loading");
        window.app.handle(Event::HistoryPage("demo_user01".into(), entries(1)));
        window.app.handle(Event::HistoryDone("demo_user01".into(), Err("第 3 页消费记录：请求太频繁".into())));
        window.settle();
        assert!(first != window.shot("history-stopped"));
    }

    #[test]
    fn confirmations_and_bindings_show() {
        let mut window = Window::new(sample(), theme::themes().0);
        window.open("confirmations");
        let mut trade = steam::confirm::Confirmation::default();
        (trade.id, trade.kind, trade.created_at) = ("1".into(), 2, 1_700_000_000);
        trade.headline = "Trade with Alice".into();
        trade.summary = vec!["You will give up 3 items".into(), "You will receive nothing".into()];
        let mut listing = trade.clone();
        (listing.id, listing.kind, listing.headline) = ("2".into(), 3, "Sell - Fracture Case".into());
        window.app.handle(Event::Confirmations(String::new(), Ok(vec![trade, listing])));
        window.settle();
        window.shot("confirmations-list");
    }

    /// 一个在线账号,和一批编的物品。
    fn with_inventory(theme: Theme) -> Window {
        use std::sync::Arc;
        use steam::inventory::{About, Category, Item};

        let kinds = [
            ("AK-47 | 红线", "步枪", "保密", "久经沙场", Some(0.2134), Some(Category::Skin)),
            ("命悬一线武器箱", "武器箱", "普通级", "", None, Some(Category::Case)),
            ("运动手套（★）| 潘多拉之盒", "手套", "非凡", "略有磨损", Some(0.1123), Some(Category::Skin)),
            ("印花 | 冠军（全息）", "印花", "卓越", "", None, Some(Category::Sticker)),
            ("P250 | 沙丘", "手枪", "消费级", "战痕累累", Some(0.78), Some(Category::Skin)),
            ("2024 年服役勋章", "收藏品", "非凡", "", None, None),
        ];
        let now = chrono::Utc::now().timestamp();
        let items = (0..200_u64)
            .map(|i| {
                let (name, kind, rarity, exterior, wear, category) = kinds[i as usize % kinds.len()];
                let about = About {
                    name: name.into(),
                    market_name: format!("Item {} (Field-Tested)", i % 6),
                    kind: kind.into(),
                    category,
                    rarity: rarity.into(),
                    exterior: exterior.into(),
                    collection: "凤凰收藏品".into(),
                    icon: format!("icon-{}", i % 6),
                    tradable: i % 6 != 5,
                    marketable: i % 6 != 5,
                    ..About::default()
                };
                Item {
                    app: 730,
                    asset_id: 40_000_000_000 + i,
                    about: Arc::new(about),
                    amount: 1,
                    tradable_after: (i % 4 == 1).then_some(now + 86400 * (1 + i as i64 % 7)),
                    wear,
                    seed: wear.map(|_| 661),
                }
            })
            .collect();
        let pixels = [217_u8, 119, 6, 255].repeat(64 * 48);
        let icon = cpui::Bitmap::from_rgba(64, 48, pixels).unwrap();
        let mut app = sample();
        app.page = Page::Inventory;
        app.inventory.put("demo_user01", items, &icon);
        Window::new(app, theme)
    }

    #[test]
    fn inventory_shows_cards_lists_and_details() {
        let mut window = with_inventory(theme::themes().0);
        let cards = window.shot("inventory-cards");
        window.click(310.0, 330.0);
        assert_eq!(window.app.inventory.looking_at(), 1);
        window.shot("inventory-item");

        let mut window = with_inventory(theme::themes().1);
        window.shot("inventory-dark");
        window.app.inventory.set_view(true, true);
        window.settle();
        assert!(cards != window.shot("inventory-list"));
        window.click(500.0, 330.0);
        assert!(window.app.inventory.looking_at() > 1);
        window.shot("inventory-stack");
    }

    #[test]
    fn inventory_failure_is_explained() {
        let mut app = sample();
        app.page = Page::Inventory;
        let mut window = Window::new(app, theme::themes().0);
        window.shot("inventory-loading");
        // 测试里的账号没有真的登录,很快就会回来说不在线
        for _ in 0..100 {
            std::thread::sleep(Duration::from_millis(10));
            window.settle();
        }
        window.shot("inventory-failed");
        assert!(window.app.inventory.failed());
    }

    fn with_market(theme: Theme, tab: usize, size: (f32, f32)) -> Window {
        let mut app = sample();
        app.page = Page::Market;
        app.market.put_sample("demo_user01", tab);
        Window::sized(app, theme, size)
    }

    #[test]
    fn uu_page_shows_accounts_and_tokens() {
        let (light, dark) = theme::themes();
        let mut seen = Vec::new();
        for (theme, size, look) in [
            (light, SIZE, "light"),
            (dark, (1640.0, 900.0), "wide"),
            (light, (860.0, 560.0), "small"),
            (light, (1300.0, 820.0), "usual"),
        ] {
            let mut app = sample();
            app.page = Page::Uu;
            app.uu.put_sample();
            let mut window = Window::sized(app, theme, size);
            let pixels = window.shot(&format!("uu-{look}"));
            assert!(!seen.contains(&pixels));
            seen.push(pixels);
            if look == "light" {
                window.open("uu-token");
                assert!(!seen.contains(&window.shot("uu-token")));
            }
        }
    }

    #[test]
    fn uu_switches_and_removal_work() {
        let mut app = sample();
        let token = store::UuToken::new("t", "7", "卖家", "", None);
        app.core.store().save_uu_token(&token).unwrap();
        app.core.store().save_uu_binding(&store::UuBinding::new("demo_user08", &token)).unwrap();
        app.core.start_uu();
        app.page = Page::Uu;
        let mut window = Window::new(app, theme::themes().0);
        window.click(711.0, 176.0);
        assert!(window.app.core.store().uu_bindings().unwrap()[0].delivers(440));
        window.click(711.0, 176.0);
        assert!(!window.app.core.store().uu_bindings().unwrap()[0].delivers(440));
        window.shot("uu-before-remove");
        window.click(1030.0, 192.0);
        window.shot("uu-remove");
        assert_eq!(window.app.core.uu().accounts.len(), 1, "要先确认");
        window.press(cpui::Key::Escape);
        assert_eq!(window.app.core.uu().accounts.len(), 1);
    }

    #[test]
    fn market_tabs_show_data() {
        let (light, dark) = theme::themes();
        let mut seen = Vec::new();
        for (tab, name) in ["buy", "sell", "listings", "deals"].into_iter().enumerate() {
            for (theme, size, look) in
                [(light, SIZE, "light"), (dark, (1440.0, 1000.0), "wide"), (light, (1180.0, 2000.0), "tall")]
            {
                let mut window = with_market(theme, tab, size);
                window.settle();
                let pixels = window.shot(&format!("market-{name}-{look}"));
                assert!(!seen.contains(&pixels), "{name} {look}");
                seen.push(pixels);
            }
        }
    }

    #[test]
    fn market_products_can_be_searched() {
        let light = theme::themes().0;
        let mut window = with_market(light, 0, SIZE);
        window.click(1044.0, 310.0);
        window.click(500.0, 310.0);
        window.type_text("kilowatt");
        assert_eq!(window.app.market.product(), None);
        let before = window.shot("market-search-empty");
        for _ in 0..300 {
            std::thread::sleep(Duration::from_millis(10));
            window.settle();
        }
        assert!(before != window.shot("market-search"));
        window.press(cpui::Key::Enter);
        assert!(window.app.market.product().is_some_and(|name| name.contains("Kilowatt")));
    }

    /// 挂单、上架、下架都要先确认;没登录查不到价格时要说出来,不能直接上架。
    #[test]
    fn market_actions_ask_first() {
        let light = theme::themes().0;
        let dimmed = |window: &Window, name: &str| window.shot(name)[5];
        let mut window = with_market(light, 0, (1180.0, 2000.0));
        let plain = dimmed(&window, "market-plain");
        window.click(1098.0, 1198.0);
        assert!(plain != dimmed(&window, "market-buy-confirm"));

        let mut window = with_market(light, 1, (1180.0, 2000.0));
        window.click(1085.0, 1029.0);
        window.wait(|app| app.market.selling().0 > 0);
        assert!(plain != dimmed(&window, "market-sell-changed"));
        assert_eq!(window.app.market.selling(), (2, false));

        let mut window = with_market(light, 2, SIZE);
        window.click(1008.0, 224.0);
        assert!(plain != dimmed(&window, "market-remove-confirm"));
    }

    fn with_games(theme: Theme, size: (f32, f32)) -> Window {
        let mut app = sample();
        app.page = Page::BuyGame;
        app.buygame.put_sample(&["demo_user01", "demo_user06"]);
        Window::sized(app, theme, size)
    }

    #[test]
    fn buying_games_shows_the_form_and_results() {
        let (light, dark) = theme::themes();
        let mut empty = Window::new(ToolApp::new(Store::in_memory()), light);
        empty.app.page = Page::BuyGame;
        empty.settle();
        let mut seen = vec![empty.shot("buygame-empty")];
        for (theme, size, look) in [(light, (1300.0, 820.0), "wide"), (dark, (1180.0, 1400.0), "tall")] {
            let mut window = with_games(theme, size);
            seen.push(window.shot(&format!("buygame-form-{look}")));
            window.app.buygame.put_results(false);
            window.app.buygame.put_hold("demo_user03");
            window.settle();
            seen.push(window.shot(&format!("buygame-results-{look}")));
            window.app.buygame.put_results(true);
            window.settle();
            seen.push(window.shot(&format!("buygame-dry-{look}")));
        }
        let count = seen.len();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), count);
    }

    /// 查好价只会弹确认框,按回车是取消;点了确认才开始买。付款没等到结果的要单独留着。
    #[test]
    fn games_are_bought_only_after_a_yes() {
        use crate::core::buygame::{GameEvent, Progress, State};

        let mut window = with_games(theme::themes().0, (1300.0, 820.0));
        let plain = window.shot("buygame-plain")[5];
        window.app.buygame.put_price(&["demo_user01", "demo_user06"], 1499);
        window.settle();
        assert!(plain != window.shot("buygame-confirm")[5]);
        window.press(cpui::Key::Enter);
        assert_eq!((window.app.buygame.state(), window.shot("buygame-cancelled")[5]), ((0, 0), plain));

        window.app.buygame.put_price(&["demo_user01"], 1499);
        window.settle();
        window.press(cpui::Key::Tab);
        window.press(cpui::Key::Enter);
        assert_eq!(window.app.buygame.state(), (1, 0));

        let unsure = Progress { total: Some(1499), transaction: "9001".into(), state: State::Unsure("超时".into()) };
        window.app.handle(Event::BuyGame(GameEvent::Progress("demo_user01".into(), unsure)));
        assert_eq!(window.app.buygame.state(), (1, 1));
        let checked = |result| Event::BuyGame(GameEvent::Checked("9001".into(), result));
        window.app.handle(checked(Err("没连上".into())));
        assert_eq!(window.app.buygame.state(), (1, 1), "没查成的还要留着");
        window.app.handle(checked(Ok(steam::checkout::Paid::Done)));
        assert_eq!(window.app.buygame.state(), (1, 0));
    }

    /// 上次关软件前没核实的付款,重开后还在,点了「我已核实」才没有。
    #[test]
    fn unsure_payments_survive_a_restart() {
        let mut app = sample();
        let (name, transaction) = ("demo_user03".to_owned(), "9002".to_owned());
        let payment = store::UnsurePayment { name, transaction, reason: "超时".into() };
        app.core.store().save_unsure_payment(store::Paying::Game, payment).unwrap();
        let ToolApp { core, data, statuses, gcs, log, buygame, .. } = &mut app;
        buygame.restore(&mut Cx { core, data, statuses, gcs, log });
        app.page = Page::BuyGame;
        let mut window = Window::sized(app, theme::themes().0, (1300.0, 820.0));
        assert_eq!(window.app.buygame.state(), (0, 1));
        window.shot("buygame-restored");
        window.click(1225.0, 264.0);
        assert_eq!(window.app.buygame.state(), (0, 0));
        assert!(window.app.core.unsure_payments().unwrap().is_empty());
    }

    fn with_purchase(theme: Theme, size: (f32, f32)) -> Window {
        use crate::core::purchase::Catalog;
        use steam::shop::{items::Item, sheet::Prices};

        let item = |line: &str| {
            let cells: Vec<&str> = line.split('\t').collect();
            let price = |at: usize| cells[at].parse::<i64>().unwrap();
            let prices = [("USD", price(3)), ("CNY", price(4)), ("EUR", price(3) * 9 / 10), ("XYZ", 5)];
            Item {
                def_index: cells[0].parse().unwrap(),
                name: cells[1].into(),
                category: cells[2].into(),
                prices: Prices(prices.map(|(iso, price)| (iso.to_owned(), price)).into()),
            }
        };
        let items = include_str!("../../steam/data/test/cs2-catalog.tsv").lines().map(item).collect();
        let mut app = sample();
        app.page = Page::Purchase;
        app.handle(Event::Gc("demo_user01".into(), Gc::On(Game::Cs2)));
        app.purchase.put_sample(Catalog { items, fetched_at: 1_766_800_000 }, "demo_user01");
        Window::sized(app, theme, size)
    }

    #[test]
    fn purchase_shows_goods_carts_and_tasks() {
        let (light, dark) = theme::themes();
        let mut seen = vec![Window::new(sample(), light).shot("purchase-accounts")];
        for (theme, size, look) in
            [(light, SIZE, "narrow"), (dark, (1440.0, 900.0), "wide"), (light, (1300.0, 820.0), "light")]
        {
            let window = with_purchase(theme, size);
            assert!(window.app.purchase.in_cart() > 0);
            let pixels = window.shot(&format!("purchase-{look}"));
            assert!(!seen.contains(&pixels), "{look}");
            seen.push(pixels);
        }
        let mut window = with_purchase(light, (1300.0, 820.0));
        window.app.purchase.put_major_sample("demo_user01");
        window.open("major");
        window.shot("purchase-major");
    }

    const ADD: (f32, f32) = (700.0, 300.0);
    const SUBMIT: (f32, f32) = (1226.0, 116.0);
    const CONFIRM: (f32, f32) = (798.0, 463.0);
    const PRICES: (f32, f32) = (636.0, 297.0);

    /// 花钱的都要先确认;确认前没有任务。测试里的账号没有真的登录,任务会说不在线。
    #[test]
    fn purchases_ask_first() {
        let light = theme::themes().0;
        let size = (1300.0, 820.0);
        let mut window = with_purchase(light, size);
        let plain = window.shot("purchase-plain")[5];
        let had = window.app.purchase.in_cart();
        window.click(ADD.0, ADD.1);
        assert_eq!(window.app.purchase.in_cart(), had + 1, "加入购物车");
        window.shot("purchase-added");
        window.click(SUBMIT.0, SUBMIT.1);
        assert!(window.app.purchase.asking() && plain != window.shot("purchase-confirm")[5]);
        assert_eq!(window.app.purchase.task_count(), 1, "只有原来那个编的任务");
        window.press(cpui::Key::Escape);
        assert_eq!((window.app.purchase.task_count(), window.app.purchase.in_cart()), (1, had + 1));

        window.click(SUBMIT.0, SUBMIT.1);
        window.click(CONFIRM.0, CONFIRM.1);
        assert_eq!((window.app.purchase.task_count(), window.app.purchase.in_cart()), (2, 0));
        window.wait(|app| app.purchase.newest_error().contains("不在线"));
        window.click(900.0, 466.0);
        window.shot("purchase-failed");

        let mut window = with_purchase(light, size);
        window.app.purchase.put_major_sample("demo_user01");
        window.open("major");
        window.click(847.0, 127.0);
        assert!(window.app.purchase.activating());
        window.shot("purchase-activate");
        window.press(cpui::Key::Escape);

        let mut window = with_purchase(light, size);
        window.click(PRICES.0, PRICES.1);
        window.shot("purchase-prices");
    }

    #[test]
    fn unsure_orders_survive_a_restart() {
        let mut window = with_purchase(theme::themes().0, (1300.0, 820.0));
        let (name, transaction) = ("demo_user01".to_owned(), "CS2-1-1".to_owned());
        let order =
            store::UnsurePayment { name, transaction, reason: "CS2 20 件 ¥20.00，等成交回应超时".into() };
        window.app.core.store().save_unsure_payment(store::Paying::InGame, order).unwrap();
        let ToolApp { core, data, statuses, gcs, log, purchase, .. } = &mut window.app;
        purchase.restore(&mut Cx { core, data, statuses, gcs, log });
        window.settle();
        assert_eq!(window.app.purchase.unsure_count(), 1);
        window.shot("purchase-unsure");
        window.click(SUBMIT.0, SUBMIT.1);
        window.click(CONFIRM.0, CONFIRM.1);
        assert_eq!(window.app.purchase.task_count(), 1, "没核实不能再买");
        assert!(window.app.purchase.in_cart() > 0, "购物车还在");
    }

    fn with_profile(theme: Theme, size: (f32, f32)) -> Window {
        let mut app = sample();
        let names = ["demo_user01", "demo_user02", "demo_user03", "demo_user04", "demo_user05", "demo_user06"];
        app.accounts.open_profile().put_sample(&names);
        Window::sized(app, theme, size)
    }

    fn put_old_profiles(window: &mut Window) {
        use crate::core::profile::Look;

        let page = window.app.accounts.open_profile();
        let gray = cpui::Bitmap::from_rgba(64, 64, [120_u8, 120, 120, 255].repeat(64 * 64)).unwrap();
        let look = |name: &str, summary: &str, blank| Look {
            name: name.into(),
            summary: summary.into(),
            country: "RU".into(),
            avatar: Some(gray.clone()),
            blank,
        };
        page.put_old("demo_user01", Ok(look("老名字", "以前的简介", false)));
        page.put_old("demo_user02", Ok(look("一个特别特别长的名字用来看看会不会挤坏", "", false)));
        page.put_old("demo_user03", Err("网页登录已失效，请重新登录这个账号".into()));
        page.put_old("demo_user04", Ok(look("", "", true)));
        window.settle();
    }

    #[test]
    fn profiles_are_filled_and_previewed() {
        let (light, dark) = theme::themes();
        for (theme, size, look) in [(light, (1300.0, 820.0), "light"), (dark, (860.0, 560.0), "small")] {
            let mut window = with_profile(theme, size);
            window.app.accounts.open_profile().use_all();
            window.settle();
            let library = window.shot(&format!("profile-library-{look}"));
            window.app.accounts.open_profile().fill_same();
            window.settle();
            assert!(library != window.shot(&format!("profile-same-{look}")));
            let mut window = with_profile(theme, size);
            window.app.accounts.open_profile().use_all();
            window.click(size.0 - 60.0, PREVIEW_Y);
            put_old_profiles(&mut window);
            window.shot(&format!("profile-preview-{look}"));
            let (run, names, _) = window.app.accounts.open_profile().plan();
            let names: Vec<&str> = names.iter().filter_map(Option::as_deref).collect();
            assert_eq!(
                (run, &names[..]),
                (0, &["夜航船", "Foxglove", "北纬三十度", "星河", "CloudNine", "夜航船"][..])
            );
        }
    }

    const PREVIEW_Y: f32 = 162.0;

    /// 要先确认才开始;测试里的账号没登录过,都会说明原因,能重试,单个也能调整。
    #[test]
    fn profiles_are_changed_only_after_a_yes() {
        use crate::core::profile::State;

        let size = (1300.0, 820.0);
        let mut window = with_profile(theme::themes().0, size);
        window.app.accounts.open_profile().use_all();
        window.app.accounts.open_profile().fill_same();
        window.settle();
        window.click(size.0 - 60.0, PREVIEW_Y);
        put_old_profiles(&mut window);
        let plain = window.shot("profile-ready")[5];
        // 第一行的「单独调整」
        window.click(1214.0, 259.0);
        assert!(plain != window.shot("profile-edit")[5]);
        window.press(cpui::Key::Escape);
        window.click(size.0 - 76.0, PREVIEW_Y);
        assert!(plain != window.shot("profile-confirm")[5]);
        window.press(cpui::Key::Escape);
        assert_eq!(window.app.accounts.open_profile().plan().0, 0, "没确认不能开始");
        window.click(size.0 - 76.0, PREVIEW_Y);
        window.click(798.0, 463.0);
        window.shot("profile-running");
        let (run, names, states) = window.app.accounts.open_profile().plan();
        assert!(run > 0 && states.iter().all(|state| *state != State::Waiting));
        assert_eq!(names[0].as_deref(), Some("Lucky01"));
        for at in 1..=6 {
            let state = if at == 2 { State::Failed("网页登录已失效".into()) } else { State::Done };
            let event = crate::core::profile::ProfileEvent::Progress(run, format!("demo_user{at:02}"), state);
            window.app.handle(Event::Profile(event));
        }
        window.settle();
        window.shot("profile-finished");
        window.click(size.0 - 90.0, PREVIEW_Y);
        let (again, _, states) = window.app.accounts.open_profile().plan();
        assert_eq!(again, run, "重试沿用原来的编号");
        assert!(states[0] == State::Done && states[1] != State::Done);
        window.shot("profile-retry");
    }

    #[test]
    fn profile_button_and_library_dialog_open() {
        let mut window = Window::new(sample(), theme::themes().0);
        window.click(254.0, 386.0);
        window.shot("profile-button");
        let mut window = with_profile(theme::themes().0, (1300.0, 820.0));
        window.click(418.0, 254.0);
        window.type_text("新名字\n");
        window.shot("profile-names");
        let mut window = with_profile(theme::themes().0, (1300.0, 820.0));
        assert_eq!(window.app.accounts.open_profile().next(), [2, 0, 0, 0]);
        let backup = store::ProfileBackup { run: 1, name: Some("原名".into()), ..Default::default() };
        window.app.core.store().save_profile_backup("demo_user01", backup).unwrap();
        window.click(1105.0, PREVIEW_Y);
        let (run, names, _) = window.app.accounts.open_profile().plan();
        assert_eq!((run, &names[..]), (0, &[Some("原名".to_owned())][..]), "先预览,不直接还原");
        window.shot("profile-restore");
    }

    /// 侧边栏的资料库:四项都能看,删之前要确认,删完「设置个人资料」用的是新的。
    #[test]
    fn library_page_lists_and_removes() {
        let (light, dark) = theme::themes();
        for (theme, size, look) in [(light, (1300.0, 820.0), "light"), (dark, (860.0, 560.0), "small")] {
            let mut window = with_profile(theme, size);
            window.app.page = Page::Library;
            let mut seen = Vec::new();
            for (field, name) in ["names", "avatars", "summaries", "countries"].into_iter().enumerate() {
                window.app.accounts.open_profile().show_field(field);
                window.settle();
                seen.push(window.shot(&format!("library-{name}-{look}")));
            }
            seen.dedup();
            assert_eq!(seen.len(), 4);
        }
        let mut window = with_profile(theme::themes().0, (1300.0, 820.0));
        window.app.accounts.open_profile().use_all();
        window.settle();
        // 「设置个人资料」里点一张头像,也是从资料库拿掉
        window.click(269.0, 452.0);
        assert_eq!(window.app.accounts.open_profile().stock()[1], 3);
        window.app.core.make_avatars(2, Default::default());
        window.wait(|app| app.core.store().profile_library().unwrap().avatars.len() == 5);
        for path in &window.app.core.store().profile_library().unwrap().avatars[3..] {
            std::fs::remove_file(path).unwrap();
        }
        let mut window = with_profile(theme::themes().0, (1300.0, 820.0));
        window.app.page = Page::Library;
        window.settle();
        // 第一行的删除,要确认才删
        window.click(1251.0, 218.0);
        window.shot("library-remove");
        assert_eq!(window.app.accounts.open_profile().stock()[0], 5);
        window.press(cpui::Key::Escape);
        assert_eq!(window.app.accounts.open_profile().stock()[0], 5);
        window.click(1251.0, 218.0);
        window.click(811.0, 441.0);
        assert_eq!(window.app.accounts.open_profile().stock()[0], 4);
        assert_eq!(window.app.core.store().profile_library().unwrap().names.len(), 4, "存下来了");
        window.click(1220.0, 40.0);
        window.shot("library-make-names");
        // 默认 50 个
        window.click(858.0, 474.0);
        window.shot("library-made-names");
        assert_eq!(window.app.core.store().profile_library().unwrap().names.len(), 54);
        window.app.accounts.open_profile().show_field(1);
        window.settle();
        let plain = window.shot("library-picked");
        window.click(380.0, 200.0);
        // 右边的「删除所选」,只删选中的那张
        assert!(plain != window.shot("library-picked"));
        window.click(1220.0, 132.0);
        window.click(811.0, 441.0);
        assert_eq!(window.app.accounts.open_profile().stock()[1], 3);
        window.click(1220.0, 40.0);
        window.shot("library-make");
        window.press(cpui::Key::Escape);
        let made = crate::core::profile::ProfileEvent::Made(vec!["C:/头像/5.png".into()], Some("磁盘满了".into()));
        window.app.handle(Event::Profile(made));
        window.settle();
        window.shot("library-made");
        assert_eq!(window.app.core.store().profile_library().unwrap().avatars.len(), 4);
    }

    #[test]
    fn library_pictures_stay_sharp_on_a_200_percent_screen() {
        let folder = std::env::temp_dir().join(format!("steam-tools-sharp-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        // 72 个点宽的格子在 200% 的屏幕上是 144 个像素,一黑一白的竖线应该原样画出来
        let stripes = [[0, 0, 0, 255], [255; 4]].concat().repeat(144 * 72);
        let stripes = cpui::Bitmap::from_rgba(144, 144, stripes).unwrap();
        let mut avatars = vec![folder.join("stripes.png")];
        let png = cpui::ClipboardImage::from_bitmap(&stripes).unwrap().png().to_vec();
        std::fs::write(&avatars[0], png).unwrap();
        for _ in 0..7 {
            avatars.push(crate::core::art::make(&folder, 184, Default::default()).unwrap());
        }
        let mut app = sample();
        let library = store::ProfileLibrary { avatars, ..Default::default() };
        app.core.store().set_profile_library(&library).unwrap();
        app.page = Page::Library;
        app.accounts.open_profile().show_field(1);
        let mut window = Window::new(app, theme::themes().0);
        window.target = Offscreen::new(SIZE.0, SIZE.1, 2.0).unwrap();
        let black =
            |window: &Window| window.target.snapshot().pixels.iter().filter(|pixel| **pixel & 0xff_ffff == 0).count();
        for _ in 0..200 {
            window.settle();
            if black(&window) >= 72 * 144 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        window.shot("library-sharp");
        assert!(black(&window) >= 72 * 144, "竖线糊了:{}", black(&window));
        let thumbs = |window: &mut Window| window.app.accounts.open_profile().thumbs();
        assert_eq!(thumbs(&mut window), 8);
        // 离开页面就放掉,回来再读
        window.app.page = Page::Settings;
        window.settle();
        assert_eq!(thumbs(&mut window), 0);
        window.app.page = Page::Library;
        for _ in 0..200 {
            window.settle();
            if black(&window) >= 72 * 144 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(black(&window) >= 72 * 144, "回来没有重新读");
    }

    #[test]
    fn log_opens_over_the_page() {
        let mut app = ToolApp::new(Store::in_memory());
        app.page = Page::Settings;
        app.probing = true;
        app.handle(Event::ProbeFinished(Err("连接 Steam 超时".to_owned())));
        assert!(!app.probing);
        app.write(
            Level::Warn,
            "这是一条比较长的警告，用来看看在面板里换行之后的样子是不是还能读，一行放不下就折到下一行",
        );
        let mut window = Window::new(app, theme::themes().1);
        let closed = window.shot("settings-dark");
        window.click(SIZE.0 - 42.0, SIZE.1 - 42.0);
        assert!(closed != window.shot("log-dark"));
    }
}
