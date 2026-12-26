//! 界面骨架:左侧导航、右侧页面、底部日志。

use std::time::{Duration, Instant};

use cpui::{App, Appearance, IconName, Ui};

use crate::log::{Level, Log};
use crate::memory;
use crate::page::{self, PAGES, Page};
use crate::tasks::{Event, Tasks};

const APPEARANCES: [(Appearance, &str); 3] =
    [(Appearance::System, "跟随系统"), (Appearance::Light, "浅色"), (Appearance::Dark, "深色")];

const MEMORY_REFRESH: Duration = Duration::from_secs(2);

pub struct ToolApp {
    started: Instant,
    page: Page,
    appearance: Appearance,
    log: Log,
    log_open: bool,
    tasks: Tasks,
    probing: bool,
}

impl ToolApp {
    pub fn new() -> Self {
        let mut app = Self {
            started: Instant::now(),
            page: Page::Accounts,
            appearance: Appearance::System,
            log: Log::default(),
            log_open: true,
            tasks: Tasks::new(),
            probing: false,
        };
        app.write(Level::Info, format!("Steam 工具台 v{} 已启动", env!("CARGO_PKG_VERSION")));
        app
    }

    fn write(&mut self, level: Level, text: impl Into<String>) {
        self.log.push(self.started.elapsed().as_secs(), level, text);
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
                        self.write(Level::Info, text);
                    }
                    Err(error) => self.write(Level::Error, error),
                }
            }
        }
    }

    fn sidebar(&mut self, ui: &mut Ui<'_>) {
        ui.column().w(208).h_fill().p(8).gap(2).bg_surface().children(|ui| {
            ui.row().w_fill().px(8).py(10).children(|ui| {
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
        let entry = page::find(self.page);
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
            ui.text("用匿名身份连一次 Steam，不登录任何账号。结果写在下面的日志里。").muted();
            let button = ui.button("检测连接").icon(IconName::Globe).primary().loading(self.probing);
            if button.clicked() && !self.probing {
                let waker = ui.waker();
                match self.tasks.probe(waker) {
                    Ok(()) => {
                        self.probing = true;
                        self.write(Level::Info, "正在连接 Steam…");
                    }
                    Err(error) => self.write(Level::Error, error),
                }
            }
        });
    }

    fn log_pane(&mut self, ui: &mut Ui<'_>) {
        ui.separator();
        ui.row().w_fill().px(16).py(6).gap(8).children(|ui| {
            ui.text("运行日志").font_medium();
            ui.text(self.log.len()).muted();
            ui.spacer();
            if ui.button("清空").small().ghost().clicked() {
                self.log.clear();
            }
            if ui.button(if self.log_open { "收起" } else { "展开" }).small().ghost().clicked() {
                self.log_open = !self.log_open;
            }
        });
        if !self.log_open {
            return;
        }
        let danger = ui.theme().danger;
        ui.column().w_fill().h(132).px(16).pb(8).children(|ui| {
            // 最新的在最上面
            let count = self.log.len();
            ui.list(count).row_height(22).fill().show(|ui, i| {
                let Some(line) = self.log.get(count - 1 - i) else { return };
                ui.row().fill().gap(12).children(|ui| {
                    ui.text(format_args!("{:02}:{:02}:{:02}", line.at / 3600, line.at / 60 % 60, line.at % 60)).muted();
                    let text = ui.text(&line.text).truncate();
                    if line.level == Level::Error {
                        text.text_color(danger);
                    }
                });
            });
        });
    }
}

impl App for ToolApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        for event in self.tasks.drain() {
            self.handle(event);
        }
        ui.row().fill().children(|ui| {
            self.sidebar(ui);
            ui.vertical_separator();
            ui.column().fill().children(|ui| {
                self.content(ui);
                self.log_pane(ui);
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use cpui::{Context, Offscreen, Theme};

    use super::*;
    use crate::theme;

    const SIZE: (f32, f32) = (1180.0, 760.0);

    /// 画两帧(第二帧布局才稳定),返回像素。设了 STEAM_TOOLS_SHOTS 就把画面存成 BMP。
    fn render(app: &mut ToolApp, theme: Theme, name: &str) -> Vec<u32> {
        let mut target = Offscreen::new(SIZE.0, SIZE.1, 1.0).unwrap();
        let mut context = Context::new(theme);
        context.frame(&mut target, app);
        context.frame(&mut target, app);
        let shot = target.snapshot();
        if let Some(dir) = std::env::var_os("STEAM_TOOLS_SHOTS") {
            save_bmp(&Path::new(&dir).join(format!("{name}.bmp")), shot.width, shot.height, &shot.pixels);
        }
        shot.pixels.to_vec()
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
        let mut app = ToolApp::new();
        let (light, _) = theme::themes();
        let mut seen = Vec::new();
        for entry in &PAGES {
            app.page = entry.page;
            let pixels = render(&mut app, light, &format!("{:?}", entry.page));
            assert!(!seen.contains(&pixels), "{} 和前面的页面画面一样", entry.label);
            seen.push(pixels);
        }
    }

    #[test]
    fn errors_show_in_dark_theme() {
        let mut app = ToolApp::new();
        app.page = Page::Settings;
        app.probing = true;
        app.handle(Event::ProbeFinished(Err("连接 Steam 超时".to_owned())));
        assert!(!app.probing);
        let (_, dark) = theme::themes();
        render(&mut app, dark, "settings-dark");
    }
}
