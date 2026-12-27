//! 在本机随机画头像:不联网,同一张不会画两次。Q 版小人在 [`super::chibi`],几何图案在这里。

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use cpui::Bitmap;

use super::chibi;

/// 每个点横竖各取几个样,边缘才不会有锯齿
const SAMPLES: u32 = 3;
const TRIES: u32 = 20;

/// 随机头像画什么
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Style {
    #[default]
    Chibi,
    Pattern,
}

type Color = [f32; 3];

/// 随机数,种子一样画出来就一样。
pub(super) struct Dice(pub(super) u64);

impl Dice {
    pub(super) fn new() -> Result<Self, String> {
        let mut seed = [0; 8];
        getrandom::fill(&mut seed).map_err(|error| format!("取不到随机数：{error}"))?;
        Ok(Self(u64::from_le_bytes(seed)))
    }

    /// splitmix64
    fn roll(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub(super) fn below(&mut self, limit: usize) -> usize {
        (self.roll() % limit.max(1) as u64) as usize
    }

    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * (self.roll() >> 40) as f32 / (1_u64 << 24) as f32
    }
}

/// 色相 0..1、饱和度、亮度。
fn hsl(hue: f32, saturation: f32, light: f32) -> Color {
    let chroma = saturation * light.min(1.0 - light);
    [0.0, 8.0, 4.0].map(|offset| {
        let k = (offset + hue.rem_euclid(1.0) * 12.0) % 12.0;
        light - chroma * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    })
}

fn mix(a: Color, b: Color, at: f32) -> Color {
    let at = at.clamp(0.0, 1.0);
    [0, 1, 2].map(|part| a[part] + (b[part] - a[part]) * at)
}

/// 一张画:给 0..1 的位置,返回颜色。
type Art = Box<dyn Fn(f32, f32) -> Color>;

/// 左右对称的小怪物,像素画。
fn critter(dice: &mut Dice, back: Color, ink: Color, bright: Color) -> Art {
    const SIDE: usize = 10;
    let mut cells = [[0_u8; SIDE]; SIDE];
    for (y, line) in cells.iter_mut().enumerate().take(SIDE - 1).skip(1) {
        for x in 1..SIDE / 2 {
            // 中间密、边上稀,才像一个身体
            let edge = (x as f32 / 4.0).min(1.0) * if (3..=6).contains(&y) { 1.0 } else { 0.75 };
            let cell = u8::from(dice.between(0.0, 1.0) < edge * 0.95);
            line[x] = cell;
            line[SIDE - 1 - x] = cell;
        }
    }
    let (row, column) = (3 + dice.below(2), 2 + dice.below(2));
    for line in &mut cells[row - 1..=row + 1] {
        line[2..SIDE - 2].fill(1);
    }
    cells[row][column] = 2;
    cells[row][SIDE - 1 - column] = 2;
    Box::new(move |x, y| {
        let at = |value: f32| ((value * SIDE as f32) as usize).min(SIDE - 1);
        [back, ink, bright][usize::from(cells[at(y)][at(x)])]
    })
}

/// 夜空、月亮和一层层山。
fn hills(dice: &mut Dice, hue: f32) -> Art {
    let (top, low) = (hsl(hue, 0.55, 0.22), hsl(hue + 0.12, 0.7, 0.68));
    let moon = (dice.between(0.2, 0.8), dice.between(0.16, 0.38), dice.between(0.07, 0.15));
    let light = hsl(hue + 0.14, 0.8, 0.88);
    let layers: Vec<_> = (0..4)
        .map(|at| {
            let near = at as f32 / 3.0;
            let waves = [(); 3].map(|()| (dice.between(3.0, 14.0), dice.between(0.0, 6.3), dice.between(0.01, 0.045)));
            (0.48 + near * 0.32, waves, hsl(hue + 0.03 * near, 0.45, 0.46 - near * 0.34))
        })
        .collect();
    Box::new(move |x, y| {
        let mut color = mix(top, low, y / 0.7);
        if (x - moon.0).hypot(y - moon.1) < moon.2 {
            color = light;
        }
        for (height, waves, shade) in &layers {
            let ridge: f32 = waves.iter().map(|(rate, shift, size)| (x * rate + shift).sin() * size).sum();
            if y > height + ridge {
                color = *shade;
            }
        }
        color
    })
}

