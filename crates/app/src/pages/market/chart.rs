//! 价格走势:上面价格线,下面成交量柱子,放上去看那个时段。

use std::collections::BTreeMap;

use chrono::{DateTime, Local, Utc};
use cpui::{Color, Font, LineCap, LineJoin, Path, Rect, Sizing, StrokeStyle, Ui};
use steam::market::Point;

use super::price;
use super::quotes::Quotes;
use crate::core::market::Topic;
use crate::pages::Cx;

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

const LEFT: f32 = 56.0;
const RIGHT: f32 = 10.0;
const TOP: f32 = 8.0;
const PRICE_H: f32 = 150.0;
/// 成交量那块的顶和底
const VOLUME_TOP: f32 = TOP + PRICE_H + 22.0;
const VOLUME_H: f32 = 60.0;
const BOTTOM: f32 = VOLUME_TOP + VOLUME_H;
const HEIGHT: f32 = BOTTOM + 22.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Range {
    Day,
    #[default]
    Week,
    Month,
    Quarter,
    Year,
    All,
}

const RANGES: [(Range, &str); 6] = [
    (Range::Day, "24小时"),
    (Range::Week, "7天"),
    (Range::Month, "30天"),
    (Range::Quarter, "3个月"),
    (Range::Year, "1年"),
    (Range::All, "全部"),
];

impl Range {
    fn label(self) -> &'static str {
        RANGES.iter().find(|(range, _)| *range == self).map_or("", |(_, label)| label)
    }

    fn length(self) -> Option<i64> {
        Some(match self {
            Self::Day => DAY,
            Self::Week => 7 * DAY,
            Self::Month => 30 * DAY,
            Self::Quarter => 90 * DAY,
            Self::Year => 365 * DAY,
            Self::All => return None,
        })
    }

    /// 多久合成一个点;Steam 一个月前的数据本来就只有按天的
    fn bucket(self) -> i64 {
        match self {
            Self::Day | Self::Week => HOUR,
            Self::Month => 6 * HOUR,
            _ => DAY,
        }
    }
}

/// 取一段时间的点,合并成一格一个(按 UTC 对齐);价格按成交量加权。
fn gather(points: &[Point], range: Range, now: i64) -> Vec<Point> {
    let from = range.length().map_or(i64::MIN, |length| now - length);
    let bucket = range.bucket();
    // (金额, 件数, 价格和, 个数)
    let mut buckets: BTreeMap<i64, (i64, i64, i64, i64)> = BTreeMap::new();
    for point in points.iter().filter(|point| point.time >= from) {
        let sums = buckets.entry(point.time.div_euclid(bucket) * bucket).or_default();
        sums.0 += point.price * point.volume;
        sums.1 += point.volume;
        sums.2 += point.price;
        sums.3 += 1;
    }
    let average = |sum: i64, count: i64| (sum as f64 / count as f64).round() as i64;
    let merged = buckets.into_iter().map(|(time, (paid, volume, prices, count))| Point {
        time,
        price: if volume > 0 { average(paid, volume) } else { average(prices, count) },
        volume,
    });
    merged.collect()
}

#[derive(Debug, PartialEq)]
struct Summary {
    latest: i64,
    change: i64,
    percent: f64,
    high: i64,
    low: i64,
    volume: i64,
    daily: f64,
}

fn summarize(points: &[Point], range: Range, now: i64) -> Option<Summary> {
    let (first, last) = (points.first()?, points.last()?);
    let prices = points.iter().map(|point| point.price);
    let volume = points.iter().map(|point| point.volume).sum();
    let days = range.length().unwrap_or(now - first.time) as f64 / DAY as f64;
    Some(Summary {
        latest: last.price,
        change: last.price - first.price,
        percent: (last.price - first.price) as f64 / first.price as f64 * 100.0,
        high: prices.clone().max()?,
        low: prices.min()?,
        volume,
        daily: volume as f64 / days.max(1.0),
    })
}

