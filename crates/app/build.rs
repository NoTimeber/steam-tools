//! 生成 exe 图标,和程序信息一起写进 exe。

#[path = "src/logo.rs"]
#[allow(dead_code)]
mod logo;

use std::path::Path;

const SIZES: [u32; 6] = [16, 24, 32, 48, 64, 256];

fn main() {
    println!("cargo::rerun-if-changed=src/logo.rs");
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    let icon = Path::new(&std::env::var("OUT_DIR").unwrap()).join("app.ico");
    std::fs::write(&icon, ico()).unwrap();
    winresource::WindowsResource::new()
        .set_icon(icon.to_str().unwrap())
        .set("ProductName", "Steam 工具台")
        .set("FileDescription", "Steam 工具台")
        .set_language(0x0804)
        .compile()
        .unwrap();
}

/// 每个尺寸一张 32 位位图(ICO 里的 DIB:自下而上的 BGRA,后面跟 1 位掩码)
fn ico() -> Vec<u8> {
    let images = SIZES.map(|size| {
        let mut dib = Vec::new();
        for value in [40, size, size * 2, 1 | (32 << 16), 0, 0, 0, 0, 0, 0] {
            dib.extend_from_slice(&value.to_le_bytes());
        }
        let rgba = logo::rasterize(size);
        for row in rgba.chunks_exact(size as usize * 4).rev() {
            for pixel in row.as_chunks::<4>().0 {
                dib.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
            }
        }
        // 透明度在 alpha 里,掩码全 0
        dib.resize(dib.len() + (size.div_ceil(32) * 4 * size) as usize, 0);
        dib
    });
    let mut out = vec![0, 0, 1, 0, SIZES.len() as u8, 0];
    let mut offset = 6 + 16 * SIZES.len();
    for (size, image) in SIZES.iter().zip(&images) {
        // 256 记作 0
        out.extend_from_slice(&[*size as u8, *size as u8, 0, 0, 1, 0, 32, 0]);
        out.extend_from_slice(&(image.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += image.len();
    }
    out.extend(images.concat());
    out
}
