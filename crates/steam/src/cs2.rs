//! CS2 GC:进游戏打招呼的消息,和从它推来的物品里取磨损、模板、交易冷却。

use std::collections::HashMap;

use steam_vent_proto::csgo::base_gcmessages::CSOEconItem;
use steam_vent_proto::csgo::gcsdk_gcmessages::{
    CMsgClientHello, CMsgClientWelcome, CMsgConnectionStatus, CMsgSOMultipleObjects, CMsgSOSingleObject,
};
use steam_vent_proto::protobuf::{self, Message};

use crate::gc::GcPacket;

const SO_CREATE: u32 = 21;
const SO_UPDATE: u32 = 22;
const SO_DESTROY: u32 = 23;
const SO_UPDATE_MULTIPLE: u32 = 26;
pub const WELCOME: u32 = 4004;
pub const HELLO: u32 = 4006;
pub const GOODBYE: u32 = 4008;
const CONNECTION_STATUS: u32 = 4009;
const LOGON_FATAL: u32 = 9187;

/// 共享对象里的“物品”类
const ITEM_TYPE: i32 = 1;
const VERSION: u32 = 2_000_244;

const ATTRIBUTE_SEED: u32 = 7;
const ATTRIBUTE_WEAR: u32 = 8;
const ATTRIBUTE_TRADABLE_AFTER: u32 = 75;

/// 一件物品里社区库存没有(或不准)的部分。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Extra {
    pub wear: Option<f32>,
    pub seed: Option<u32>,
    /// 交易冷却到什么时候(秒)
    pub tradable_after: Option<i64>,
}

impl Extra {
    /// 三样都没有的不用记。
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

pub type Extras = HashMap<u64, Extra>;

/// GC 发来的变化。
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// 连上了,带着全部物品
    Connected(Extras),
    Put(u64, Extra),
    Removed(u64),
    /// GC 那边断了,要重新打招呼
    Lost,
    /// GC 不让进
    Refused(String),
}

pub fn hello() -> Result<Vec<u8>, protobuf::Error> {
    let mut hello = CMsgClientHello::new();
    hello.set_version(VERSION);
    hello.set_client_session_need(0);
    hello.set_client_launcher(0);
    hello.set_steam_launcher(0);
    hello.write_to_bytes()
}

fn item_of(data: &[u8]) -> Result<(u64, Extra), protobuf::Error> {
    let item = CSOEconItem::parse_from_bytes(data)?;
    let value = |index: u32| -> Option<[u8; 4]> {
        let found = item.attribute.iter().find(|attribute| attribute.def_index() == index)?;
        found.value_bytes().get(..4)?.try_into().ok()
    };
    let extra = Extra {
        wear: value(ATTRIBUTE_WEAR).map(f32::from_le_bytes).filter(|wear| (0.0..=1.0).contains(wear)),
        seed: value(ATTRIBUTE_SEED).map(|bytes| f32::from_le_bytes(bytes) as u32),
        tradable_after: value(ATTRIBUTE_TRADABLE_AFTER).map(|bytes| i64::from(u32::from_le_bytes(bytes))),
    };
    Ok((item.id(), extra))
}

