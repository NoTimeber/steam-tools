//! 应用图标:人像的身体是一只工具箱(原创图形)。
//! 界面里用矢量画,窗口图标和 exe 图标用同一组形状光栅化(build.rs 也引用这个文件)。

/// 形状都画在 32×32 的格子里
pub const GRID: f32 = 32.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    /// 琥珀色底板
    Plate,
    /// 白色图案
    Mark,
}

/// 圆角矩形,上下两边的圆角可以不同
#[derive(Debug, Clone, Copy)]
pub struct Shape {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub top: f32,
    pub bottom: f32,
    pub ink: Ink,
}

const fn shape(x: f32, y: f32, w: f32, h: f32, top: f32, bottom: f32, ink: Ink) -> Shape {
    Shape { x, y, w, h, top, bottom, ink }
}

pub const PLATE_RGB: u32 = 0xd97706;
pub const MARK_RGB: u32 = 0xffffff;

/// 从下往上叠
pub const SHAPES: [Shape; 6] = [
    shape(0.0, 0.0, 32.0, 32.0, 9.0, 9.0, Ink::Plate),
    // 头
    shape(11.75, 5.0, 8.5, 8.5, 4.25, 4.25, Ink::Mark),
    // 肩膀和箱体
    shape(6.0, 15.0, 20.0, 12.0, 6.5, 2.5, Ink::Mark),
    // 箱盖的缝
    shape(6.0, 20.0, 20.0, 1.5, 0.0, 0.0, Ink::Plate),
    // 锁扣
    shape(12.75, 18.0, 6.5, 5.5, 1.75, 1.75, Ink::Plate),
    shape(14.25, 19.25, 3.5, 3.0, 0.75, 0.75, Ink::Mark),
];

impl Shape {
    #[allow(dead_code)]
    fn contains(&self, px: f32, py: f32) -> bool {
        let (left, top) = (px - self.x, py - self.y);
        let (right, bottom) = (self.w - left, self.h - top);
        if left < 0.0 || top < 0.0 || right < 0.0 || bottom < 0.0 {
            return false;
        }
        let radius = if top < self.h / 2.0 { self.top } else { self.bottom };
        let (dx, dy) = (radius - left.min(right), radius - top.min(bottom));
        dx <= 0.0 || dy <= 0.0 || dx * dx + dy * dy <= radius * radius
    }
}

/// 画成 size×size 的 RGBA(每个像素 8×8 次采样抗锯齿)
#[allow(dead_code)]
pub fn rasterize(size: u32) -> Vec<u8> {
    const SAMPLES: u32 = 8;
    let step = GRID / (size * SAMPLES) as f32;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut hits) = ([0u32; 3], 0u32);
            for sample in 0..SAMPLES * SAMPLES {
                let px = ((x * SAMPLES + sample % SAMPLES) as f32 + 0.5) * step;
                let py = ((y * SAMPLES + sample / SAMPLES) as f32 + 0.5) * step;
                if let Some(shape) = SHAPES.iter().rev().find(|shape| shape.contains(px, py)) {
                    let rgb = if shape.ink == Ink::Plate { PLATE_RGB } else { MARK_RGB };
                    for (total, shift) in sum.iter_mut().zip([16, 8, 0]) {
                        *total += rgb >> shift & 0xff;
                    }
                    hits += 1;
                }
            }
            out.extend(sum.map(|total| if hits == 0 { 0 } else { (total / hits) as u8 }));
            out.push((hits * 255 / (SAMPLES * SAMPLES)) as u8);
        }
    }
    out
}
