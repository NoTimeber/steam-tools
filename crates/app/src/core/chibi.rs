//! 随机画 Q 版小人头像:大头特写,多数是白底。
//!
//! 图形全是自己画的,没有第三方素材。拼成 SVG 再转成点阵,画布是 512×512,
//! 左右对称的部分只写左边,另一半镜像。
//!
//! 五官在 [`face`],头发在 [`hair`],头饰和衣服在 [`wear`],这里负责搭配和上色方式。

mod face;
mod hair;
mod wear;

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{Options, Tree};

use super::art::Dice;
use face::{Extra, Eyes, Face, Mood, Mouth};
use hair::{Back, Bangs, Dye, Shine, Side};
use wear::{Clothes, Head, Pin};

/// 描边的颜色写在最外层,一张图用一种
const LINE: &str = "currentColor";
/// 描边:颜色、粗细(10 是标准)
const INKS: [&str; 5] = ["#2b2230", "#4a2c2a", "#26304f", "#5a2740", "#1d1d22"];
const PENS: [u32; 5] = [10, 10, 7, 8, 13];

/// 头发:本色、暗部、高光
const HAIR: [[&str; 3]; 18] = [
    ["#b9e6a8", "#8cc98a", "#e3f8d6"],
    ["#ffc4d3", "#ee96b0", "#ffe6ec"],
    ["#ffe2a0", "#f0bd68", "#fff4d4"],
    ["#e9e6f2", "#bdb7d2", "#ffffff"],
    ["#a9d8f5", "#74b2e0", "#dcf1ff"],
    ["#c9b3f2", "#9c82d6", "#e9deff"],
    ["#5a5068", "#3c3448", "#857a98"],
    ["#c98d62", "#a0673f", "#e8b88f"],
    ["#ff9f85", "#e0705a", "#ffd0c0"],
    ["#8fe0d2", "#5bbcae", "#d2f7f0"],
    ["#4c5678", "#333b58", "#7a86ac"],
    ["#7a5546", "#573a30", "#a67d6a"],
    ["#d9566a", "#ab3a50", "#f394a0"],
    ["#5d83c9", "#4163a4", "#96b4e8"],
    ["#e8cdb0", "#c9a583", "#faeadb"],
    ["#a8adb8", "#7f8594", "#d3d7e0"],
    ["#f08bc0", "#c9629a", "#ffc3e0"],
    ["#a7b56a", "#7f8d49", "#d2dc9f"],
];
const EYES: [&str; 9] =
    ["#4a90d9", "#e0a020", "#d9506a", "#3fa66a", "#8a5cd0", "#b0622e", "#2fa5a5", "#e0709f", "#6b7488"];
/// 衣服:本色、暗部、配饰
const CLOTHS: [[&str; 3]; 11] = [
    ["#ffffff", "#dfe3ee", "#7fb4e6"],
    ["#ff8fa3", "#e36a82", "#ffffff"],
    ["#7fb4e6", "#5b90c8", "#ffffff"],
    ["#ffd66b", "#e8b23f", "#ffffff"],
    ["#4b4a63", "#34334a", "#ff8fa3"],
    ["#a6dcb0", "#7dbd8c", "#ffffff"],
    ["#c7a8ee", "#a383d3", "#ffffff"],
    ["#f7ead3", "#dcc6a0", "#c96f4a"],
    ["#c94f5c", "#9c3646", "#ffe09a"],
    ["#5f8f86", "#44706a", "#ffe2b0"],
    ["#ffb27a", "#e58c50", "#ffffff"],
];
/// 皮肤:本色、刘海的影子、腮红
const SKINS: [[&str; 3]; 5] = [
    ["#fff0e6", "#f3c3b4", "#ff9fa8"],
    ["#fff6f1", "#ecc8cf", "#ffa9bb"],
    ["#ffe3cb", "#eab495", "#ff9484"],
    ["#edbf98", "#cf9670", "#e87f6c"],
    ["#bd8560", "#99643f", "#d8645a"],
];
/// 浅色底
const PALE: [&str; 6] = ["#ffeef2", "#eaf5ff", "#fff7dc", "#ebf8ee", "#f3edff", "#f1f1f4"];

