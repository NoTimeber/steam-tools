//! 配色:锌灰 + 琥珀色,和网页版一致;浅色、深色默认跟随系统。

use cpui::{BaseColor, Color, Theme};

pub fn themes() -> (Theme, Theme) {
    let tune =
        |theme: Theme, accent| theme.with_base_color(BaseColor::Zinc).with_accent(Color::hex(accent)).with_radius(8);
    (tune(Theme::light(), 0xd97706), tune(Theme::dark(), 0xf59e0b))
}