/// 错开的圆环。
fn rings(dice: &mut Dice, colors: [Color; 4]) -> Art {
    let (x0, y0) = (dice.between(0.25, 0.75), dice.between(0.25, 0.75));
    let (count, turn) = (dice.between(5.0, 10.0), dice.between(0.0, 6.3));
    let (split, order) = (1 + dice.below(4), dice.below(4));
    Box::new(move |x, y| {
        let angle = (y - y0).atan2(x - x0) + turn;
        let slice = (angle.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU * (split * 2) as f32) as usize;
        let ring = ((x - x0).hypot(y - y0) * count) as usize;
        colors[(ring + slice % 2 * 2 + order) % 4]
    })
}

/// 一格一个图形:方块、四分之一圆、圆、三角。
fn tiles(dice: &mut Dice, colors: [Color; 4]) -> Art {
    let side = 3 + dice.below(3);
    let cells: Vec<[usize; 4]> = (0..side * side)
        .map(|_| {
            let back = dice.below(4);
            [dice.below(4), dice.below(4), back, (back + 1 + dice.below(3)) % 4]
        })
        .collect();
    Box::new(move |x, y| {
        let (x, y) = (x * side as f32, y * side as f32);
        let (column, row) = ((x as usize).min(side - 1), (y as usize).min(side - 1));
        let [shape, turn, back, front] = cells[row * side + column];
        let (x, y) = (x - column as f32, y - row as f32);
        let (x, y) = [(x, y), (1.0 - y, x), (1.0 - x, 1.0 - y), (y, 1.0 - x)][turn];
        let inside = match shape {
            0 => x.hypot(y) < 1.0,
            1 => (x - 0.5).hypot(y - 0.5) < 0.38,
            2 => x + y < 1.0,
            _ => x < 0.5,
        };
        colors[if inside { front } else { back }]
    })
}

/// 有光影的星球,有的带环。
fn planet(dice: &mut Dice, hue: f32) -> Art {
    let sky = hsl(hue + 0.55, 0.5, 0.1);
    let (dark, light) = (hsl(hue, 0.65, 0.32), hsl(hue + 0.08, 0.8, 0.7));
    let ring = hsl(hue + 0.4, 0.6, 0.75);
    let (size, tilt) = (dice.between(0.24, 0.32), dice.between(-0.6, 0.6));
    let (bands, shift, has_ring) = (dice.between(12.0, 34.0), dice.between(0.0, 6.3), dice.below(3) > 0);
    let stars: Vec<_> =
        (0..26).map(|_| (dice.between(0.0, 1.0), dice.between(0.0, 1.0), dice.between(0.004, 0.011))).collect();
    Box::new(move |x, y| {
        let (x1, y1) = (x - 0.5, y - 0.5);
        let (u, v) = (x1 * tilt.cos() + y1 * tilt.sin(), y1 * tilt.cos() - x1 * tilt.sin());
        let around = u.hypot(v * 3.6) / size;
        let on_ring = has_ring && (1.3..1.62).contains(&around);
        let distance = u.hypot(v);
        if on_ring && (v > 0.0 || distance > size) {
            return ring;
        }
        if distance < size {
            let band = ((v * bands + (u * 9.0 + shift).sin() * 0.5 + shift).sin() * 0.5 + 0.5).round() * 0.35;
            let lit = (1.0 - (x1 + 0.35 * size).hypot(y1 + 0.35 * size) / (size * 1.5)).clamp(0.0, 1.0);
            return mix(dark, light, lit * 0.9 + band * 0.5);
        }
        if stars.iter().any(|(sx, sy, size)| (x - sx).hypot(y - sy) < *size) { [0.95; 3] } else { sky }
    })
}

