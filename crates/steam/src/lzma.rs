//! Valve 自定义的 LZMA 头:"LZMA" + 解压后大小 u32 + 压缩后大小 u32 + 5 字节属性,后面是数据。
//! 商店价目表和 Major 贴纸价格都用它。

use std::io::Cursor;

const HEADER: usize = 17;
/// 解压上限,防止坏数据占满内存(真实价目表远小于它)
const MAX_OUTPUT: u32 = 64 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum LzmaError {
    #[error("不是 Valve LZMA 数据")]
    NotValveLzma,
    #[error("解压后的数据过大({0} 字节)")]
    TooLarge(u32),
    #[error("解压失败:{0}")]
    Corrupt(String),
}

pub fn is_valve_lzma(raw: &[u8]) -> bool {
    raw.len() > HEADER && raw.starts_with(b"LZMA")
}

pub fn decompress(raw: &[u8]) -> Result<Vec<u8>, LzmaError> {
    if !is_valve_lzma(raw) {
        return Err(LzmaError::NotValveLzma);
    }
    let size = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
    if size > MAX_OUTPUT {
        return Err(LzmaError::TooLarge(size));
    }
    // 改写成标准 .lzma 头:5 字节属性 + 解压后大小 u64
    let mut standard = Vec::with_capacity(raw.len());
    standard.extend_from_slice(&raw[12..HEADER]);
    standard.extend_from_slice(&u64::from(size).to_le_bytes());
    standard.extend_from_slice(&raw[HEADER..]);

    let mut output = Vec::with_capacity(size as usize);
    lzma_rs::lzma_decompress(&mut Cursor::new(standard), &mut output)
        .map_err(|error| LzmaError::Corrupt(format!("{error:?}")))?;
    if output.len() != size as usize {
        return Err(LzmaError::Corrupt("长度和头里写的不一致".to_owned()));
    }
    Ok(output)
}
