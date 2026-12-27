//! 脸型、眼睛、嘴和脸上的小东西。

use super::{LINE, both, ellipse, line, parts, plain, star, stroke};

parts! {
    enum Face { Round, Pointed, Mochi, Egg, Square }
    /// 睁着的眼睛怎么画
    enum Eyes { Round, Bead, Cat, Droop, Tall, Button, Lash, Glow }
    enum Mood {
        Normal, Laugh, Cry, Deadpan, Happy, Star, Shock, Sleepy, Angry, Dizzy, Wink, Smug, Shy, Heart, Calm, Teary,
        Worried, Peek, Tiny,
    }
    enum Mouth { Open, Drool, Wail, Cat, Flat, Smirk, Round, Frown, Wave, Nap, Fang, Tongue, Grin, Pout, Smile, Beak }
    enum Extra { None, Glasses, Square, Plaster, Mole, Freckles, Whiskers, Sweat }
}

impl Face {
    pub(super) fn path(self) -> &'static str {
        match self {
            Self::Round => "M122,238 C118,120 394,120 390,238 C394,318 336,366 256,368 C176,366 118,318 122,238z",
            Self::Pointed => "M124,238 C120,120 392,120 388,238 C392,306 324,350 256,386 C188,350 120,306 124,238z",
            Self::Mochi => "M116,250 C110,120 402,120 396,250 C418,336 344,366 256,366 C168,366 94,336 116,250z",
            Self::Egg => "M126,236 C122,120 390,120 386,236 C386,330 312,386 256,386 C200,386 126,330 126,236z",
            Self::Square => {
                "M122,238 C118,120 394,120 390,238 Q396,330 350,354 Q316,370 256,370 Q196,370 162,354 Q116,330 122,238z"
            }
        }
    }
}

impl Mood {
    /// 配得上这个表情的嘴。
    pub(super) fn mouths(self) -> &'static [Mouth] {
        use Mouth::*;
        match self {
            Self::Normal => &[Cat, Smile, Flat, Fang, Pout, Beak, Open],
            Self::Laugh => &[Open, Grin, Tongue],
            Self::Cry => &[Wail, Wave],
            Self::Deadpan => &[Flat, Frown, Pout, Beak],
            Self::Happy => &[Cat, Open, Drool, Smile, Fang],
            Self::Star => &[Open, Drool, Cat],
            Self::Shock => &[Round, Wave, Beak],
            Self::Sleepy => &[Nap, Drool, Flat],
            Self::Angry => &[Frown, Pout, Grin, Fang],
            Self::Dizzy => &[Wave, Drool, Round],
            Self::Wink => &[Open, Tongue, Cat, Smirk],
            Self::Smug => &[Smirk, Cat, Fang],
            Self::Shy => &[Wave, Flat, Smile, Beak],
            Self::Heart => &[Open, Drool, Cat, Smile],
            Self::Calm => &[Smile, Flat, Cat],
            Self::Teary => &[Wave, Frown, Pout],
            Self::Worried => &[Wave, Round, Frown],
            Self::Peek => &[Tongue, Wave, Fang],
            Self::Tiny => &[Flat, Beak, Cat, Round, Smile],
        }
    }
}