fn paint(seed: u64, size: u32) -> Vec<u8> {
    let dice = &mut Dice(seed);
    let hue = dice.between(0.0, 1.0);
    // 邻近色或对比色,都比随便挑四个颜色好看
    let step = [0.06, 0.1, 0.33, 0.5][dice.below(4)];
    let colors =
        [hsl(hue, 0.6, 0.2), hsl(hue + step, 0.72, 0.52), hsl(hue + step * 2.0, 0.75, 0.7), hsl(hue + step, 0.5, 0.92)];
    let art = match dice.below(5) {
        0 => {
            let dark = dice.below(2) == 0;
            let (back, ink) = if dark { (colors[0], colors[2]) } else { (colors[3], colors[1]) };
            critter(dice, back, ink, if dark { colors[0] } else { [1.0; 3] })
        }
        1 => hills(dice, hue),
        2 => rings(dice, colors),
        3 => tiles(dice, colors),
        _ => planet(dice, hue),
    };
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    let fine = (size * SAMPLES) as f32;
    for y in 0..size {
        for x in 0..size {
            let mut sum = [0.0; 3];
            for sample in 0..SAMPLES * SAMPLES {
                let place = |at: u32, sample: u32| ((at * SAMPLES + sample) as f32 + 0.5) / fine;
                let color = art(place(x, sample % SAMPLES), place(y, sample / SAMPLES));
                sum.iter_mut().zip(color).for_each(|(sum, part)| *sum += part);
            }
            out.extend(sum.map(|part| (part / (SAMPLES * SAMPLES) as f32 * 255.0).round().clamp(0.0, 255.0) as u8));
            out.push(255);
        }
    }
    out
}

/// 画一张存进 `folder`。文件名是画面的指纹,已经有的就换一张画。
pub fn make(folder: &Path, size: u32, style: Style) -> Result<PathBuf, String> {
    for _ in 0..TRIES {
        let mut dice = Dice::new()?;
        let pixels = match style {
            Style::Chibi => chibi::paint(&mut dice, size)?,
            Style::Pattern => paint(dice.0, size),
        };
        let mut print = DefaultHasher::new();
        pixels.hash(&mut print);
        let path = folder.join(format!("{:016x}.png", print.finish()));
        if path.exists() {
            continue;
        }
        let image = Bitmap::from_rgba(size, size, pixels).ok_or("图片处理失败")?;
        let png = super::profile::to_png(&image)?;
        std::fs::write(&path, png).map_err(|error| format!("头像存不下来：{error}"))?;
        return Ok(path);
    }
    Err("画出来的都重复了".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_differ_and_open_again() {
        let folder = std::env::temp_dir().join(format!("steam-tools-art-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let styles = [Style::Chibi, Style::Pattern];
        let made: std::collections::BTreeSet<PathBuf> =
            (0..60).map(|at| make(&folder, 64, styles[at % 2]).unwrap()).collect();
        assert_eq!(made.len(), 60);
        for path in &made {
            assert_eq!(Bitmap::from_png(&std::fs::read(path).unwrap()).unwrap().size(), (64, 64));
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// 设了 STEAM_TOOLS_SHOTS 就存一版样张看效果。
    #[test]
    fn the_same_seed_paints_the_same() {
        assert!(paint(1, 32) == paint(1, 32) && paint(1, 32) != paint(2, 32));
        let Some(folder) = std::env::var_os("STEAM_TOOLS_SHOTS") else { return };
        sheet(&folder, "avatar-patterns.png", paint);
        sheet(&folder, "avatar-chibi.png", |seed, side| chibi::paint(&mut Dice(seed), side).unwrap());
    }

    fn sheet(folder: &std::ffi::OsStr, name: &str, paint: impl Fn(u64, u32) -> Vec<u8>) {
        let (across, side) = (8, 184);
        let mut sheet = vec![0; (across * side * across * side * 4) as usize];
        for at in 0..across * across {
            let picture = paint(u64::from(at) + 1000, side);
            for (row, line) in picture.chunks((side * 4) as usize).enumerate() {
                let y = at / across * side + row as u32;
                let start = ((y * across * side + at % across * side) * 4) as usize;
                sheet[start..start + line.len()].copy_from_slice(line);
            }
        }
        let sheet = Bitmap::from_rgba(across * side, across * side, sheet).unwrap();
        let png = crate::core::profile::to_png(&sheet).unwrap();
        std::fs::write(Path::new(folder).join(name), png).unwrap();
    }
}
