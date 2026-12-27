//! GC 消息的封包:`消息号|协议位 (u32) + 头长度 (i32) + CMsgProtoBufHeader + 正文`,放在 CMsgGCClient.payload 里。

use std::io::{Read, Write};

use steam_vent_proto::enums_clientserver::EMsg;
use steam_vent_proto::protobuf::{self, Message};
use steam_vent_proto::steammessages_base::CMsgProtoBufHeader;
use steam_vent_proto::steammessages_clientserver_2::CMsgGCClient;
use steam_vent_proto::{RpcMessage, RpcMessageWithKind};

pub const CS2_APP_ID: u32 = 730;
pub const TF2_APP_ID: u32 = 440;

/// 能连 GC 的游戏。一个账号同一时间只能在其中一个里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Game {
    Cs2,
    Tf2,
}

impl Game {
    pub fn label(self) -> &'static str {
        match self {
            Self::Cs2 => "CS2",
            Self::Tf2 => "TF2",
        }
    }

    pub fn app_id(self) -> u32 {
        match self {
            Self::Cs2 => CS2_APP_ID,
            Self::Tf2 => TF2_APP_ID,
        }
    }
}

/// 没有对应任务时的 job id
pub const JOB_NONE: u64 = u64::MAX;

const PROTO_MASK: u32 = 0x8000_0000;
/// 非 protobuf 消息的固定头:版本 u16 + 目标 job u64 + 来源 job u64
const LEGACY_HEADER: usize = 18;

#[derive(Debug, thiserror::Error)]
pub enum GcError {
    #[error("GC 消息不完整")]
    Truncated,
    #[error("GC 消息解码失败:{0}")]
    Protobuf(#[from] protobuf::Error),
}

/// 收到的一条 GC 消息,正文还没解码。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GcPacket {
    pub app_id: u32,
    pub msg_type: u32,
    /// 回应的是哪个请求;没有时为 [`JOB_NONE`]
    pub job_target: u64,
    pub body: Vec<u8>,
}

/// 封一条发给 GC 的 protobuf 消息。
pub fn encode(app_id: u32, msg_type: u32, job_source: u64, body: &[u8]) -> Result<CMsgGCClient, GcError> {
    let mut header = CMsgProtoBufHeader::new();
    header.set_jobid_source(job_source);
    let header = header.write_to_bytes()?;
    let kind = msg_type | PROTO_MASK;

    let mut payload = Vec::with_capacity(8 + header.len() + body.len());
    payload.extend_from_slice(&kind.to_le_bytes());
    payload.extend_from_slice(&(header.len() as u32).to_le_bytes());
    payload.extend_from_slice(&header);
    payload.extend_from_slice(body);

    let mut message = CMsgGCClient::new();
    message.set_appid(app_id);
    message.set_msgtype(kind);
    message.set_payload(payload);
    Ok(message)
}

/// 拆一条 GC 发来的消息。
pub fn decode(message: &CMsgGCClient) -> Result<GcPacket, GcError> {
    let payload = message.payload();
    let kind = message.msgtype();
    let (job_target, body) = if kind & PROTO_MASK != 0 {
        let length = payload.get(4..8).ok_or(GcError::Truncated)?;
        let length = u32::from_le_bytes(length.try_into().map_err(|_| GcError::Truncated)?) as usize;
        let rest = &payload[8..];
        let header = rest.get(..length).ok_or(GcError::Truncated)?;
        let header = CMsgProtoBufHeader::parse_from_bytes(header)?;
        (header.jobid_target.unwrap_or(JOB_NONE), &rest[length..])
    } else {
        let job = payload.get(2..10).ok_or(GcError::Truncated)?;
        let job = u64::from_le_bytes(job.try_into().map_err(|_| GcError::Truncated)?);
        (job, payload.get(LEGACY_HEADER..).ok_or(GcError::Truncated)?)
    };
    Ok(GcPacket { app_id: message.appid(), msg_type: kind & !PROTO_MASK, job_target, body: body.to_vec() })
}

/// 发给 GC 的外层消息。
#[derive(Debug)]
pub struct ToGc(pub CMsgGCClient);

/// GC 发来的外层消息。
#[derive(Debug, Clone)]
pub struct FromGc(pub CMsgGCClient);

macro_rules! envelope {
    ($name:ident, $kind:ident) => {
        impl RpcMessageWithKind for $name {
            type KindEnum = EMsg;
            const KIND: EMsg = EMsg::$kind;
        }

        impl RpcMessage for $name {
            fn parse(reader: &mut dyn Read) -> protobuf::Result<Self> {
                CMsgGCClient::parse_from_reader(reader).map(Self)
            }

            fn write(&self, writer: &mut dyn Write) -> protobuf::Result<()> {
                self.0.write_to_writer(writer)
            }

            fn encode_size(&self) -> usize {
                self.0.compute_size() as usize
            }
        }
    };
}

envelope!(ToGc, k_EMsgClientToGC);
envelope!(FromGc, k_EMsgClientFromGC);