/// 好看的刻度:步长是 1、2、5 的倍数,盖住 `min` 到 `max`。
fn ticks(mut min: f64, mut max: f64, count: usize) -> Vec<f64> {
    if min == max {
        let pad = (min.abs() * 0.1).max(1.0);
        (min, max) = (min - pad, max + pad);
    }
    let raw = (max - min) / count as f64;
    let power = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 5.0].into_iter().find(|step| raw <= step * power).unwrap_or(10.0) * power;
    // 价格和件数都是整数,刻度不用更细
    let step = step.max(1.0);
    let (first, last) = ((min / step).floor() as i64, (max / step).ceil() as i64);
    (first..=last).map(|at| at as f64 * step).collect()
}

fn local(time: i64) -> DateTime<Local> {
    DateTime::from_timestamp(time, 0).unwrap_or_default().with_timezone(&Local)
}

/// 横轴的短标签。
fn axis_label(time: i64, bucket: i64, span: i64) -> String {
    let format = match (bucket < DAY, span) {
        (true, ..=DAY) => "%H:00",
        (false, span) if span > 400 * DAY => "%Y-%m",
        _ => "%m-%d",
    };
    local(time).format(format).to_string()
}

/// 用 `name` 这个账号查;`mine` 是我的价。
pub fn show(
    ui: &mut Ui<'_>,
    cx: &mut Cx<'_>,
    quotes: &mut Quotes,
    range: &mut Range,
    (name, topic): (&str, &Topic),
    mine: Option<i64>,
) {
    quotes.want_prices(cx, name, topic, false);
    let Some(entry) = quotes.prices(topic) else { return };
    let (loading, error, all) = (entry.loading, entry.error.clone(), entry.value.clone());
    let mut again = false;
    ui.flow().w_fill().gap(6).items_center().children(|ui| {
        ui.segmented(range).small().aria_label("走势范围").children(|ranges| {
            for (range, label) in RANGES {
                ranges.item(range, label);
            }
        });
        again = ui.button("刷新").small().ghost().loading(loading).clicked();
    });
    if again {
        quotes.want_prices(cx, name, topic, true);
    }
    if !error.is_empty() {
        ui.alert(format_args!("价格走势没读到：{error}")).danger();
    }
    let Some(all) = all else {
        if loading {
            ui.row().h(40).gap(8).items_center().children(|ui| {
                ui.spinner();
                ui.text("正在读取价格走势…").text_sm().muted();
            });
        }
        return;
    };
    let now = Utc::now().timestamp();
    let points = gather(&all, *range, now);
    let Some(summary) = summarize(&points, *range, now) else {
        ui.text(format_args!("{}内没有成交记录", range.label())).text_sm().muted();
        return;
    };
    let money = |cents| price(cents, topic.currency);
    ui.flow().w_fill().gap(12).children(|ui| {
        let sign = if summary.change > 0 { "+" } else { "" };
        let daily = if summary.daily >= 10.0 { 0 } else { 1 };
        for (label, value) in [
            ("最新成交价", money(summary.latest)),
            ("区间涨跌", format!("{sign}{:.2}（{sign}{:.1}%）", summary.change as f64 / 100.0, summary.percent)),
            ("最高 / 最低", format!("{} / {}", money(summary.high), money(summary.low))),
            ("总售出", summary.volume.to_string()),
            ("日均售出", format!("{:.daily$}", summary.daily)),
        ] {
            ui.row().gap(4).children(|ui| {
                ui.text(label).text_sm().muted();
                ui.text(value).text_sm().font_semibold();
            });
        }
    });
    plot(ui, &points, range.bucket(), mine, topic.currency);
    ui.text("成交价是每个时段的中位价，数据来自 Steam，5 分钟内不重复查。").text_sm().muted();
}

