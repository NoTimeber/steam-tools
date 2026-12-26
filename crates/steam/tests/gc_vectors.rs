//! 和 Node 版的 GC 库逐字节核对。样本由 gen-vectors.cjs 生成,全是编造的数据。

use std::sync::LazyLock;

use steam::{gc, lzma, volatile};
use steam_vent_proto::protobuf::Message;
use steam_vent_proto::{csgo, tf2};

static VECTORS: LazyLock<serde_json::Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("vectors.json")).unwrap());

fn vector(name: &str) -> Vec<u8> {
    let hex = VECTORS[name].as_str().unwrap_or_else(|| panic!("没有样本 {name}"));
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
}

#[test]
fn cs2_store_requests_match() {
    let mut data = csgo::base_gcmessages::CMsgStoreGetUserData::new();
    data.set_price_sheet_version(0);
    data.set_currency(23);
    assert_eq!(data.write_to_bytes().unwrap(), vector("cs2_get_user_data"));

    let mut line = csgo::base_gcmessages::CGCStorePurchaseInit_LineItem::new();
    line.set_item_def_id(5409);
    line.set_quantity(3);
    line.set_cost_in_local_currency(1234);
    line.set_purchase_type(1);
    let mut init = csgo::base_gcmessages::CMsgGCStorePurchaseInit::new();
    init.set_country("CN".to_owned());
    init.set_language(6);
    init.set_currency(23);
    init.line_items.push(line);
    assert_eq!(init.write_to_bytes().unwrap(), vector("cs2_purchase_init"));

    let mut finalize = csgo::base_gcmessages::CMsgGCStorePurchaseFinalize::new();
    finalize.set_txn_id(76543210987654321);
    assert_eq!(finalize.write_to_bytes().unwrap(), vector("cs2_purchase_finalize"));

    let mut use_item = csgo::base_gcmessages::CMsgUseItem::new();
    use_item.set_item_id(40000000001);
    assert_eq!(use_item.write_to_bytes().unwrap(), vector("cs2_use_item"));
}

#[test]
fn cs2_replies_decode() {
    let reply =
        csgo::base_gcmessages::CMsgGCStorePurchaseInitResponse::parse_from_bytes(&vector("cs2_purchase_init_response"))
            .unwrap();
    assert_eq!((reply.result(), reply.txn_id()), (1, 76543210987654321));

    let cache = csgo::gcsdk_gcmessages::CMsgSOCacheSubscribed::parse_from_bytes(&vector("cs2_so_cache")).unwrap();
    let object = |kind: i32| cache.objects.iter().find(|o| o.type_id() == kind).unwrap().object_data[0].clone();
    let operation = csgo::cstrike15_gcmessages::CSOAccountSeasonalOperation::parse_from_bytes(&object(41)).unwrap();
    assert_eq!((operation.season_value(), operation.redeemable_balance()), (13, 250));
    let item = csgo::base_gcmessages::CSOEconItem::parse_from_bytes(&object(1)).unwrap();
    assert_eq!((item.id(), item.def_index()), (40000000001, 5409));
    assert_eq!(item.attribute[0].value_bytes(), [100, 0, 0, 0]);
}

#[test]
fn tf2_messages_match() {
    let mut line = tf2::base_gcmessages::CGCStorePurchaseInit_LineItem::new();
    line.set_item_def_id(5021);
    line.set_quantity(2);
    line.set_cost_in_local_currency(249);
    line.set_purchase_type(0);
    let mut init = tf2::base_gcmessages::CMsgGCStorePurchaseInit::new();
    init.set_country("US".to_owned());
    init.set_language(0);
    init.set_currency(1);
    init.line_items.push(line);
    assert_eq!(init.write_to_bytes().unwrap(), vector("tf2_purchase_init"));

    let item = tf2::base_gcmessages::CSOEconItem::parse_from_bytes(&vector("tf2_item")).unwrap();
    assert_eq!((item.id(), item.def_index(), item.quality()), (9000000001, 5021, 6));
}

#[test]
fn envelope_matches_and_round_trips() {
    let body = vector("cs2_get_user_data");
    let message = gc::encode(gc::CS2_APP_ID, 2500, 77, &body).unwrap();
    assert_eq!(message.payload(), vector("envelope_payload"));

    let packet = gc::decode(&message).unwrap();
    assert_eq!((packet.app_id, packet.msg_type, packet.job_target), (730, 2500, gc::JOB_NONE));
    assert_eq!(packet.body, body);
}

#[test]
fn truncated_envelope_is_an_error() {
    let mut message = gc::encode(gc::CS2_APP_ID, 2500, 77, &[]).unwrap();
    for length in 0..message.payload().len() {
        let mut short = message.clone();
        short.set_payload(message.payload()[..length].to_vec());
        assert!(gc::decode(&short).is_err(), "长度 {length}");
    }
    message.set_msgtype(2500);
    message.set_payload(vec![0; 17]);
    assert!(gc::decode(&message).is_err());
}

#[test]
fn major_sticker_prices_decode() {
    assert_eq!(volatile::ShopSubscribe::request(5416).unwrap(), vector("volatile_request"));

    let reply = volatile::ShopSubscribe::parse(&vector("volatile_response")).unwrap();
    assert_eq!(reply.defidx, 5416);
    let entries = volatile::parse_price_sheet(&lzma::decompress(&reply.payload).unwrap()).unwrap();
    assert_eq!(entries.len(), 40);
    let last = &entries[39];
    assert_eq!(last.sticker_id(), Some(9039));
    assert_eq!((last.cost, last.trend, last.low, last.high), (79, -60000, 79, 139));
}

#[test]
fn bad_lzma_is_an_error() {
    assert!(lzma::decompress(b"not lzma").is_err());
    let mut huge = b"LZMA".to_vec();
    huge.extend_from_slice(&u32::MAX.to_le_bytes());
    huge.extend_from_slice(&[0; 20]);
    assert!(lzma::decompress(&huge).is_err());
}