pub(super) fn blush(mood: Mood, color: &str) -> String {
    let base = format!(r#"<ellipse cx="156" cy="318" rx="23" ry="12" fill="{color}" opacity=".75"/>"#);
    if mood == Mood::Shy { base + &stroke("M144,322 l6,-10 M158,322 l6,-10", "none", "#e8606f", 4) } else { base }
}

/// 一只睁着的眼睛。`side` 朝脸外侧:左眼 -1,右眼 1;高光不跟着镜像。
fn open(eyes: Eyes, x: i32, side: i32, color: &str) -> String {
    let at = f64::from(x);
    let p = |out: i32| x + side * out;
    let glint = |dx: f64, y: f64, size: f64| ellipse((at + dx, y), (size, size), "#fff", 0);
    let lid = format!("M{},268 Q{},244 {x},244 Q{},244 {},268", x - 30, x - 22, x + 22, x + 30);
    let round = || {
        [
            ellipse((at, 278.0), (25.0, 31.0), "#fff", 0),
            ellipse((at, 280.0), (22.0, 29.0), color, 0),
            format!(r#"<path d="M{},276 a22,27 0 0 1 44,0 q-22,-10 -44,0z" fill="{LINE}" opacity=".55"/>"#, x - 22),
            ellipse((at, 282.0), (10.0, 14.0), LINE, 0),
            glint(-8.0, 266.0, 8.5),
            glint(9.0, 295.0, 5.0),
            line(&lid, 11),
        ]
        .concat()
    };
    match eyes {
        Eyes::Round => round(),
        Eyes::Lash => {
            let lash = format!("M{},258 L{},244 M{},268 L{},260", p(24), p(38), p(30), p(46));
            round() + &line(&lash, 8)
        }
        Eyes::Bead => [ellipse((at, 282.0), (17.0, 22.0), LINE, 0), glint(-6.0, 273.0, 6.5)].concat(),
        Eyes::Cat => {
            let white = format!(
                "M{},282 Q{},250 {},248 Q{},300 {},306 Q{},306 {},282z",
                p(-28),
                p(-8),
                p(36),
                p(34),
                p(4),
                p(-22),
                p(-28)
            );
            [
                plain(&white, "#fff"),
                ellipse((f64::from(p(4)), 279.0), (19.0, 25.0), color, 0),
                ellipse((f64::from(p(4)), 280.0), (5.0, 17.0), LINE, 0),
                glint(-5.0, 268.0, 6.0),
                line(&format!("M{},278 Q{},248 {},244", p(-31), p(-8), p(40)), 12),
            ]
            .concat()
        }
        Eyes::Droop => [
            ellipse((at, 280.0), (25.0, 27.0), "#fff", 0),
            ellipse((at, 282.0), (21.0, 24.0), color, 0),
            ellipse((at, 283.0), (10.0, 13.0), LINE, 0),
            glint(-8.0, 272.0, 7.5),
            line(&format!("M{},258 Q{},240 {},284", p(-28), p(18), p(36)), 11),
        ]
        .concat(),
        Eyes::Tall => [
            ellipse((at, 276.0), (20.0, 37.0), color, 7),
            format!(r#"<path d="M{},274 a18,35 0 0 1 36,0 q-18,-8 -36,0z" fill="{LINE}" opacity=".6"/>"#, x - 18),
            glint(-6.0, 258.0, 8.0),
            glint(6.0, 294.0, 6.0),
        ]
        .concat(),
        Eyes::Button => [ellipse((at, 280.0), (24.0, 27.0), color, 8), glint(-8.0, 270.0, 8.0)].concat(),
        Eyes::Glow => [
            ellipse((at, 279.0), (25.0, 31.0), LINE, 0),
            ellipse((at, 294.0), (16.0, 12.0), color, 0),
            glint(-8.0, 266.0, 9.0),
            glint(10.0, 278.0, 4.0),
        ]
        .concat(),
    }
}

pub(super) fn eyes(mood: Mood, eyes: Eyes, [left, right]: [&str; 2]) -> String {
    let open = |x: i32, color: &str| open(eyes, x, if x < 256 { -1 } else { 1 }, color);
    let pair = |one: &dyn Fn(i32, &str) -> String| one(192, left) + &one(320, right);
    let round = |x: i32, y: f64, size: f64, fill: &str, width| ellipse((f64::from(x), y), (size, size), fill, width);
    let brow = |angle: i32| {
        both(&format!(r#"<g transform="rotate({angle} 190 230)">{}</g>"#, line("M168,232 Q190,224 210,232", 7)))
    };
    match mood {
        Mood::Normal | Mood::Shy => pair(&open),
        Mood::Laugh => both(&line("M166,258 L212,280 L166,302", 11)),
        Mood::Happy => both(&line("M164,288 Q192,246 220,288", 11)),
        Mood::Sleepy => both(&line("M164,276 Q192,302 220,276", 11)),
        Mood::Calm => both(&line("M164,274 Q190,300 218,280 M168,286 L156,294 M180,293 L172,304", 9)),
        Mood::Cry => {
            let tears =
                stroke("M172,304 Q168,350 178,372 L210,372 Q214,340 212,304 Q192,318 172,304z", "#8fd4ff", LINE, 5);
            pair(&open) + &both(&tears) + &brow(-18)
        }
        Mood::Teary => {
            let drop = stroke("M158,300 Q140,326 156,332 Q172,328 158,300z", "#8fd4ff", LINE, 5);
            pair(&open) + &both(&drop) + &brow(-14)
        }
        Mood::Worried => pair(&open) + &brow(-20),
        Mood::Deadpan => pair(&|x, color| {
            [
                plain(&format!("M{},268 h56 q0,40 -28,40 q-28,0 -28,-40z", x - 28), "#fff"),
                plain(&format!("M{},268 h36 q0,34 -18,34 q-18,0 -18,-34z", x - 18), color),
                round(x, 280.0, 8.0, LINE, 0),
                line(&format!("M{},268 H{}", x - 32, x + 32), 11),
            ]
            .concat()
        }),
        Mood::Smug => pair(&|x, color| {
            [
                plain(&format!("M{},272 q26,-16 54,0 q0,34 -27,34 q-27,0 -27,-34z", x - 27), color),
                round(x, 284.0, 8.0, LINE, 0),
                line(&format!("M{},273 q32,-19 64,0", x - 32), 11),
                line(&format!("M{},238 q22,-12 44,0", x - 22), 7),
            ]
            .concat()
        }),
        Mood::Shock => pair(&|x, _| round(x, 278.0, 31.0, "#fff", 9) + &round(x, 280.0, 7.0, LINE, 0)),
        Mood::Tiny => pair(&|x, _| round(x, 284.0, 9.0, LINE, 0)),
        Mood::Dizzy => pair(&|x, _| {
            line(
                &format!("M{x},280 q6,-8 11,1 q3,14 -13,15 q-19,-1 -19,-19 q2,-22 25,-22 q27,3 26,28 q-3,26 -30,27"),
                7,
            )
        }),
        Mood::Angry => pair(&open) + &both(&line("M162,226 L216,246", 10)),
        Mood::Wink => open(192, left) + &line("M292,288 Q320,250 348,288", 11),
        Mood::Peek => open(192, left) + &line("M346,258 L300,280 L346,302", 11),
        Mood::Star => pair(&|x, color| {
            let at = f64::from(x);
            ellipse((at, 280.0), (28.0, 33.0), color, 9) + &plain(&star(at, 281.0, 20.0, 9.0), "#fff3a8")
        }),
        Mood::Heart => pair(&|x, _| {
            let heart =
                format!("M{x},308 C{},280 {},244 {x},264 C{},244 {},280 {x},308z", x - 50, x - 26, x + 26, x + 50);
            stroke(&heart, "#ff5f7e", LINE, 7) + &round(x - 12, 270.0, 5.0, "#fff", 0)
        }),
    }
}

pub(super) fn mouth(mouth: Mouth) -> String {
    const RED: &str = "#a8324a";
    const PINK: &str = "#ff8c9c";
    let wide = || {
        stroke("M222,312 Q256,320 290,312 Q290,352 256,352 Q222,352 222,312z", RED, LINE, 8)
            + &plain("M234,342 Q256,324 278,342 Q268,349 256,349 Q244,349 234,342z", PINK)
    };
    match mouth {
        Mouth::Open => wide(),
        Mouth::Drool => wide() + &stroke("M284,328 q14,26 4,36 q-14,4 -12,-14z", "#a9e0ff", LINE, 5),
        Mouth::Wail => stroke("M226,344 Q230,316 256,316 Q282,316 286,344 Q256,332 226,344z", RED, LINE, 8),
        Mouth::Cat => line("M232,314 Q244,332 256,316 Q268,332 280,314", 8),
        Mouth::Flat => line("M242,326 H270", 8),
        Mouth::Smirk => line("M234,318 Q262,338 284,312", 8),
        Mouth::Round => ellipse((256.0, 330.0), (13.0, 17.0), RED, 8),
        Mouth::Frown => line("M236,332 Q256,312 276,332", 8),
        Mouth::Wave => line("M228,326 q9,-12 18,0 t18,0 t18,0", 8),
        Mouth::Nap => ellipse((256.0, 326.0), (10.0, 8.0), RED, 7),
        Mouth::Fang => line("M230,316 Q256,336 282,316", 8) + &stroke("M264,325 L271,340 L278,319", "#fff", LINE, 6),
        Mouth::Tongue => {
            stroke("M246,324 V338 Q248,352 260,352 Q272,350 272,336 V322z", PINK, LINE, 7)
                + &line("M230,316 Q256,334 284,314", 8)
        }
        Mouth::Grin => {
            stroke("M222,314 Q256,322 290,314 Q288,344 256,344 Q224,344 222,314z", "#fff", LINE, 8)
                + &line("M224,329 Q256,335 288,329 M245,319 V342 M267,319 V342", 4)
        }
        Mouth::Pout => line("M248,314 Q268,316 254,325 Q270,328 248,338", 7),
        Mouth::Smile => line("M234,316 Q256,336 278,316", 8),
        Mouth::Beak => stroke("M256,316 L272,336 Q256,342 240,336z", RED, LINE, 7),
    }
}

/// 汗珠,挂在头发外面。
pub(super) fn sweat(mood: Mood, extra: Extra) -> String {
    if mood == Mood::Worried || extra == Extra::Sweat {
        stroke("M400,190 Q376,228 398,238 Q422,230 400,190z", "#a9e0ff", LINE, 6)
    } else {
        String::new()
    }
}

pub(super) fn extra(extra: Extra) -> String {
    let lens = r##"fill="#dff1ff" fill-opacity=".3""##;
    match extra {
        Extra::None | Extra::Sweat => String::new(),
        Extra::Glasses => {
            both(&format!(
                r#"<circle cx="192" cy="280" r="43" {lens} stroke="{LINE}" stroke-width=".7em"/>{}"#,
                line("M149,276 L124,266", 7)
            )) + &line("M235,276 Q256,264 277,276", 7)
        }
        Extra::Square => {
            both(&format!(
                r#"<rect x="150" y="252" width="82" height="60" rx="14" {lens} stroke="{LINE}" stroke-width=".8em"/>{}"#,
                line("M150,268 L124,260", 8)
            )) + &line("M232,272 H280", 8)
        }
        Extra::Plaster => format!(
            r##"<g transform="rotate(-24 338 326)"><rect x="312" y="316" width="52" height="21" rx="10" fill="#f6c99a" stroke="{LINE}" stroke-width=".6em"/>{}</g>"##,
            line("M330,318 V335 M346,318 V335", 4)
        ),
        Extra::Mole => ellipse((206.0, 322.0), (4.5, 4.5), LINE, 0),
        Extra::Freckles => both(
            &[(144.0, 306.0), (158.0, 313.0), (172.0, 305.0)].map(|at| ellipse(at, (3.5, 3.5), "#b5694a", 0)).concat(),
        ),
        Extra::Whiskers => both(&line("M130,302 L168,310 M128,326 L168,324", 6)),
    }
}
