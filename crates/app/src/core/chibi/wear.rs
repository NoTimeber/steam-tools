//! 耳朵、帽子、发饰和衣服。

use super::{LINE, Look, both, ellipse, flower, line, parts, plain, shape, star, stroke, tube};

parts! {
    enum Head {
        None, Cat, Bunny, Bear, Fox, Dog, Lamb, Horn, Halo, Antlers, Antenna, Sprout, Crown, Beret, Beanie,
        Headphones, Bow, Wreath, Frill,
    }
    enum Pin { None, Star, Clip, Ribbon, Flower, Heart, Cross }
    enum Clothes {
        Hoodie, Sailor, Bow, Hood, Scarf, Turtleneck, Overalls, Robe, Tie, Ruffle, Bell, Stripes,
    }
}

impl Head {
    pub(super) fn is_hat(self) -> bool {
        matches!(self, Self::Beret | Self::Beanie | Self::Wreath | Self::Frill | Self::Headphones)
    }

    /// 头顶正中有东西,呆毛要让开。
    pub(super) fn covers_crown(self) -> bool {
        self.is_hat() || matches!(self, Self::Halo | Self::Sprout | Self::Crown | Self::Bow)
    }

    pub(super) fn fits_buns(self) -> bool {
        matches!(self, Self::None | Self::Halo | Self::Sprout | Self::Crown | Self::Bow | Self::Antenna)
    }

    /// 帽兜上也能长的耳朵。
    fn on_hood(self) -> Self {
        match self {
            Self::Bunny | Self::Bear | Self::Fox | Self::Dog | Self::None => self,
            _ => Self::Cat,
        }
    }
}

pub(super) fn head(head: Head, color: &str, [cloth, dark, trim]: [&str; 3]) -> String {
    const INNER: &str = "#ffc2cd";
    const GOLD: &str = "#ffdc6a";
    match head {
        Head::None => String::new(),
        Head::Cat => both(
            &(shape("M112,178 Q88,82 104,44 Q168,52 212,98z", color)
                + &plain("M128,142 Q112,96 119,70 Q156,78 180,102z", "#ffb3c0")),
        ),
        Head::Fox => both(
            &(shape("M104,176 Q66,72 92,16 Q172,44 214,100z", color)
                + &plain("M122,138 Q98,80 107,46 Q152,68 182,102z", "#fff")
                + &plain("M84,60 Q82,34 92,18 Q116,28 134,40 Q104,44 88,66z", LINE)),
        ),
        Head::Bunny => both(
            &(shape("M150,110 Q96,20 126,4 Q174,-8 206,92z", color)
                + &plain("M160,92 Q122,32 136,22 Q164,20 186,84z", INNER)),
        ),
        Head::Bear => {
            both(&(shape("M104,150 a48,48 0 1 1 86,-62z", color) + &plain("M118,122 a26,26 0 1 1 46,-34z", INNER)))
        }
        Head::Dog => both(
            &(shape("M160,84 Q84,60 58,150 Q40,232 82,244 Q124,232 126,164 Q136,120 160,84z", color)
                + &line("M84,206 Q100,196 104,170", 6)),
        ),
        Head::Lamb => {
            let ear = shape("M106,196 Q44,150 28,192 Q30,240 100,232z", color)
                + &plain("M94,204 Q58,180 44,198 Q50,222 92,220z", INNER);
            both(&(ear + &tube("M160,96 Q96,60 72,116 Q66,164 108,160 Q128,146 112,126", "#e6cfa6", 32)))
        }
        Head::Horn => both(
            &(shape("M136,112 Q92,82 104,22 Q132,64 180,82z", "#5b4a66") + &line("M112,58 L126,50 M122,82 L142,68", 5)),
        ),
        Head::Halo => [(LINE, 2.2), (GOLD, 1.0)]
            .map(|(color, width)| {
                format!(
                    r#"<ellipse cx="256" cy="34" rx="70" ry="17" fill="none" stroke="{color}" stroke-width="{width}em"/>"#
                )
            })
            .concat(),
        Head::Antlers => both(&tube("M172,94 Q152,50 120,20 M147,54 Q124,58 100,48 M160,70 Q176,42 170,14", "#a9764c", 24)),
        Head::Antenna => {
            both(&(line("M200,76 Q190,34 150,28", 8) + &ellipse((144.0, 28.0), (17.0, 17.0), dark, 8)))
        }
        Head::Sprout => {
            line("M256,68 Q252,44 256,28", 9)
                + &shape("M256,32 Q196,40 188,2 Q246,-10 256,32z M256,32 Q268,-8 320,8 Q312,44 256,32z", "#8fd07a")
        }
        Head::Crown => {
            shape("M190,82 L176,16 L222,46 L256,4 L290,46 L336,16 L322,82 Q256,62 190,82z", GOLD)
                + &ellipse((256.0, 54.0), (8.0, 8.0), "#ff6f88", 0)
                + &both(&ellipse((214.0, 60.0), (6.0, 6.0), "#7fb4e6", 0))
        }
        Head::Beret => {
            line("M262,34 Q256,14 268,4", 13)
                + &shape("M106,158 Q48,96 176,48 Q344,-2 424,96 Q446,148 398,154 Q256,92 130,168 Q114,170 106,158z", cloth)
                + &line("M150,110 Q188,74 236,66", 6)
        }
        Head::Beanie => {
            ellipse((256.0, 24.0), (30.0, 28.0), trim, 9)
                + &shape("M94,196 C84,80 160,38 256,38 C352,38 428,80 418,196z", cloth)
                + &shape("M82,172 Q256,104 430,172 L424,222 Q256,156 88,222z", dark)
                + &line("M150,150 V194 M204,134 V178 M256,130 V174 M308,134 V178 M362,150 V194", 5)
        }
        Head::Headphones => {
            tube("M86,238 C58,88 150,42 256,42 C362,42 454,88 426,238", dark, 28)
                + &both(&(ellipse((84.0, 252.0), (30.0, 46.0), cloth, 9) + &line("M76,232 Q70,252 76,272", 6)))
        }
        Head::Bow => {
            shape("M256,66 Q196,0 172,22 Q160,70 186,104 Q216,108 256,66z M256,66 Q316,0 340,22 Q352,70 326,104 Q296,108 256,66z", dark)
                + &line("M214,50 L236,60 M298,50 L276,60", 6)
                + &ellipse((256.0, 66.0), (17.0, 19.0), dark, 8)
        }
        Head::Wreath => {
            let at = [(126.0, 150.0), (168.0, 106.0), (225.0, 82.0), (287.0, 82.0), (344.0, 106.0), (386.0, 150.0)];
            let colors = ["#ffb3c6", "#fff", "#ffc78a"];
            line("M112,170 Q160,72 256,76 Q352,72 400,170", 14)
                + &stroke("M112,170 Q160,72 256,76 Q352,72 400,170", "none", "#7dbd6c", 8)
                + &at.iter().zip(colors.iter().cycle()).map(|(&(x, y), color)| flower(x, y, color)).collect::<String>()
        }
        Head::Frill => {
            let lace = "M100,170 a26,26 0 0 1 20,-48 a28,28 0 0 1 36,-42 a30,30 0 0 1 48,-28 a32,32 0 0 1 52,-10 \
                        a32,32 0 0 1 52,10 a30,30 0 0 1 48,28 a28,28 0 0 1 36,42 a26,26 0 0 1 20,48 \
                        Q352,84 256,84 Q160,84 100,170z";
            shape(lace, "#fff") + &line("M118,152 Q168,68 256,68 Q344,68 394,152", 5)
        }
    }
}

