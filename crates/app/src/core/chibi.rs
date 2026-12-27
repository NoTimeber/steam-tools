//! 随机画 Q 版小人头像:白底,大头特写。
//!
//! 图形全是自己画的,没有第三方素材。拼成 SVG 再转成点阵,画布是 512×512,
//! 左右对称的部分只写左边,另一半镜像。

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{Options, Tree};

use super::art::Dice;

/// 描边
const LINE: &str = "#2b2230";
/// 头发:本色、暗部、高光
const HAIR: [[&str; 3]; 10] = [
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
];
const EYES: [&str; 7] = ["#4a90d9", "#e0a020", "#d9506a", "#3fa66a", "#8a5cd0", "#b0622e", "#2fa5a5"];
/// 衣服:本色、暗部、配饰
const CLOTHS: [[&str; 3]; 7] = [
    ["#ffffff", "#dfe3ee", "#7fb4e6"],
    ["#ff8fa3", "#e36a82", "#ffffff"],
    ["#7fb4e6", "#5b90c8", "#ffffff"],
    ["#ffd66b", "#e8b23f", "#ffffff"],
    ["#4b4a63", "#34334a", "#ff8fa3"],
    ["#a6dcb0", "#7dbd8c", "#ffffff"],
    ["#c7a8ee", "#a383d3", "#ffffff"],
];
const FACE: &str = "M122,238 C118,120 394,120 390,238 C394,318 336,366 256,368 C176,366 118,318 122,238z";
/// 头发后片的上半圈
const CROWN: &str = "M92,262 C70,110 160,58 256,58 C352,58 442,110 420,262";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mood {
    Laugh,
    Cry,
    Deadpan,
    Happy,
    Star,
    Shock,
    Sleepy,
    Angry,
    Dizzy,
    Wink,
    Normal,
    Smug,
    Drool,
    Shy,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Back {
    Bob,
    Long,
    Twin,
    Buns,
    Short,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ears {
    None,
    Cat,
    Bunny,
    Bear,
    Fox,
    Horn,
    Halo,
}

#[derive(Clone, Copy, Debug)]
enum Bangs {
    Jag,
    Straight,
    Part,
    Sweep,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Clothes {
    Hoodie,
    Sailor,
    Bow,
    /// 戴着帽子
    Hood,
}

#[derive(Clone, Copy, Debug)]
enum Pin {
    None,
    Star,
    Clip,
    Ribbon,
    Flower,
}

/// 一个小人长什么样。
#[derive(Debug)]
struct Look {
    hair: [&'static str; 3],
    eye: &'static str,
    cloth: [&'static str; 3],
    mood: Mood,
    back: Back,
    ears: Ears,
    bangs: Bangs,
    clothes: Clothes,
    pin: Pin,
    ahoge: bool,
    /// 歪头的角度
    tilt: i32,
    flip: bool,
}

impl Look {
    fn pick(dice: &mut Dice) -> Self {
        use Mood::*;
        fn one<T: Copy>(dice: &mut Dice, all: &[T]) -> T {
            all[dice.below(all.len())]
        }
        let moods = [Laugh, Cry, Deadpan, Happy, Star, Shock, Sleepy, Angry, Dizzy, Wink, Normal, Smug, Drool, Shy];
        // 猫耳、狐耳多一些
        let ears =
            [Ears::None, Ears::Cat, Ears::Bunny, Ears::Bear, Ears::Fox, Ears::Horn, Ears::Halo, Ears::Cat, Ears::Fox];
        let mut look = Self {
            hair: one(dice, &HAIR),
            eye: one(dice, &EYES),
            cloth: one(dice, &CLOTHS),
            mood: one(dice, &moods),
            back: one(dice, &[Back::Bob, Back::Long, Back::Twin, Back::Buns, Back::Short]),
            ears: one(dice, &ears),
            bangs: one(dice, &[Bangs::Jag, Bangs::Straight, Bangs::Part, Bangs::Sweep]),
            clothes: one(dice, &[Clothes::Hoodie, Clothes::Sailor, Clothes::Bow, Clothes::Hood]),
            pin: one(dice, &[Pin::None, Pin::Star, Pin::Clip, Pin::Ribbon, Pin::Flower]),
            ahoge: dice.below(5) < 2,
            tilt: dice.below(23) as i32 - 11,
            flip: dice.below(2) == 0,
        };
        // 丸子头的位置放不下耳朵,也戴不了帽子
        if look.back == Back::Buns && matches!(look.ears, Ears::Cat | Ears::Fox | Ears::Bear | Ears::Bunny) {
            look.ears = Ears::Halo;
        }
        if look.clothes == Clothes::Hood && look.back == Back::Buns {
            look.back = Back::Bob;
        }
        look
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

fn stroke(path: &str, fill: &str, color: &str, width: u32) -> String {
    format!(
        r#"<path d="{path}" fill="{fill}" stroke="{color}" stroke-width="{width}" stroke-linejoin="round" stroke-linecap="round"/>"#
    )
}

/// 没有描边的色块。
fn plain(path: &str, fill: &str) -> String {
    format!(r#"<path d="{path}" fill="{fill}"/>"#)
}

fn ellipse((x, y): (f64, f64), (rx, ry): (f64, f64), fill: &str, width: u32) -> String {
    let edge = if width > 0 { format!(r#" stroke="{LINE}" stroke-width="{width}""#) } else { String::new() };
    format!(r#"<ellipse cx="{x}" cy="{y}" rx="{rx}" ry="{ry}" fill="{fill}"{edge}/>"#)
}

fn both(left: &str) -> String {
    format!(r#"{left}<g transform="matrix(-1 0 0 1 512 0)">{left}</g>"#)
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

fn eyes(mood: Mood, color: &str) -> String {
    let open = |x: i32| {
        let at = f64::from(x);
        [
            ellipse((at, 278.0), (25.0, 31.0), "#fff", 0),
            ellipse((at, 280.0), (22.0, 29.0), color, 0),
            format!(r#"<path d="M{},276 a22,27 0 0 1 44,0 q-22,-10 -44,0z" fill="{LINE}" opacity=".55"/>"#, x - 22),
            ellipse((at, 282.0), (10.0, 14.0), LINE, 0),
            ellipse((at - 8.0, 266.0), (8.5, 8.5), "#fff", 0),
            ellipse((at + 9.0, 295.0), (5.0, 5.0), "#fff", 0),
            line(&format!("M{},268 Q{},244 {x},244 Q{},244 {},268", x - 30, x - 22, x + 22, x + 30), 11),
        ]
        .concat()
    };
    let pair = |one: &dyn Fn(i32) -> String| one(192) + &one(320);
    let round = |x: i32, y: f64, size: f64, fill: &str, width| ellipse((f64::from(x), y), (size, size), fill, width);
    match mood {
        Mood::Laugh => both(&line("M166,258 L212,280 L166,302", 11)),
        Mood::Happy | Mood::Drool => both(&line("M164,288 Q192,246 220,288", 11)),
        Mood::Sleepy => both(&line("M164,276 Q192,302 220,276", 11)),
        Mood::Cry => {
            let tears =
                stroke("M172,304 Q168,350 178,372 L210,372 Q214,340 212,304 Q192,318 172,304z", "#8fd4ff", LINE, 5);
            let brow = line("M166,234 Q190,226 210,236", 7);
            pair(&open) + &both(&format!(r#"{tears}<g transform="rotate(-18 190 232)">{brow}</g>"#))
        }
        Mood::Deadpan => both(
            &[
                plain("M164,268 h56 q0,40 -28,40 q-28,0 -28,-40z", "#fff"),
                plain("M174,268 h36 q0,34 -18,34 q-18,0 -18,-34z", color),
                round(192, 280.0, 8.0, LINE, 0),
                line("M160,268 H224", 11),
            ]
            .concat(),
        ),
        Mood::Smug => both(
            &[
                plain("M166,272 Q192,256 220,272 q0,34 -27,34 q-27,0 -27,-34z", color),
                round(194, 284.0, 8.0, LINE, 0),
                line("M160,272 Q192,254 224,274", 11),
                line("M168,238 Q190,226 212,238", 7),
            ]
            .concat(),
        ),
        Mood::Shock => pair(&|x| round(x, 278.0, 31.0, "#fff", 9) + &round(x, 280.0, 7.0, LINE, 0)),
        Mood::Dizzy => pair(&|x| {
            line(
                &format!("M{x},280 q6,-8 11,1 q3,14 -13,15 q-19,-1 -19,-19 q2,-22 25,-22 q27,3 26,28 q-3,26 -30,27"),
                7,
            )
        }),
        Mood::Angry => pair(&open) + &both(&line("M162,226 L216,246", 10)),
        Mood::Wink => open(192) + &line("M292,288 Q320,250 348,288", 11),
        Mood::Star => pair(&|x| {
            let at = f64::from(x);
            ellipse((at, 280.0), (28.0, 33.0), color, 9) + &plain(&star(at, 281.0, 20.0, 9.0), "#fff3a8")
        }),
        Mood::Normal | Mood::Shy => pair(&open),
    }
}

fn mouth(mood: Mood) -> String {
    const RED: &str = "#a8324a";
    let wide = stroke("M222,312 Q256,320 290,312 Q290,352 256,352 Q222,352 222,312z", RED, LINE, 8)
        + &plain("M234,342 Q256,324 278,342 Q268,349 256,349 Q244,349 234,342z", "#ff8c9c");
    match mood {
        Mood::Laugh | Mood::Star | Mood::Wink => wide,
        Mood::Drool => wide + &stroke("M284,328 q14,26 4,36 q-14,4 -12,-14z", "#a9e0ff", LINE, 5),
        Mood::Cry => stroke("M226,344 Q230,316 256,316 Q282,316 286,344 Q256,332 226,344z", RED, LINE, 8),
        Mood::Happy | Mood::Normal => line("M232,314 Q244,332 256,316 Q268,332 280,314", 8),
        Mood::Deadpan => line("M242,326 H270", 8),
        Mood::Smug => line("M234,318 Q262,338 284,312", 8),
        Mood::Shock => ellipse((256.0, 330.0), (13.0, 17.0), RED, 8),
        Mood::Angry => line("M236,332 Q256,312 276,332", 8),
        Mood::Dizzy | Mood::Shy => line("M228,326 q9,-12 18,0 t18,0 t18,0", 8),
        Mood::Sleepy => ellipse((256.0, 326.0), (10.0, 8.0), RED, 7),
    }
}

fn ears(ears: Ears, color: &str) -> String {
    const INNER: &str = "#ffc2cd";
    match ears {
        Ears::None => String::new(),
        Ears::Cat => both(
            &(shape("M112,178 Q88,82 104,44 Q168,52 212,98z", color)
                + &plain("M128,142 Q112,96 119,70 Q156,78 180,102z", "#ffb3c0")),
        ),
        Ears::Fox => both(
            &(shape("M104,176 Q66,72 92,16 Q172,44 214,100z", color)
                + &plain("M122,138 Q98,80 107,46 Q152,68 182,102z", "#fff")
                + &plain("M84,60 Q82,34 92,18 Q116,28 134,40 Q104,44 88,66z", LINE)),
        ),
        Ears::Bunny => both(
            &(shape("M150,110 Q96,20 126,4 Q174,-8 206,92z", color)
                + &plain("M160,92 Q122,32 136,22 Q164,20 186,84z", INNER)),
        ),
        Ears::Bear => {
            both(&(shape("M104,150 a48,48 0 1 1 86,-62z", color) + &plain("M118,122 a26,26 0 1 1 46,-34z", INNER)))
        }
        Ears::Horn => both(
            &(shape("M136,112 Q92,82 104,22 Q132,64 180,82z", "#5b4a66") + &line("M112,58 L126,50 M122,82 L142,68", 5)),
        ),
        Ears::Halo => [(LINE, 22), ("#ffdc6a", 10)]
            .map(|(color, width)| {
                format!(
                    r#"<ellipse cx="256" cy="34" rx="70" ry="17" fill="none" stroke="{color}" stroke-width="{width}"/>"#
                )
            })
            .concat(),
    }
}

fn back_hair(back: Back, [light, dark, _]: [&str; 3]) -> String {
    let crown = |rest: &str| shape(&format!("{CROWN} {rest}"), dark);
    match back {
        Back::Bob => crown("Q440,340 404,384 Q360,398 330,372 H182 Q152,398 108,384 Q72,340 92,262z"),
        Back::Long => crown("Q436,420 478,680 H34 Q76,420 92,262z"),
        Back::Short => crown("L424,332 L396,328 L388,362 H124 L116,328 L88,332z"),
        Back::Twin => {
            let tail = "M112,196 Q24,196 18,330 Q14,430 58,492 Q66,450 84,440 Q92,478 118,484 Q136,400 124,300z";
            both(&(shape(tail, light) + &line("M60,300 Q48,370 66,424", 6)))
                + &crown("Q430,330 396,366 H116 Q82,330 92,262z")
        }
        Back::Buns => {
            both(
                &(ellipse((104.0, 104.0), (56.0, 56.0), light, 9) + &line("M80,96 Q104,72 126,98 Q124,124 102,122", 6)),
            ) + &crown("Q436,340 400,376 H112 Q76,340 92,262z")
        }
    }
}

fn bangs_path(bangs: Bangs) -> String {
    let edge = match bangs {
        Bangs::Jag => {
            "Q352,240 344,212 Q340,246 312,262 Q300,238 296,206 Q284,248 250,266 Q240,236 238,206 \
             Q222,244 190,258 Q180,236 178,210 Q164,240 144,248"
        }
        Bangs::Straight => {
            "Q358,238 356,224 Q340,242 306,244 L304,222 L298,245 Q256,250 214,245 L208,222 L204,244 \
             Q172,242 156,224 Q154,238 144,248"
        }
        Bangs::Part => "Q330,232 262,140 Q246,216 144,248",
        Bangs::Sweep => {
            "Q352,232 340,196 Q318,236 262,250 Q276,232 280,206 Q236,252 178,252 Q190,236 194,218 \
             Q172,242 144,248"
        }
    };
    format!(
        "M96,262 C76,112 162,62 256,62 C350,62 436,112 416,262 Q420,322 396,362 Q370,322 368,248 \
         {edge} Q142,322 116,362 Q92,322 96,262z"
    )
}

fn clothes(clothes: Clothes, [base, dark, trim]: [&str; 3]) -> String {
    let body = shape("M126,660 Q132,400 212,366 Q256,384 300,366 Q380,400 386,660z", base);
    body + &match clothes {
        Clothes::Sailor => {
            shape("M200,384 L256,452 L312,384 Q344,396 352,430 L256,474 L160,430 Q168,396 200,384z", dark)
                + &shape("M256,452 L214,440 L220,488 L256,462 L292,488 L298,440z", trim)
        }
        Clothes::Bow => {
            shape("M256,418 L204,394 L206,446z M256,418 L308,394 L306,446z", trim)
                + &ellipse((256.0, 419.0), (12.0, 12.0), trim, 7)
        }
        Clothes::Hoodie | Clothes::Hood => {
            shape("M182,392 Q256,450 330,392 Q352,410 334,428 Q256,478 178,428 Q160,410 182,392z", dark)
                + &line("M226,450 V492 M286,450 V492", 7)
        }
    }
}

fn pin(pin: Pin) -> String {
    match pin {
        Pin::None => String::new(),
        Pin::Star => stroke(&star(350.0, 184.0, 27.0, 13.0), "#ffd24a", LINE, 7),
        Pin::Clip => {
            let bars = "M332,176 L372,204 M326,196 L362,220";
            line(bars, 15) + &stroke(bars, "none", "#ff7d95", 6)
        }
        Pin::Ribbon => {
            stroke("M360,120 L318,90 L316,142z M360,120 L404,102 L396,156z", "#ff6f88", LINE, 8)
                + &ellipse((360.0, 121.0), (11.0, 11.0), "#ff6f88", 7)
        }
        Pin::Flower => {
            let petal = |at: u8| {
                let angle = f64::from(at) * std::f64::consts::TAU / 5.0;
                ellipse((348.0 + 16.0 * angle.sin(), 170.0 - 16.0 * angle.cos()), (13.0, 13.0), "#fff", 6)
            };
            (0..5).map(petal).collect::<String>() + &ellipse((348.0, 170.0), (11.0, 11.0), "#ffd24a", 0)
        }
    }
}

/// 帽子或头发,盖在脸上面。
fn top(look: &Look, bangs: &str) -> String {
    let [light, dark, shine] = look.hair;
    if look.clothes == Clothes::Hood {
        let ear = match look.ears {
            Ears::None | Ears::Halo | Ears::Horn => Ears::Cat,
            ear => ear,
        };
        let brim = "M84,330 C44,120 150,38 256,38 C362,38 468,120 428,330 Q420,380 372,400 Q412,300 384,214 \
                    Q352,128 256,126 Q160,128 128,214 Q100,300 140,400 Q92,380 84,330z";
        return [
            shape(bangs, light),
            ears(ear, look.cloth[0]),
            shape(brim, look.cloth[0]),
            line("M106,330 C82,180 160,92 256,92 C352,92 430,180 406,330", 5),
        ]
        .concat();
    }
    let shades = plain("M80,300 Q110,250 150,262 L150,380 H80z M432,300 Q402,250 362,262 L362,380 H432z", dark)
        + &plain(
            "M128,166 Q180,112 256,112 Q332,112 384,166 L376,186 L352,160 L336,176 L312,146 L290,164 L262,142 \
             L240,162 L214,144 L192,172 L170,158 L142,190z",
            shine,
        );
    let ahoge = if look.ahoge && look.ears != Ears::Halo {
        shape("M250,66 Q236,18 286,10 Q268,28 272,66", light)
    } else {
        String::new()
    };
    [
        format!(r#"<clipPath id="hair"><path d="{bangs}"/></clipPath>"#),
        plain(bangs, light),
        format!(r##"<g clip-path="url(#hair)">{shades}</g>"##),
        line(bangs, 9),
        ears(look.ears, light),
        ahoge,
        pin(look.pin),
    ]
    .concat()
}

fn draw(look: &Look) -> String {
    let bangs = bangs_path(look.bangs);
    let blush = r##"<ellipse cx="156" cy="318" rx="23" ry="12" fill="#ff9fa8" opacity=".75"/>"##.to_owned()
        + &if look.mood == Mood::Shy {
            stroke("M144,322 l6,-10 M158,322 l6,-10", "none", "#e8606f", 4)
        } else {
            String::new()
        };
    let parts = [
        back_hair(look.back, look.hair),
        format!(r#"<g transform="translate(0 -8)">{}</g>"#, clothes(look.clothes, look.cloth)),
        shape(FACE, "#fff0e6"),
        both(&blush),
        // 刘海落在脸上的影子
        format!(r#"<clipPath id="face"><path d="{FACE}"/></clipPath>"#),
        format!(r##"<g clip-path="url(#face)"><path d="{bangs}" transform="translate(0 10)" fill="#f3c3b4"/></g>"##),
        eyes(look.mood, look.eye),
        mouth(look.mood),
        top(look, &bangs),
    ]
    .concat();
    let (tilt, flip) = (look.tilt, if look.flip { "-" } else { "" });
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512" width="512" height="512"><rect width="512" height="512" fill="#fff"/><g transform="translate(256 272) rotate({tilt}) scale({flip}1.12 1.12) translate(-256 -235)">{parts}</g></svg>"##
    )
}

/// 画一张,返回 RGBA。
pub(super) fn paint(dice: &mut Dice, size: u32) -> Result<Vec<u8>, String> {
    let failed = || "头像没画成".to_owned();
    let tree = Tree::from_str(&draw(&Look::pick(dice)), &Options::default()).map_err(|_| failed())?;
    let mut picture = Pixmap::new(size, size).ok_or_else(failed)?;
    let scale = size as f32 / 512.0;
    resvg::render(&tree, Transform::from_scale(scale, scale), &mut picture.as_mut());
    // 底是不透明的白色,预乘和不预乘一样
    Ok(picture.take())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_look_draws_on_white() {
        for seed in 0..300 {
            let pixels = paint(&mut Dice(seed), 64).unwrap();
            assert_eq!(pixels.len(), 64 * 64 * 4);
            assert!(pixels.chunks(4).all(|pixel| pixel[3] == 255));
            assert_eq!(pixels[..4], [255; 4], "左上角是白底:{seed}");
            let white = pixels.chunks(4).filter(|pixel| pixel[..3] == [255; 3]).count();
            assert!(white < 64 * 64 * 3 / 4, "画面里要有人:{seed}");
        }
    }
}