fn plot(ui: &mut Ui<'_>, points: &[Point], bucket: i64, mine: Option<i64>, currency: i64) {
    let pointer = ui.pointer();
    ui.canvas(Sizing::FILL, HEIGHT).track_pointer().paint(|p| {
        let theme = *p.theme();
        let width = p.size().0;
        let plot_w = width - LEFT - RIGHT;
        if plot_w < 40.0 {
            return;
        }
        let (muted, grid) = (theme.muted_foreground, theme.border.alpha(0.7));
        let font = Font::ui(11.0);
        let (first, last) = (points[0].time, points[points.len() - 1].time);
        // 柱子要占一格宽,两头各留半格
        let span = (last - first + bucket) as f32;
        let x = |time: i64| LEFT + (time - first) as f32 / span * plot_w + bucket as f32 / span * plot_w / 2.0;

        let prices = points.iter().map(|point| point.price);
        let marks = ticks(prices.clone().min().unwrap_or(0) as f64, prices.max().unwrap_or(0) as f64, 4);
        let (low, high) = (marks[0], marks[marks.len() - 1]);
        let price_y = |cents: f64| TOP + PRICE_H - ((cents - low) / (high - low)) as f32 * PRICE_H;
        let most = points.iter().map(|point| point.volume).max().unwrap_or(0).max(1);
        let volumes = ticks(0.0, most as f64, 2);
        let full = volumes[volumes.len() - 1];
        let volume_y = |volume: f64| BOTTOM - (volume / full) as f32 * VOLUME_H;

        let mut scale = |y: f32, text: String| {
            p.line((LEFT, y), (width - RIGHT, y), 1.0, grid);
            let at = LEFT - 6.0 - p.measure(font, &text);
            p.text(font, (at, y - 7.0), text, muted);
        };
        marks.iter().for_each(|mark| scale(price_y(*mark), format!("{:.2}", mark / 100.0)));
        volumes.iter().for_each(|mark| scale(volume_y(*mark), format!("{mark:.0}")));
        p.text(font, (LEFT, VOLUME_TOP - 16.0), "售出数量", muted);

        // 横轴的标签隔开放,不重叠
        let labels = ((plot_w / 90.0) as usize).clamp(2, 8);
        let mut free = LEFT;
        for at in 0..labels {
            let point = &points[at * (points.len() - 1) / (labels - 1)];
            let text = axis_label(point.time, bucket, last - first);
            let size = p.measure(font, &text);
            let left = (x(point.time) - size / 2.0).clamp(LEFT, width - size);
            if left >= free {
                p.text(font, (left, BOTTOM + 5.0), text, muted);
                free = left + size + 8.0;
            }
        }

        let bar = (bucket as f32 / span * plot_w * 0.8).clamp(1.0, 24.0);
        for point in points.iter().filter(|point| point.volume > 0) {
            let y = volume_y(point.volume as f64).min(BOTTOM - 1.0);
            p.rect(Rect::new(x(point.time) - bar / 2.0, y, bar, BOTTOM - y), theme.accent.alpha(0.45));
        }
        let mut line = Path::new();
        let mut before = None;
        for point in points {
            let (at, y) = (x(point.time), price_y(point.price as f64));
            // 隔太久没有成交就断开
            if before.is_some_and(|time| point.time - time <= 3 * bucket) {
                line.line_to(at, y);
            } else {
                line.move_to(at, y);
                line.line_to(at + 0.5, y);
            }
            before = Some(point.time);
        }
        p.stroke_path(&line, StrokeStyle::new(2.0).cap(LineCap::Round).join(LineJoin::Round), theme.accent);

        if let Some(cents) = mine.filter(|cents| (low..=high).contains(&(*cents as f64))) {
            let y = price_y(cents as f64);
            let mut mark = Path::new();
            mark.move_to(LEFT, y).line_to(width - RIGHT, y);
            p.stroke_path(&mark, StrokeStyle::new(1.0).dash(&[4.0, 3.0], 0.0), theme.success);
            let text = format!("我的价 {}", price(cents, currency));
            let left = width - RIGHT - p.measure(font, &text);
            p.text(font, (left, y - 15.0), text, theme.success);
        }

        let response = p.response();
        let Some((pointer, _)) = pointer.filter(|_| response.hovered()) else { return };
        let pointer = pointer - response.rect().x;
        let near = points.iter().min_by(|a, b| (x(a.time) - pointer).abs().total_cmp(&(x(b.time) - pointer).abs()));
        let Some(point) = near else { return };
        let (at, y) = (x(point.time), price_y(point.price as f64));
        p.line((at, TOP), (at, BOTTOM), 1.0, muted);
        p.rounded(Rect::new(at - 4.0, y - 4.0, 8.0, 8.0), 4.0, theme.accent);
        let when = local(point.time);
        let texts = [
            match bucket {
                DAY => when.format("%Y-%m-%d").to_string(),
                HOUR => when.format("%m-%d %H:00").to_string(),
                _ => when.format("%m-%d %H:00 起 6 小时").to_string(),
            },
            format!("成交价 {}", price(point.price, currency)),
            format!("售出 {}", point.volume),
        ];
        let size = texts.iter().map(|text| p.measure(font, text)).fold(0.0, f32::max) + 16.0;
        let left = if at + 12.0 + size > width { at - 12.0 - size } else { at + 12.0 };
        tip(p, Rect::new(left, TOP + 6.0, size, 58.0), &texts, font, (theme.surface, theme.border, theme.foreground));
    });
}

