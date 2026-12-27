//! 头发:后片、两侧、刘海和上色。

use super::{Look, Tone, both, clipped, ellipse, line, parts, plain, shape, stroke};

parts! {
    enum Back {
        Bob, Long, Twin, Buns, Short, Spiky, Flip, Pony, Braids, Drills, Wavy, Cloud,
    }
    /// 脸两侧的头发
    enum Side { Full, Short, Long, Wavy }
    enum Bangs { Jag, Straight, Part, Sweep, Curtain, Curly, Veil, Back, Spikes, Micro }
    /// 挑染
    enum Dye { None, Tips, Streak }
    enum Shine { Zigzag, Arc, Dots, None }
}

impl Back {
    pub(super) fn fits_hood(self) -> bool {
        matches!(self, Self::Bob | Self::Long | Self::Twin | Self::Short | Self::Braids | Self::Wavy)
    }
}

/// 头发后片的上半圈
const CROWN: &str = "M92,262 C70,110 160,58 256,58 C352,58 442,110 420,262";

/// 渐变上色要用的颜色,别的上色方式不用。
pub(super) fn soft(look: &Look) -> String {
    if look.tone != Tone::Soft {
        return String::new();
    }
    let [light, dark, shine] = look.hair;
    format!(
        r#"<linearGradient id="soft" gradientUnits="userSpaceOnUse" x1="0" y1="60" x2="0" y2="390"><stop offset="0" stop-color="{shine}"/><stop offset=".45" stop-color="{light}"/><stop offset="1" stop-color="{dark}"/></linearGradient>"#
    )
}

/// 一圈鼓包,像云朵。
fn cloud((x, y): (f64, f64), (rx, ry): (f64, f64), bumps: u8) -> String {
    let point = |at: u8| {
        let angle = f64::from(at) * std::f64::consts::TAU / f64::from(bumps);
        (x + rx * angle.sin(), y - ry * angle.cos())
    };
    let (x0, y0) = point(0);
    let size = rx.max(ry) * std::f64::consts::PI / f64::from(bumps) * 1.15;
    let arcs = (1..=bumps).map(|at| {
        let (x, y) = point(at);
        format!(" A{size:.1},{size:.1} 0 0 1 {x:.1},{y:.1}")
    });
    format!("M{x0:.1},{y0:.1}{}z", arcs.collect::<String>())
}

pub(super) fn back(look: &Look) -> String {
    let [light, dark, _] = look.hair;
    let tips = if look.dye == Dye::Tips { look.dyed[0] } else { light };
    let crown = |rest: &str| {
        let path = format!("{CROWN} {rest}");
        if look.dye == Dye::Tips {
            let low = plain("M0,330 Q256,360 512,330 V700 H0z", look.dyed[1]);
            plain(&path, dark) + &clipped("back", &path, &low) + &line(&path, 9)
        } else {
            shape(&path, dark)
        }
    };
    let bob = "Q440,340 404,384 Q360,398 330,372 H182 Q152,398 108,384 Q72,340 92,262z";
    let short = "L424,332 L396,328 L388,362 H124 L116,328 L88,332z";
    match look.back {
        Back::Bob => crown(bob),
        Back::Long => crown("Q436,420 478,680 H34 Q76,420 92,262z"),
        Back::Short => crown(short),
        Back::Spiky => crown(
            "L456,286 L420,298 L452,342 L406,338 L412,386 L364,366 H148 L100,386 L106,338 L60,342 L92,298 L56,286z",
        ),
        Back::Flip => crown("Q424,336 474,352 Q440,406 366,372 H146 Q72,406 38,352 Q88,336 92,262z"),
        Back::Wavy => crown(
            "Q464,310 432,350 Q482,396 444,440 Q486,500 470,680 H42 Q26,500 68,440 Q30,396 80,350 Q48,310 92,262z",
        ),
        Back::Twin => {
            let tail = "M112,196 Q24,196 18,330 Q14,430 58,492 Q66,450 84,440 Q92,478 118,484 Q136,400 124,300z";
            both(&(shape(tail, light) + &line("M60,300 Q48,370 66,424", 6)))
                + &crown("Q430,330 396,366 H116 Q82,330 92,262z")
        }
        Back::Pony => {
            let tail = "M356,96 Q452,24 488,140 Q508,250 446,348 Q440,296 418,286 Q440,210 404,160z";
            shape(tail, light)
                + &line("M446,120 Q472,190 450,262", 6)
                + &crown(short)
                + &stroke("M372,84 L404,132", "none", super::LINE, 26)
                + &stroke("M372,84 L404,132", "none", look.cloth[1], 12)
        }
        Back::Braids => {
            let knots: String = [(80.0, 440.0, 24.0), (84.0, 402.0, 28.0), (92.0, 360.0, 32.0)]
                .iter()
                .map(|&(x, y, size)| ellipse((x, y), (size, size * 0.86), tips, 9))
                .collect();
            both(&knots) + &crown(bob)
        }
        Back::Drills => {
            let curls: String = [(94.0, 432.0, 16.0), (86.0, 398.0, 26.0), (78.0, 358.0, 34.0), (74.0, 312.0, 40.0)]
                .iter()
                .map(|&(x, y, size)| {
                    format!(
                        r#"<g transform="rotate(-14 {x} {y})">{}</g>"#,
                        ellipse((x, y), (size, size * 0.62), if size < 30.0 { tips } else { light }, 9)
                    )
                })
                .collect();
            both(&curls) + &crown(short)
        }
        Back::Buns => {
            both(
                &(ellipse((104.0, 104.0), (56.0, 56.0), light, 9) + &line("M80,96 Q104,72 126,98 Q124,124 102,122", 6)),
            ) + &crown("Q436,340 400,376 H112 Q76,340 92,262z")
        }
        Back::Cloud => shape(&cloud((256.0, 232.0), (186.0, 166.0), 13), dark),
    }
}