/// 看一条 GC 消息带来什么变化;无关的消息返回空。
pub fn read(packet: &GcPacket) -> Result<Vec<Change>, protobuf::Error> {
    let body = &packet.body;
    let put = |data: &[u8]| item_of(data).map(|(id, extra)| Change::Put(id, extra));
    Ok(match packet.msg_type {
        WELCOME => {
            let welcome = CMsgClientWelcome::parse_from_bytes(body)?;
            let mut extras = Extras::new();
            let objects = welcome.outofdate_subscribed_caches.iter().flat_map(|cache| &cache.objects);
            for data in objects.filter(|kind| kind.type_id() == ITEM_TYPE).flat_map(|kind| &kind.object_data) {
                let (id, extra) = item_of(data)?;
                if !extra.is_empty() {
                    extras.insert(id, extra);
                }
            }
            vec![Change::Connected(extras)]
        }
        SO_CREATE | SO_UPDATE | SO_DESTROY => {
            let object = CMsgSOSingleObject::parse_from_bytes(body)?;
            if object.type_id() != ITEM_TYPE {
                return Ok(Vec::new());
            }
            if packet.msg_type == SO_DESTROY {
                vec![Change::Removed(item_of(object.object_data())?.0)]
            } else {
                vec![put(object.object_data())?]
            }
        }
        SO_UPDATE_MULTIPLE => {
            let objects = CMsgSOMultipleObjects::parse_from_bytes(body)?;
            let items = objects.objects_modified.iter().filter(|object| object.type_id() == ITEM_TYPE);
            items.map(|object| put(object.object_data())).collect::<Result<_, _>>()?
        }
        CONNECTION_STATUS => {
            // 0 是“有会话”
            let status = CMsgConnectionStatus::parse_from_bytes(body)?.status.map_or(0, |status| status.value());
            if status == 0 { Vec::new() } else { vec![Change::Lost] }
        }
        LOGON_FATAL => {
            use steam_vent_proto::csgo::cstrike15_gcmessages::CMsgGCCStrike15_v2_ClientLogonFatalError as Fatal;
            let error = Fatal::parse_from_bytes(body)?;
            let text = if error.message().is_empty() { error.errorcode().to_string() } else { error.message().into() };
            vec![Change::Refused(text)]
        }
        _ => Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use steam_vent_proto::csgo::base_gcmessages::CSOEconItemAttribute;
    use steam_vent_proto::csgo::gcsdk_gcmessages::{CMsgSOCacheSubscribed, cmsg_socache_subscribed::SubscribedType};

    use super::*;

    fn item(id: u64, attributes: &[(u32, [u8; 4])]) -> Vec<u8> {
        let mut item = CSOEconItem::new();
        item.set_id(id);
        for (index, bytes) in attributes {
            let mut attribute = CSOEconItemAttribute::new();
            attribute.set_def_index(*index);
            attribute.set_value_bytes(bytes.to_vec());
            item.attribute.push(attribute);
        }
        item.write_to_bytes().unwrap()
    }

    fn packet(msg_type: u32, message: &impl Message) -> GcPacket {
        GcPacket { app_id: 730, msg_type, job_target: 0, body: message.write_to_bytes().unwrap() }
    }

    #[test]
    fn welcome_lists_items_with_their_extras() {
        let skin = item(5, &[(7, 661_f32.to_le_bytes()), (8, 0.25_f32.to_le_bytes()), (75, 1000_u32.to_le_bytes())]);
        let mut items = SubscribedType::new();
        items.set_type_id(1);
        items.object_data = vec![skin, item(6, &[])];
        let mut other = SubscribedType::new();
        other.set_type_id(41);
        other.object_data = vec![vec![1, 2, 3]];
        let mut cache = CMsgSOCacheSubscribed::new();
        cache.objects = vec![other, items];
        let mut welcome = CMsgClientWelcome::new();
        welcome.outofdate_subscribed_caches.push(cache);

        let extra = Extra { wear: Some(0.25), seed: Some(661), tradable_after: Some(1000) };
        assert_eq!(read(&packet(WELCOME, &welcome)).unwrap(), [Change::Connected(Extras::from([(5, extra)]))]);
    }

    #[test]
    fn later_changes_are_followed() {
        let mut object = CMsgSOSingleObject::new();
        object.set_type_id(1);
        object.set_object_data(item(7, &[(8, 0.5_f32.to_le_bytes())]));
        let extra = Extra { wear: Some(0.5), ..Extra::default() };
        assert_eq!(read(&packet(SO_CREATE, &object)).unwrap(), [Change::Put(7, extra)]);
        assert_eq!(read(&packet(SO_DESTROY, &object)).unwrap(), [Change::Removed(7)]);
        object.set_type_id(2);
        assert_eq!(read(&packet(SO_UPDATE, &object)).unwrap(), []);
    }
}