fn tip(
    p: &mut cpui::Painter<'_>,
    rect: Rect,
    texts: &[String],
    font: Font,
    (fill, border, color): (Color, Color, Color),
) {
    p.rounded(rect, 6.0, border);
    p.rounded(rect.inset(1.0, 1.0), 5.0, fill);
    for (at, text) in texts.iter().enumerate() {
        p.text(font, (rect.x + 8.0, rect.y + 7.0 + at as f32 * 16.0), text, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(time: i64, price: i64, volume: i64) -> Point {
        Point { time, price, volume }
    }

    #[test]
    fn points_merge_by_volume() {
        let now = 100 * DAY;
        let points = [
            point(now - 40 * DAY, 50, 1),
            point(now - 6 * HOUR, 100, 1),
            point(now - 5 * HOUR, 200, 3),
            point(now, 300, 0),
        ];
        assert_eq!(gather(&points, Range::Month, now), [point(now - 6 * HOUR, 175, 4), point(now, 300, 0)]);
        assert_eq!(gather(&points, Range::Week, now).len(), 3);
        assert_eq!(gather(&points, Range::All, now).len(), 3);
        assert!(gather(&points, Range::Day, now + 9 * DAY).is_empty());
    }

    #[test]
    fn summary_of_a_range() {
        let points = [point(0, 200, 10), point(DAY, 150, 20), point(2 * DAY, 250, 40)];
        let summary = summarize(&points, Range::Week, 2 * DAY).unwrap();
        assert_eq!((summary.latest, summary.change, summary.high, summary.low), (250, 50, 250, 150));
        assert_eq!((summary.percent, summary.volume, summary.daily), (25.0, 70, 10.0));
        assert_eq!(summarize(&points, Range::All, 2 * DAY).unwrap().daily, 35.0);
        assert_eq!(summarize(&[], Range::Week, 0), None);
    }

    #[test]
    fn ticks_are_round_and_cover() {
        assert_eq!(ticks(112.0, 287.0, 4), [100.0, 150.0, 200.0, 250.0, 300.0]);
        assert_eq!(ticks(0.0, 1.0, 2), [0.0, 1.0]);
        let same = ticks(200.0, 200.0, 4);
        assert!(same[0] < 200.0 && same[same.len() - 1] > 200.0);
        assert_eq!(ticks(3.0, 4.0, 4), [3.0, 4.0]);
    }
}
