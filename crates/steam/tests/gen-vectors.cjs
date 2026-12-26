// 用 Node 版工具箱依赖的 GC 库编码一批编造的消息,给 gc_vectors.rs 核对。只用假数据,不联网、不读账号。
// 用法:node gen-vectors.cjs <steam-tools 目录> <输出 json>
const {createRequire} = require('node:module');
const {join, resolve} = require('node:path');
const {writeFileSync} = require('node:fs');

(async () => {
	const req = createRequire(join(resolve(process.argv[2]), 'package.json'));
	const hex = bytes => Buffer.from(bytes).toString('hex');
	const enc = (type, body) => type.encode(body).finish();
	const base = req('steam-user/protobufs/generated/_load.js');
	const out = {};

	// 先只加载 CS2 的库:TF2 的库会覆盖同名类型
	const cs2 = req('globaloffensive/protobufs/generated/_load');
	const items = [{item_def_id: 5409, quantity: 3, cost_in_local_currency: 1234, purchase_type: 1}];
	out.cs2_get_user_data = hex(enc(cs2.CMsgStoreGetUserData, {price_sheet_version: 0, currency: 23}));
	out.cs2_purchase_init = hex(enc(cs2.CMsgGCStorePurchaseInit, {country: 'CN', language: 6, currency: 23, line_items: items}));
	out.cs2_purchase_init_response = hex(enc(cs2.CMsgGCStorePurchaseInitResponse, {result: 1, txn_id: '76543210987654321'}));
	out.cs2_purchase_finalize = hex(enc(cs2.CMsgGCStorePurchaseFinalize, {txn_id: '76543210987654321'}));
	out.cs2_use_item = hex(enc(cs2.CMsgUseItem, {item_id: '40000000001'}));
	const operation = enc(cs2.CSOAccountSeasonalOperation, {season_value: 13, redeemable_balance: 250});
	const item = enc(cs2.CSOEconItem, {id: '40000000001', account_id: 42, inventory: 7, def_index: 5409, quantity: 1, attribute: [{def_index: 268, value_bytes: Buffer.from([100, 0, 0, 0])}]});
	out.cs2_so_cache = hex(enc(cs2.CMsgSOCacheSubscribed, {version: '9', objects: [{type_id: 41, object_data: [operation]}, {type_id: 1, object_data: [item]}]}));

	const tf2 = req('tf2/protobufs/generated/_load');
	out.tf2_purchase_init = hex(enc(tf2.CMsgGCStorePurchaseInit, {country: 'US', language: 0, currency: 1, line_items: [{item_def_id: 5021, quantity: 2, cost_in_local_currency: 249, purchase_type: 0}]}));
	out.tf2_item = hex(enc(tf2.CSOEconItem, {id: '9000000001', def_index: 5021, quality: 6, level: 5}));

	// 封包:和 steam-user 的 sendToGC 一样
	const header = Buffer.from(enc(base.CMsgProtoBufHeader, {jobid_source: '77'}));
	const prefix = Buffer.alloc(8);
	prefix.writeUInt32LE((2500 | 0x80000000) >>> 0, 0);
	prefix.writeInt32LE(header.length, 4);
	out.envelope_payload = hex(Buffer.concat([prefix, header, Buffer.from(out.cs2_get_user_data, 'hex')]));

	// 价格表:编码后按 Valve 的头压缩
	const protobuf = req('protobufjs');
	const sheetType = protobuf.parse(`syntax = "proto2";
		message Sheet { message Entry { optional fixed64 key = 1; optional uint32 cost = 2; optional sint32 trend = 3; optional uint32 low = 4; optional uint32 high = 5; }
		optional uint32 version = 1; repeated Entry entries = 2; }
		message Sub { optional uint32 defidx = 1; optional uint64 psid = 2; optional uint32 upnext = 3; optional uint32 gctime = 4; optional bytes payload = 5; }`, {keepCase: true}).root;
	const key = id => ((0xFn << 60n) | (BigInt(id) << 16n) | 1209n).toString();
	const entries = Array.from({length: 40}, (_, i) => ({key: key(9000 + i), cost: 40 + i, trend: -60000, low: 40 + i, high: 100 + i}));
	const sheet = Buffer.from(enc(sheetType.lookupType('Sheet'), sheetType.lookupType('Sheet').fromObject({version: 1, entries})));
	const alone = await new Promise(done => req('lzma-native').LZMA().compress(sheet, 6, done));
	const valve = Buffer.alloc(12);
	valve.write('LZMA', 0, 'ascii');
	valve.writeUInt32LE(sheet.length, 4);
	valve.writeUInt32LE(alone.length - 13, 8);
	const payload = Buffer.concat([valve, alone.subarray(0, 5), alone.subarray(13)]);
	const sub = sheetType.lookupType('Sub');
	out.volatile_response = hex(enc(sub, sub.fromObject({defidx: 5416, psid: '5', gctime: 1, payload})));
	out.volatile_request = hex(enc(sub, {defidx: 5416}));

	writeFileSync(process.argv[3], JSON.stringify(out, null, '\t') + '\n');
	console.log(Object.keys(out).length, 'vectors');
})().catch(error => { console.error(error); process.exit(1); });
