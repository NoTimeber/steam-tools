//! Major 贴纸价格(VolatileShopSubscribe,9228)。steam-vent 的消息定义里还没有这两个消息,自己解码。

use steam_vent_proto::protobuf::{self, CodedInputStream, CodedOutputStream, rt};

pub const VOLATILE_SHOP_SUBSCRIBE: u32 = 9228;
/// 贴纸物品的 defindex(价格键的低 16 位)
const STICKER_DEF_INDEX: u64 = 1209;

/// CMsgVolatileShopSubscribe 里用到的字段。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShopSubscribe {
    /// 容器编号
    pub defidx: u32,
    /// 价格表,Valve LZMA 压缩
    pub payload: Vec<u8>,
}

impl ShopSubscribe {
    /// 订阅请求:只带容器编号。
    pub fn request(defidx: u32) -> protobuf::Result<Vec<u8>> {
        let mut out = Vec::new();
        let mut stream = CodedOutputStream::vec(&mut out);
        stream.write_uint32(1, defidx)?;
        stream.flush()?;
        drop(stream);
        Ok(out)
    }

    pub fn parse(bytes: &[u8]) -> protobuf::Result<Self> {
        let mut message = Self::default();
        let mut input = CodedInputStream::from_bytes(bytes);
        while let Some(tag) = input.read_raw_tag_or_eof()? {
            match tag {
                8 => message.defidx = input.read_uint32()?,
                42 => message.payload = input.read_bytes()?,
                _ => rt::skip_field_for_tag(tag, &mut input)?,
            }
        }
        Ok(message)
    }
}

/// 一条价格。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PriceEntry {
    pub key: u64,
    /// 现价(枚)
    pub cost: u32,
    /// 折扣,千分之一百分点(-60000 = -60%)
    pub trend: i32,
    pub low: u32,
    /// 原价(枚)
    pub high: u32,
}

impl PriceEntry {
    /// 印花编号;不是贴纸时为 None。键 = 0xF<<60 | 印花编号<<16 | 1209。
    pub fn sticker_id(&self) -> Option<u32> {
        (self.key >> 60 == 0xF && self.key & 0xFFFF == STICKER_DEF_INDEX).then_some((self.key >> 16) as u32)
    }
}

/// 解码解压后的 CMsgVolatileContainerPricesheet。
pub fn parse_price_sheet(bytes: &[u8]) -> protobuf::Result<Vec<PriceEntry>> {
    let mut entries = Vec::new();
    let mut input = CodedInputStream::from_bytes(bytes);
    while let Some(tag) = input.read_raw_tag_or_eof()? {
        if tag == 18 {
            entries.push(parse_entry(&input.read_bytes()?)?);
        } else {
            rt::skip_field_for_tag(tag, &mut input)?;
        }
    }
    Ok(entries)
}

fn parse_entry(bytes: &[u8]) -> protobuf::Result<PriceEntry> {
    let mut entry = PriceEntry::default();
    let mut input = CodedInputStream::from_bytes(bytes);
    while let Some(tag) = input.read_raw_tag_or_eof()? {
        match tag {
            9 => entry.key = input.read_fixed64()?,
            16 => entry.cost = input.read_uint32()?,
            24 => entry.trend = input.read_sint32()?,
            32 => entry.low = input.read_uint32()?,
            40 => entry.high = input.read_uint32()?,
            _ => rt::skip_field_for_tag(tag, &mut input)?,
        }
    }
    Ok(entry)
}