/// 一组可以挑的部件,`ALL` 里不会漏。
macro_rules! parts {
    ($($(#[$note:meta])* enum $name:ident { $($part:ident),+ $(,)? })+) => {$(
        $(#[$note])*
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub(in crate::core::chibi) enum $name { $($part),+ }

        impl $name {
            // 嘴按表情挑,整张表只有测试用
            #[allow(dead_code)]
            pub(in crate::core::chibi) const ALL: &[Self] = &[$(Self::$part),+];
        }
    )+};
}
use parts;

parts! {
    /// 上色方式:Cel 一层暗部一层高光,Flat 只有平涂,Soft 头发从上到下渐变,
    /// Sketch 黑白线稿,只有眼睛和腮红有颜色
    enum Tone { Cel, Flat, Soft, Sketch }
    enum Ground { White, Plain, Dots, Disc }
}

/// 一个小人长什么样。
#[derive(Clone, Debug)]
struct Look {
    ink: &'static str,
    pen: u32,
    tone: Tone,
    ground: Ground,
    pale: &'static str,
    skin: [&'static str; 3],
    face: Face,
    hair: [&'static str; 3],
    dye: Dye,
    dyed: [&'static str; 3],
    shine: Shine,
    back: Back,
    side: Side,
    bangs: Bangs,
    ahoge: bool,
    /// 左右眼的颜色
    colors: [&'static str; 2],
    eyes: Eyes,
    mood: Mood,
    mouth: Mouth,
    extra: Extra,
    head: Head,
    pin: Pin,
    cloth: [&'static str; 3],
    clothes: Clothes,
    /// 放大多少,百分比
    zoom: u32,
    /// 歪头的角度
    tilt: i32,
    flip: bool,
}

fn one<T: Copy>(dice: &mut Dice, all: &[T]) -> T {
    all[dice.below(all.len())]
}

/// `odds` 次里有一次从 `all` 里挑,其余用 `usual`。
fn rarely<T: Copy>(dice: &mut Dice, odds: usize, all: &[T], usual: T) -> T {
    if dice.below(odds) == 0 { one(dice, all) } else { usual }
}

impl Look {
    fn pick(dice: &mut Dice) -> Self {
        // 线稿少一些
        let tone = if dice.below(10) == 0 { Tone::Sketch } else { one(dice, &Tone::ALL[..3]) };
        let mood = one(dice, Mood::ALL);
        let eye = one(dice, &EYES);
        let mut look = Self {
            ink: one(dice, &INKS),
            pen: one(dice, &PENS),
            tone,
            ground: rarely(dice, 5, Ground::ALL, Ground::White),
            pale: one(dice, &PALE),
            // 白皮肤多一些
            skin: SKINS[dice.below(SKINS.len()).min(dice.below(SKINS.len()))],
            face: one(dice, Face::ALL),
            hair: one(dice, &HAIR),
            dye: rarely(dice, 4, Dye::ALL, Dye::None),
            dyed: one(dice, &HAIR),
            shine: one(dice, Shine::ALL),
            back: one(dice, Back::ALL),
            side: one(dice, Side::ALL),
            bangs: one(dice, Bangs::ALL),
            ahoge: dice.below(4) == 0,
            colors: [eye, rarely(dice, 14, &EYES, eye)],
            eyes: one(dice, Eyes::ALL),
            mood,
            mouth: one(dice, mood.mouths()),
            extra: rarely(dice, 3, Extra::ALL, Extra::None),
            head: if dice.below(4) == 0 { Head::None } else { one(dice, Head::ALL) },
            pin: rarely(dice, 2, Pin::ALL, Pin::None),
            cloth: one(dice, &CLOTHS),
            clothes: one(dice, Clothes::ALL),
            zoom: 100 + dice.below(17) as u32,
            tilt: dice.below(23) as i32 - 11,
            flip: dice.below(2) == 0,
        };
        look.settle();
        look
    }

    /// 放不到一起的部件换掉一个。
    fn settle(&mut self) {
        let hooded = self.clothes == Clothes::Hood;
        if hooded && !self.back.fits_hood() {
            self.back = Back::Bob;
        }
        // 丸子头占了耳朵和帽子的位置
        if self.back == Back::Buns && !self.head.fits_buns() {
            self.head = Head::None;
        }
        if hooded || self.head.covers_crown() {
            self.ahoge = false;
        }
        if self.head.is_hat() {
            self.pin = Pin::None;
        }
        // 线稿:深色头发涂黑,浅色的留白
        if self.tone == Tone::Sketch {
            self.skin = ["#fffdfc", "#e6e2ea", "#ffb3bd"];
            self.cloth = ["#fdfdfe", "#dcdce4", "#fdfdfe"];
            self.hair = if HAIR[..10].contains(&self.hair) { ["#fdfdfe", "#d9d9e2", "#efeff4"] } else { HAIR[6] };
            self.dye = Dye::None;
        }
        if self.tone == Tone::Flat {
            self.shine = Shine::None;
        }
    }

    fn draw(&self) -> String {
        let bangs = hair::front(self.bangs, self.side);
        let blush = face::blush(self.mood, self.skin[2]);
        // 刘海落在脸上的影子
        let shadow = if self.tone == Tone::Flat {
            String::new()
        } else {
            clipped("face", self.face.path(), &moved(&plain(&bangs, self.skin[1]), 0, 10))
        };
        let parts = [
            hair::soft(self),
            hair::back(self),
            moved(&wear::clothes(self.clothes, self.cloth), 0, -8),
            shape(self.face.path(), self.skin[0]),
            both(&blush),
            shadow,
            face::eyes(self.mood, self.eyes, self.colors),
            face::mouth(self.mouth),
            face::extra(self.extra),
            if self.clothes == Clothes::Hood { wear::hood(self, &bangs) } else { self.top(&bangs) },
            face::sweat(self.mood, self.extra),
        ]
        .concat();
        let (tilt, flip) = (self.tilt, if self.flip { "-" } else { "" });
        let zoom = f64::from(self.zoom) / 100.0;
        // 粗细用 em 写,字号就是笔的粗细
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512" width="512" height="512" color="{ink}" font-size="{pen}"><rect width="512" height="512" fill="#fff"/>{ground}<g transform="translate(256 272) rotate({tilt}) scale({flip}{zoom} {zoom}) translate(-256 -235)">{parts}</g></svg>"##,
            ink = self.ink,
            pen = self.pen,
            ground = self.ground(),
        )
    }

    fn ground(&self) -> String {
        let all = "M0,0 H512 V512 H0z";
        match self.ground {
            Ground::White => String::new(),
            Ground::Plain => plain(all, self.pale),
            Ground::Disc => ellipse((256.0, 256.0), (236.0, 236.0), self.pale, 0),
            Ground::Dots => {
                let dots: String = (0..64)
                    .map(|at| {
                        let (x, y) = (f64::from(at % 8), f64::from(at / 8));
                        ellipse((x * 64.0 + 16.0 + y % 2.0 * 32.0, y * 64.0 + 32.0), (10.0, 10.0), "#fff", 0)
                    })
                    .collect();
                plain(all, self.pale) + &dots
            }
        }
    }

    /// 头发和头饰,盖在脸上面。
    fn top(&self, bangs: &str) -> String {
        [
            hair::fringe(self, bangs),
            if self.ahoge { shape("M250,66 Q236,18 286,10 Q268,28 272,66", self.hair[0]) } else { String::new() },
            wear::head(self.head, self.hair[0], self.cloth),
            wear::pin(self.pin),
        ]
        .concat()
    }
}

/// 描边的形状。
fn shape(path: &str, fill: &str) -> String {
    stroke(path, fill, LINE, 9)
}

/// 只有线。
fn line(path: &str, width: u32) -> String {
    stroke(path, "none", LINE, width)
}

/// 有描边的管子。
fn tube(path: &str, color: &str, width: u32) -> String {
    line(path, width) + &stroke(path, "none", color, width.saturating_sub(13).max(5))
}

fn stroke(path: &str, fill: &str, color: &str, width: u32) -> String {
    let width = f64::from(width) / 10.0;
    format!(
        r#"<path d="{path}" fill="{fill}" stroke="{color}" stroke-width="{width}em" stroke-linejoin="round" stroke-linecap="round"/>"#
    )
}

/// 没有描边的色块。
fn plain(path: &str, fill: &str) -> String {
    format!(r#"<path d="{path}" fill="{fill}"/>"#)
}

fn ellipse((x, y): (f64, f64), (rx, ry): (f64, f64), fill: &str, width: u32) -> String {
    let edge = if width > 0 {
        format!(r#" stroke="{LINE}" stroke-width="{}em""#, f64::from(width) / 10.0)
    } else {
        String::new()
    };
    format!(r#"<ellipse cx="{x}" cy="{y}" rx="{rx}" ry="{ry}" fill="{fill}"{edge}/>"#)
}

fn both(left: &str) -> String {
    format!(r#"{left}<g transform="matrix(-1 0 0 1 512 0)">{left}</g>"#)
}

fn moved(inner: &str, x: i32, y: i32) -> String {
    format!(r#"<g transform="translate({x} {y})">{inner}</g>"#)
}

/// 只画在 `path` 里面。
fn clipped(name: &str, path: &str, inner: &str) -> String {
    format!(r#"<clipPath id="{name}"><path d="{path}"/></clipPath><g clip-path="url(#{name})">{inner}</g>"#)
}

fn star(x: f64, y: f64, long: f64, short: f64) -> String {
    let mut path = String::new();
    for at in 0..10_u8 {
        let angle = std::f64::consts::PI * (f64::from(at) / 5.0 - 0.5);
        let reach = if at % 2 == 0 { long } else { short };
        let step = if at == 0 { 'M' } else { 'L' };
        path += &format!("{step}{:.1},{:.1}", x + reach * angle.cos(), y + reach * angle.sin());
    }
    path + "z"
}

fn flower(x: f64, y: f64, petal: &str) -> String {
    let petal = |at: u8| {
        let angle = f64::from(at) * std::f64::consts::TAU / 5.0;
        ellipse((x + 16.0 * angle.sin(), y - 16.0 * angle.cos()), (13.0, 13.0), petal, 6)
    };
    (0..5).map(petal).collect::<String>() + &ellipse((x, y), (11.0, 11.0), "#ffd24a", 0)
}

fn render(look: &Look, size: u32) -> Result<Vec<u8>, String> {
    let failed = || "头像没画成".to_owned();
    let tree = Tree::from_str(&look.draw(), &Options::default()).map_err(|_| failed())?;
    let mut picture = Pixmap::new(size, size).ok_or_else(failed)?;
    let scale = size as f32 / 512.0;
    resvg::render(&tree, Transform::from_scale(scale, scale), &mut picture.as_mut());
    // 底是不透明的,预乘和不预乘一样
    Ok(picture.take())
}

/// 画一张,返回 RGBA。
pub(super) fn paint(dice: &mut Dice, size: u32) -> Result<Vec<u8>, String> {
    render(&Look::pick(dice), size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn most_looks_are_on_white() {
        let mut white = 0;
        for seed in 0..600 {
            let look = Look::pick(&mut Dice(seed));
            let pixels = render(&look, 64).unwrap();
            assert_eq!(pixels.len(), 64 * 64 * 4);
            assert!(pixels.chunks(4).all(|pixel| pixel[3] == 255));
            let dark = pixels.chunks(4).filter(|pixel| pixel[..3].iter().all(|part| *part < 200)).count();
            assert!(dark > 64 * 64 / 30, "画面里要有人:{seed}");
            white += usize::from(look.ground == Ground::White);
        }
        assert!((450..560).contains(&white), "{white}");
    }

    /// 路径写错的部件会被悄悄跳过,所以每一种都要和别的画得不一样。
    #[test]
    fn every_part_shows() {
        let base = Look {
            ink: INKS[0],
            pen: 10,
            tone: Tone::Cel,
            ground: Ground::White,
            pale: PALE[0],
            skin: SKINS[0],
            face: Face::Round,
            hair: HAIR[0],
            dye: Dye::None,
            dyed: HAIR[1],
            shine: Shine::None,
            back: Back::Bob,
            side: Side::Full,
            bangs: Bangs::Back,
            ahoge: false,
            colors: [EYES[0]; 2],
            eyes: Eyes::Round,
            mood: Mood::Normal,
            mouth: Mouth::Flat,
            extra: Extra::None,
            head: Head::None,
            pin: Pin::None,
            cloth: CLOTHS[1],
            clothes: Clothes::Hoodie,
            zoom: 112,
            tilt: 0,
            flip: false,
        };
        macro_rules! check {
            ($($field:ident: $kind:ident),+) => {$(
                let mut seen = Vec::new();
                for part in $kind::ALL {
                    let mut look = Look { $field: *part, ..base.clone() };
                    look.settle();
                    let pixels = render(&look, 184).unwrap();
                    assert!(!seen.contains(&pixels), "{part:?} 没画出来");
                    seen.push(pixels);
                }
            )+};
        }
        check!(tone: Tone, ground: Ground, face: Face, dye: Dye, shine: Shine, back: Back, side: Side, bangs: Bangs);
        check!(eyes: Eyes, mouth: Mouth, extra: Extra, head: Head, pin: Pin, clothes: Clothes);
        // 平静和害羞只差腮红,也算不一样
        check!(mood: Mood);
    }
}
