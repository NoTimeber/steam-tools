//! 运行日志:只在内存里留最近的若干条。右下角的圆按钮收着,点开看。

use std::collections::VecDeque;

use chrono::{DateTime, Local};
use cpui::{IconName, Key, Place, Rect, ToastPosition, Ui};

const CAPACITY: usize = 500;
const LAUNCHER: f32 = 44.0;
const MARGIN: f32 = 20.0;
const PANEL: (f32, f32) = (440.0, 520.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Success,
    Warn,
    Error,
}

pub struct Line {
    pub at: DateTime<Local>,
    pub level: Level,
    pub text: String,
}

#[derive(Default)]
pub struct Log {
    lines: VecDeque<Line>,
    open: bool,
    unread: usize,
    /// 没看过的里面有没有错误
    unread_error: bool,
}

impl Log {
    pub fn push(&mut self, level: Level, text: impl Into<String>) {
        if self.lines.len() == CAPACITY {
            self.lines.pop_front();
        }
        self.lines.push_back(Line { at: Local::now(), level, text: text.into() });
        if !self.open {
            self.unread += 1;
            self.unread_error |= level == Level::Error;
        }
    }

    /// 说这个账号的那些(以「账号名：」开头),从新到旧,去掉开头的账号名。
    pub fn about<'l>(&'l self, name: &'l str) -> impl Iterator<Item = (&'l Line, &'l str)> {
        self.lines.iter().rev().filter_map(move |line| Some((line, line.text.strip_prefix(name)?.strip_prefix('：')?)))
    }

    fn clear(&mut self) {
        self.lines.clear();
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
        self.unread = 0;
        self.unread_error = false;
    }

    /// 画右下角的按钮和面板,盖在页面上面
    pub fn show(&mut self, ui: &mut Ui<'_>) {
        ui.set_toast_position(ToastPosition::TopCenter);
        let (width, height) = ui.window_size();
        let shown = ui.animate("log-panel", if self.open { 1.0 } else { 0.0 });
        if shown > 0.0 {
            let size = (PANEL.0.min(width - 2.0 * MARGIN), PANEL.1.min(height - 120.0));
            let at = Place::At(width - MARGIN - size.0, height - MARGIN - LAUNCHER - 12.0 - size.1);
            self.panel(ui, at, size, shown);
        }
        self.launcher(ui, Rect::new(width - MARGIN - LAUNCHER, height - MARGIN - LAUNCHER, LAUNCHER, LAUNCHER));
        if self.open && ui.key_pressed(Key::Escape) {
            self.toggle();
        }
    }

    fn launcher(&mut self, ui: &mut Ui<'_>, rect: Rect) {
        let theme = ui.theme();
        let alarm = self.unread_error;
        let open = self.open;
        let button = ui.overlay(Place::At(rect.x, rect.y)).rounded_full().shadow_lg().children(|ui| {
            ui.canvas(LAUNCHER, LAUNCHER).focusable().rounded(LAUNCHER / 2.0).aria_label("实时运行日志").paint(|p| {
                let hovered = p.response().hovered();
                let (fill, ink, line) = match (open, alarm) {
                    (true, _) => (theme.accent, theme.accent_foreground, theme.accent),
                    (false, true) => (theme.surface, theme.danger, theme.danger),
                    (false, false) => (theme.surface, theme.foreground, theme.border_strong),
                };
                let fill = if hovered && !open { theme.muted } else { fill };
                p.rounded(Rect::new(0.0, 0.0, LAUNCHER, LAUNCHER), LAUNCHER / 2.0, line);
                p.rounded(Rect::new(1.0, 1.0, LAUNCHER - 2.0, LAUNCHER - 2.0), LAUNCHER / 2.0 - 1.0, fill);
                let icon = if open { IconName::Close } else { IconName::Terminal };
                p.icon(icon, Rect::new(12.0, 12.0, 20.0, 20.0), ink);
            })
        });
        if !open {
            ui.tooltip(&button, "实时运行日志");
        }
        if button.clicked() {
            self.toggle();
        }
        if self.unread > 0 {
            let text = if self.unread > 99 { "99+".to_owned() } else { self.unread.to_string() };
            let (bg, ink) =
                if alarm { (theme.danger, theme.danger_foreground) } else { (theme.accent, theme.accent_foreground) };
            ui.overlay(Place::At(rect.x + 26.0, rect.y - 5.0))
                .min_w(20)
                .h(20)
                .px(5)
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(bg)
                .children(|ui| {
                    ui.text(text).text_size(11).font_semibold().text_color(ink);
                });
        }
    }

    fn panel(&mut self, ui: &mut Ui<'_>, at: Place, (width, height): (f32, f32), shown: f32) {
        ui.overlay(at).w(width).h(height).bg_surface().bordered().rounded(12).shadow_lg().opacity(shown).children(
            |ui| {
                ui.row().w_fill().px(14).py(8).gap(4).items_center().children(|ui| {
                    ui.text("实时运行日志").font_semibold();
                    ui.spacer();
                    if ui.button("清空").small().ghost().clicked() {
                        self.clear();
                    }
                    if ui.button("收起").icon(IconName::Close).icon_only().small().ghost().tooltip("收起").clicked()
                    {
                        self.toggle();
                    }
                });
                ui.separator();
                if self.lines.is_empty() {
                    ui.column().fill().items_center().justify_center().children(|ui| {
                        ui.text("还没有日志").muted();
                    });
                    return;
                }
                let theme = ui.theme();
                let area = ui.scroll().fill().px(14).py(10).gap(4).stick_to_end().children_with_response(|ui| {
                    for line in &self.lines {
                        let color = match line.level {
                            Level::Info => theme.foreground,
                            Level::Success => theme.success,
                            Level::Warn => theme.warning,
                            Level::Error => theme.danger,
                        };
                        ui.text(format_args!("[{}] {}", line.at.format("%H:%M:%S"), line.text))
                            .text_size(12)
                            .mono()
                            .text_color(color);
                    }
                });
                let area = area.1;
                if !ui.is_scrolled_to_end(&area) {
                    let rect = area.rect();
                    let latest = ui
                        .overlay(Place::At(rect.x + rect.w / 2.0 - 48.0, rect.y + rect.h - 40.0))
                        .rounded_md()
                        .shadow_md()
                        .children(|ui| ui.button("最新日志").icon(IconName::ArrowDown).small().clicked());
                    if latest {
                        ui.scroll_to_end(&area);
                    }
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_recent_lines() {
        let mut log = Log::default();
        for i in 0..CAPACITY + 3 {
            log.push(Level::Info, i.to_string());
        }
        assert_eq!(log.lines.len(), CAPACITY);
        assert_eq!(log.lines[0].text, "3");
    }

    #[test]
    fn finds_lines_about_one_account() {
        let mut log = Log::default();
        for text in ["user1：登录成功", "user12：登录成功", "启动", "user1：已登出"] {
            log.push(Level::Info, text);
        }
        let texts: Vec<&str> = log.about("user1").map(|(_, text)| text).collect();
        assert_eq!(texts, ["已登出", "登录成功"]);
    }

    #[test]
    fn unread_counts_only_while_closed() {
        let mut log = Log::default();
        log.push(Level::Info, "a");
        log.push(Level::Error, "b");
        assert_eq!((log.unread, log.unread_error), (2, true));
        log.toggle();
        log.push(Level::Error, "c");
        assert_eq!((log.unread, log.unread_error), (0, false));
        log.toggle();
        assert_eq!(log.unread, 0);
    }
}