/// 前面的头发:外圈、右侧、刘海下沿、左侧。
pub(super) fn front(bangs: Bangs, side: Side) -> String {
    let (right, left) = match side {
        Side::Full => ("Q420,322 396,362 Q370,322 368,248", "Q142,322 116,362 Q92,322 96,262"),
        Side::Short => ("Q418,292 398,312 Q372,290 368,248", "Q140,290 114,312 Q94,292 96,262"),
        Side::Long => ("Q434,380 410,446 Q364,390 368,248", "Q148,390 102,446 Q78,380 96,262"),
        Side::Wavy => (
            "Q440,300 412,332 Q438,372 384,402 Q398,366 374,338 Q384,300 368,248",
            "Q128,300 138,338 Q114,366 128,402 Q74,372 100,332 Q72,300 96,262",
        ),
    };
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
        Bangs::Curtain => "Q356,176 268,122 L256,138 L244,122 Q156,176 144,248",
        Bangs::Curly => {
            "Q352,262 332,244 Q314,272 290,246 Q270,274 246,246 Q224,272 200,244 Q180,264 164,240 Q154,250 144,248"
        }
        Bangs::Veil => "Q366,304 328,326 Q262,296 232,186 Q212,236 144,248",
        Bangs::Back => "Q346,156 256,156 Q166,156 144,248",
        Bangs::Spikes => "L354,212 L326,258 L302,202 L268,268 L246,202 L212,260 L196,206 L164,252 L158,218 L144,248",
        Bangs::Micro => {
            "Q362,206 350,194 L306,204 L300,188 L292,205 Q250,210 206,203 L200,186 L194,202 L162,194 Q150,206 144,248"
        }
    };
    format!("M96,262 C76,112 162,62 256,62 C350,62 436,112 416,262 {right} {edge} {left}z")
}

/// 给前面的头发上色。
pub(super) fn fringe(look: &Look, bangs: &str) -> String {
    let [light, dark, shine] = look.hair;
    let mut inside = String::new();
    if matches!(look.tone, Tone::Cel | Tone::Sketch) {
        inside += &plain("M60,300 Q110,250 150,262 L150,460 H60z M452,300 Q402,250 362,262 L362,460 H452z", dark);
    }
    match look.dye {
        Dye::None => {}
        Dye::Tips => {
            inside += &plain("M50,316 Q110,296 160,312 V460 H50z M462,316 Q402,296 352,312 V460 H462z", look.dyed[0]);
        }
        Dye::Streak => inside += &plain("M296,62 Q352,120 344,270 L300,276 Q318,150 268,62z", look.dyed[0]),
    }
    inside += &match look.shine {
        Shine::None => String::new(),
        Shine::Zigzag => plain(
            "M128,166 Q180,112 256,112 Q332,112 384,166 L376,186 L352,160 L336,176 L312,146 L290,164 L262,142 \
             L240,162 L214,144 L192,172 L170,158 L142,190z",
            shine,
        ),
        Shine::Arc => stroke("M138,170 Q168,122 224,110 M248,106 L262,105", "none", shine, 15),
        Shine::Dots => ellipse((178.0, 128.0), (26.0, 12.0), shine, 0) + &ellipse((220.0, 108.0), (9.0, 7.0), shine, 0),
    };
    let fill = if look.tone == Tone::Soft { "url(#soft)" } else { light };
    [plain(bangs, fill), clipped("hair", bangs, &inside), line(bangs, 9)].concat()
}
