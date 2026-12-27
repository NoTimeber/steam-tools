//! 应用图标:一叠账号卡片(原创图形)。
//! 界面里用矢量画,窗口图标和 exe 图标用同一组形状光栅化(build.rs 也引用这个文件)。

/// 形状都画在 64×64 的格子里
pub const GRID: f32 = 64.0;

/// 底板的圆角
pub const PLATE_RADIUS: f32 = 15.0;
/// 底板从左上到右下的渐变
pub const PLATE_RGB: [u32; 2] = [0x6366f1, 0x2563eb];

/// 圆角矩形
#[derive(Debug, Clone, Copy)]
pub struct Shape {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub radius: f32,
    pub rgb: u32,
    pub alpha: f32,
}

const fn shape(x: f32, y: f32, w: f32, h: f32, radius: f32, rgb: u32, alpha: f32) -> Shape {
    Shape { x, y, w, h, radius, rgb, alpha }
}

/// 底板上的图案,从下往上叠
pub const SHAPES: [Shape; 6] = [
    // 后面两张卡片
    shape(20.0, 11.0, 24.0, 20.0, 5.0, 0xffffff, 0.35),
    shape(15.5, 17.0, 33.0, 24.0, 6.0, 0xffffff, 0.6),
    // 最前面的卡片:头像和两行字
    shape(11.0, 24.0, 42.0, 29.0, 7.0, 0xffffff, 1.0),
    shape(17.0, 33.0, 11.0, 11.0, 5.5, 0x4f46e5, 1.0),
    shape(32.0, 33.0, 14.0, 4.0, 2.0, 0x4f46e5, 1.0),
    shape(32.0, 40.5, 9.0, 4.0, 2.0, 0xa5b4fc, 1.0),
];

impl Shape {
    #[allow(dead_code)]
    fn contains(&self, px: f32, py: f32) -> bool {
        let (left, top) = (px - self.x, py - self.y);
        let (right, bottom) = (self.w - left, self.h - top);
        if left < 0.0 || top < 0.0 || right < 0.0 || bottom < 0.0 {
            return false;
        }
        let (dx, dy) = (self.radius - left.min(right), self.radius - top.min(bottom));
        dx <= 0.0 || dy <= 0.0 || dx * dx + dy * dy <= self.radius * self.radius
    }
}

fn channels(rgb: u32) -> [f32; 3] {
    [16, 8, 0].map(|shift| (rgb >> shift & 0xff) as f32)
}

fn mix(from: [f32; 3], to: [f32; 3], amount: f32) -> [f32; 3] {
    std::array::from_fn(|i| from[i] + (to[i] - from[i]) * amount)
}

/// 画成 size×size 的 RGBA(每个像素 8×8 次采样抗锯齿)
#[allow(dead_code)]
pub fn rasterize(size: u32) -> Vec<u8> {
    const SAMPLES: u32 = 8;
    let step = GRID / (size * SAMPLES) as f32;
    let plate = shape(0.0, 0.0, GRID, GRID, PLATE_RADIUS, 0, 1.0);
    let [from, to] = PLATE_RGB.map(channels);
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut hits) = ([0.0f32; 3], 0u32);
            for sample in 0..SAMPLES * SAMPLES {
                let px = ((x * SAMPLES + sample % SAMPLES) as f32 + 0.5) * step;
                let py = ((y * SAMPLES + sample / SAMPLES) as f32 + 0.5) * step;
                if !plate.contains(px, py) {
                    continue;
                }
                let mut color = mix(from, to, (px + py) / (GRID * 2.0));
                for shape in SHAPES.iter().filter(|shape| shape.contains(px, py)) {
                    color = mix(color, channels(shape.rgb), shape.alpha);
                }
                for (total, value) in sum.iter_mut().zip(color) {
                    *total += value;
                }
                hits += 1;
            }
            out.extend(sum.map(|total| (total / hits.max(1) as f32).round() as u8));
            out.push((hits * 255 / (SAMPLES * SAMPLES)) as u8);
        }
    }
    out
}
