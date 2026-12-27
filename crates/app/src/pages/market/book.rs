//! 盘口:左边在售、右边求购,各档的价格和数量,标出我的价排在哪。

use cpui::{Align, Color, Rect, Sizing, Ui};
use steam::market::{Level, Quote, fees};

use super::price;
use crate::pages::pressable;

/// 收起时显示几档
const SHOWN: usize = 5;
const ROW: f32 = 22.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// 越便宜越靠前
    Sell,
    /// 越贵越靠前
    Buy,
}

/// 一个价排在哪。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// 第几档,从 1 起
    pub level: usize,
    /// 前面更好的有多少
    pub ahead: i64,
    /// 同价的有多少,都排在前面
    pub same: i64,
    /// 在知道的各档之后,`ahead` 只是至少
    pub beyond: bool,
}

pub fn position(levels: &[Level], side: Side, price: i64) -> Position {
    let mut ahead = 0;
    for (at, level) in levels.iter().enumerate() {
        let better = if side == Side::Sell { level.price < price } else { level.price > price };
        if !better {
            let same = if level.price == price { level.quantity } else { 0 };
            return Position { level: at + 1, ahead, same, beyond: false };
        }
        ahead += level.quantity;
    }
    Position { level: levels.len() + 1, ahead, same: 0, beyond: !levels.is_empty() }
}

pub fn position_text(levels: &[Level], side: Side, cents: i64, currency: i64) -> String {
    let at = position(levels, side, cents);
    let (action, unit, better, best) = match side {
        Side::Sell => ("上架", "件", "更便宜", "最低价"),
        Side::Buy => ("求购", "个", "更高的求购", "最高的求购"),
    };
    let same = if at.same > 0 { format!("，同价已有 {} {unit}排在前面", at.same) } else { String::new() };
    let start = format!("按 {} {action}：", price(cents, currency));
    if at.ahead == 0 && !at.beyond {
        return format!("{start}是{best}（排第 1 档）{same}");
    }
    let (least, after) = if at.beyond { ("至少", "之后") } else { ("", "") };
    format!("{start}前面{least}有 {} {unit}{better}（排第 {} 档{after}）{same}", at.ahead, at.level)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    /// 第几档,是不是我的价
    Level(usize, bool),
    /// 我的价插在这里
    Mine,
}

fn lines(levels: &[Level], side: Side, mine: Option<i64>, open: bool) -> Vec<Line> {
    let shown = if open { levels.len() } else { levels.len().min(SHOWN) };
    let place = mine.map(|price| position(levels, side, price));
    let inserted = place.filter(|place| place.same == 0).map(|place| place.level - 1);
    let mut lines = Vec::new();
    for at in 0..shown {
        if inserted == Some(at) {
            lines.push(Line::Mine);
        }
        lines.push(Line::Level(at, place.is_some_and(|place| place.same > 0 && place.level == at + 1)));
    }
    // 排在最后一档后面:全显示时才放得下
    if shown == levels.len() && inserted == Some(shown) {
        lines.push(Line::Mine);
    }
    lines
}

/// 画盘口时的选项。
pub struct Book<'q> {
    pub quote: &'q Quote,
    pub currency: i64,
    /// 我在哪边、出什么价
    pub side: Side,
    pub mine: Option<i64>,
}

impl Book<'_> {
    /// `open` 是两边有没有展开。返回点了哪一档的价(只有我这边能点)。
    pub fn show(&self, ui: &mut Ui<'_>, open: &mut [bool; 2]) -> Option<i64> {
        let mut picked = None;
        let [sell_open, buy_open] = open;
        ui.row().w_fill().gap(16).items_start().children(|ui| {
            for (side, open) in [(Side::Sell, sell_open), (Side::Buy, buy_open)] {
                ui.column().w_fill().gap(2).children(|ui| {
                    picked = self.half(ui, side, open).or(picked);
                });
            }
        });
        picked
    }

    fn half(&self, ui: &mut Ui<'_>, side: Side, open: &mut bool) -> Option<i64> {
        let theme = ui.theme();
        let (title, total, levels, color) = match side {
            Side::Sell => ("出售", self.quote.sell_total, &self.quote.sells, theme.danger),
            Side::Buy => ("求购", self.quote.buy_total, &self.quote.buys, theme.success),
        };
        // 出售时要看到手多少
        let receive = side == Side::Sell && self.side == Side::Sell;
        let mine = self.mine.filter(|_| side == self.side);
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(title).font_semibold();
            let total = total.map_or("-".to_owned(), |total| total.to_string());
            ui.text(format_args!("共 {total} {}", if side == Side::Sell { "件在售" } else { "个求购" }))
                .text_sm()
                .muted();
        });
        if levels.is_empty() {
            ui.text(format_args!("暂无{title}盘口")).text_sm().muted();
            return None;
        }
        cells(ui, None, color, |ui| {
            for (label, align) in
                [("价格", Align::Start), ("到手", Align::Start), ("数量", Align::End), ("累计", Align::End)]
            {
                if label != "到手" || receive {
                    ui.text(label).text_sm().muted().text_align(align).w_fill();
                }
            }
        });
        let most = levels.iter().take(if *open { usize::MAX } else { SHOWN }).map(|level| level.quantity).max();
        let get = |cents| fees::receive_from(cents).map_or("—".to_owned(), |cents| price(cents, self.currency));
        let mut picked = None;
        for (at, line) in lines(levels, side, mine, *open).into_iter().enumerate() {
            let Line::Level(level, hit) = line else {
                let cents = mine.unwrap_or(0);
                cells(ui, None, color, |ui| {
                    ui.text(price(cents, self.currency)).text_sm().text_color(theme.accent).w_fill();
                    if receive {
                        ui.text(get(cents)).text_sm().text_color(theme.accent).w_fill();
                    }
                    ui.text("← 我的价").text_sm().text_color(theme.accent).text_align(Align::End).w_fill();
                    ui.text("").text_sm().w_fill();
                });
                continue;
            };
            let level = &levels[level];
            let share = (level.quantity as f32 / most.unwrap_or(1).max(1) as f32).clamp(0.02, 1.0);
            ui.key((title, at), |ui| {
                cells(ui, Some(share), color, |ui| {
                    ui.row().w_fill().children(|ui| {
                        let text =
                            format!("{}{}", price(level.price, self.currency), if hit { " ← 我的价" } else { "" });
                        let color = if hit || side == self.side { theme.accent } else { theme.foreground };
                        if side == self.side {
                            let tip = format!("按 {} 填价", price(level.price, self.currency));
                            let press = pressable(ui, tip, |ui| {
                                ui.text(text).text_sm().text_color(color);
                            });
                            if press.clicked() {
                                picked = Some(level.price);
                            }
                        } else {
                            ui.text(text).text_sm();
                        }
                    });
                    if receive {
                        ui.text(get(level.price)).text_sm().muted().w_fill();
                    }
                    ui.text(level.quantity).text_sm().text_align(Align::End).w_fill();
                    ui.text(level.total).text_sm().muted().text_align(Align::End).w_fill();
                });
            });
        }
        if levels.len() > SHOWN {
            let label = if *open { "收起".to_owned() } else { format!("展开全部（{} 档）", levels.len()) };
            if ui.button(label).link().small().clicked() {
                *open = !*open;
            }
        }
        if let Some(cents) = mine {
            ui.text(position_text(levels, side, cents, self.currency)).text_sm().text_color(theme.accent);
        }
        picked
    }
}