pub(super) fn clothes(clothes: Clothes, [base, dark, trim]: [&str; 3]) -> String {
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
        Clothes::Scarf => {
            shape("M286,410 L334,404 L350,520 H300z", trim)
                + &shape("M172,366 Q256,410 340,366 Q368,394 342,424 Q256,464 170,424 Q144,394 172,366z", trim)
                + &line("M206,398 L200,428 M306,398 L312,428", 6)
        }
        Clothes::Turtleneck => {
            shape("M196,360 Q256,384 316,360 L324,412 Q256,442 188,412z", dark)
                + &line("M222,392 V416 M256,398 V422 M290,392 V416", 5)
        }
        Clothes::Overalls => {
            both(&shape("M184,378 L212,372 L228,470 H198z", dark))
                + &shape("M190,452 H322 V560 H190z", dark)
                + &both(&ellipse((213.0, 446.0), (9.0, 9.0), "#ffd24a", 6))
        }
        Clothes::Robe => {
            shape("M320,374 L214,500 H172 L284,374z", trim) + &shape("M192,374 L298,500 H340 L228,374z", trim)
        }
        Clothes::Tie => {
            shape("M242,404 H270 L264,424 L282,500 H230 L248,424z", dark)
                + &both(&shape("M204,372 L256,406 L222,446 L178,392z", "#fff"))
        }
        Clothes::Ruffle => shape(
            "M184,376 Q256,414 328,376 L352,404 a22,22 0 0 1 -36,22 a24,24 0 0 1 -38,14 a24,24 0 0 1 -44,0 \
             a24,24 0 0 1 -38,-14 a22,22 0 0 1 -36,-22z",
            "#fff",
        ),
        Clothes::Bell => {
            shape("M194,374 Q256,406 318,374 L322,394 Q256,430 190,394z", "#e0566e")
                + &ellipse((256.0, 424.0), (20.0, 19.0), "#ffd24a", 7)
                + &line("M240,422 H272 M256,428 V440", 5)
        }
        Clothes::Stripes => {
            stroke("M160,420 Q256,456 352,420 M146,462 Q256,494 366,462", "none", dark, 18)
                + &shape("M204,368 Q256,396 308,368 L314,384 Q256,414 198,384z", dark)
        }
    }
}

pub(super) fn pin(pin: Pin) -> String {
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
        Pin::Flower => flower(348.0, 170.0, "#fff"),
        Pin::Heart => stroke("M350,206 C304,176 328,144 350,166 C372,144 396,176 350,206z", "#ff6f88", LINE, 7),
        Pin::Cross => {
            let bars = "M332,166 L368,206 M370,168 L330,204";
            line(bars, 16) + &stroke(bars, "none", "#7fd0e6", 7)
        }
    }
}

/// 戴着帽兜:头发外面一圈布,耳朵长在帽兜上。
pub(super) fn hood(look: &Look, bangs: &str) -> String {
    let brim = "M84,330 C44,120 150,38 256,38 C362,38 468,120 428,330 Q420,380 372,400 Q412,300 384,214 \
                Q352,128 256,126 Q160,128 128,214 Q100,300 140,400 Q92,380 84,330z";
    [
        shape(bangs, look.hair[0]),
        head(look.head.on_hood(), look.cloth[0], look.cloth),
        shape(brim, look.cloth[0]),
        line("M106,330 C82,180 160,92 256,92 C352,92 430,180 406,330", 5),
    ]
    .concat()
}
