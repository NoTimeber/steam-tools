//! Steam 工具台桌面版入口。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod log;
mod memory;
mod page;
mod tasks;
mod theme;

use cpui::Options;

fn main() -> Result<(), cpui::Error> {
    let (light, dark) = theme::themes();
    let options = Options::new("Steam 工具台").size(1180, 760).min_size(860, 560).centered().themes(light, dark);
    cpui::run(options, app::ToolApp::new())
}