/// 一行,底下垫一条深度条。
fn cells(ui: &mut Ui<'_>, share: Option<f32>, color: Color, content: impl FnOnce(&mut Ui<'_>)) {
    ui.stack().w_fill().h(ROW).children(|ui| {
        if let Some(share) = share {
            ui.canvas(Sizing::FILL, ROW).pointer_events_none().paint(|p| {
                let width = p.size().0;
                p.rounded(Rect::new(0.0, 1.0, width * share, ROW - 2.0), 3.0, color.alpha(0.14));
            });
        }
        ui.row().w_fill().h(ROW).px(4).gap(6).items_center().children(content);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sells() -> Vec<Level> {
        let mut total = 0;
        [(268, 3), (270, 2), (275, 10), (280, 1), (290, 1), (300, 5)]
            .map(|(price, quantity)| {
                total += quantity;
                Level { price, quantity, total }
            })
            .to_vec()
    }

    #[test]
    fn position_counts_the_better_ones() {
        let at = |price| {
            let at = position(&sells(), Side::Sell, price);
            (at.level, at.ahead, at.same, at.beyond)
        };
        assert_eq!(at(260), (1, 0, 0, false));
        assert_eq!(at(268), (1, 0, 3, false));
        assert_eq!(at(272), (3, 5, 0, false));
        assert_eq!(at(999), (7, 22, 0, true));
        assert_eq!(position(&[], Side::Sell, 5), Position { level: 1, ahead: 0, same: 0, beyond: false });
        let buys = [Level { price: 261, quantity: 10, total: 10 }, Level { price: 250, quantity: 30, total: 40 }];
        assert_eq!(position(&buys, Side::Buy, 255).ahead, 10);
        assert_eq!(position(&buys, Side::Buy, 262).level, 1);
    }

    #[test]
    fn position_is_spoken() {
        let say = |price| position_text(&sells(), Side::Sell, price, 23);
        assert_eq!(say(267), "按 ¥2.67 上架：是最低价（排第 1 档）");
        assert_eq!(say(270), "按 ¥2.70 上架：前面有 3 件更便宜（排第 2 档），同价已有 2 件排在前面");
        assert_eq!(say(400), "按 ¥4.00 上架：前面至少有 22 件更便宜（排第 7 档之后）");
        let buys = [Level { price: 261, quantity: 10, total: 10 }];
        assert_eq!(position_text(&buys, Side::Buy, 262, 1), "按 $2.62 求购：是最高的求购（排第 1 档）");
        assert_eq!(
            position_text(&buys, Side::Buy, 250, 1),
            "按 $2.50 求购：前面至少有 10 个更高的求购（排第 2 档之后）"
        );
    }

    #[test]
    fn my_price_has_its_place() {
        let show = |mine, open| lines(&sells(), Side::Sell, Some(mine), open);
        assert_eq!(show(272, false)[2], Line::Mine);
        assert_eq!(show(272, false).len(), SHOWN + 1);
        assert_eq!(show(270, false)[1], Line::Level(1, true));
        assert_eq!(show(999, false).len(), SHOWN, "收起时放不下就不放");
        assert_eq!(show(999, true).last(), Some(&Line::Mine));
        assert!(!lines(&sells(), Side::Sell, None, true).contains(&Line::Mine));
    }
}
