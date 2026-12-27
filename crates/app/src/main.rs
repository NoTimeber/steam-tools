//! Steam 工具台桌面版入口。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod core;
mod log;
mod logo;
mod memory;
mod money;
mod pages;
mod shell;
mod theme;

use cpui::{Bitmap, Options};

fn main() -> Result<(), cpui::Error> {
    let (light, dark) = theme::themes();
    let options = Options::new("Steam 工具台").size(1180, 760).min_size(860, 560).centered().themes(light, dark);
    let options = match Bitmap::from_rgba(128, 128, logo::rasterize(128)) {
        Some(icon) => options.icon(icon),
        None => options,
    };
    let mut app = app::ToolApp::new(store::Store::open(&core::home()));
    app.restore();
    cpui::run(options, app)
}
