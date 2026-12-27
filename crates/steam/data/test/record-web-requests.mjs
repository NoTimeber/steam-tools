// 让网页版在本机空跑一遍买游戏和内购,把它要发给 Steam 的请求原样记到 web-requests.json,给 Rust 测试对照。
// 不联网:网页请求和 Steam 连接都是假的,账号也是编的。
// 用法:node record-web-requests.mjs <网页版目录> <临时目录>
import {createRequire} from 'node:module';
import {writeFileSync, mkdirSync} from 'node:fs';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
const [webDir, workDir] = process.argv.slice(2);
const web = path.resolve(webDir) + path.sep;
const imp = p => import(pathToFileURL(web + p).href);
const require = createRequire(web + 'package.json');
await imp('src/steam/gc-libs.ts').catch(e => console.log('gc-libs', e.message));
const {createStoreCheckout} = await imp('src/buygame/checkout.ts');
const {createStoreGc} = await imp('src/purchase/store-gc.ts');
const {createMajorTokens} = await imp('src/purchase/major-tokens.ts');
const {installMicroTxnHooks} = await imp('src/steam/microtxn.ts');
const {microTxnAuthRequestBody} = require('./test/support/binary-kv.cjs');
const SteamUser = require('steam-user');
const SteamID = require('steamid');
const Tf2 = require('tf2'), Csgo = require('globaloffensive');

// ---- 买游戏 ----
const http = [];
const answers = {
	ajaxgetasyncconfig: {data: {webapi_token: 'TOK+/='}},
	CreateNewShoppingCart: {response: {gidshoppingcart: '555'}},
	AddPackages: {response: {contents: {lineitems: [{packageid: 10}, {packageid: 20}]}}},
	ValidateCart: {response: {estimated_totals: {subtotal: {amount_in_cents: '1999'}, wallet_balance: {amount_in_cents: '5000'}}}},
	inittransaction: {success: 1, transid: '9001'},
	getfinalprice: {success: 1, base: '1999', discount: 500, tax: 0, currencycode: 23},
	finalizetransaction: {success: 22},
	transactionstatus: {success: 1, purchaseresultdetail: 0}
};
const price = id => ({success: true, data: {name: 'x', apps: [{id: 730}], price: {final: id * 100, currency: 'CNY', discount_percent: 0}}});
const fakeFetch = async (url, init = {}) => {
	url = String(url);
	http.push({method: init.method || 'GET', url, headers: init.headers || {}, body: init.body || ''});
	const body = url.includes('packagedetails') ? {10: price(10), 20: price(20)} : answers[Object.keys(answers).find(k => url.includes(k))];
	return new Response(JSON.stringify(body));
};
await createStoreCheckout({fetch: fakeFetch, sleep: async () => {}}).purchasePackages({
	cookies: ['steamLoginSecure=7656%7C%7Cabc', 'sessionid=0123456789abcdef01234567'], packageIds: [10, 20], country: 'CN', currency: 23, dryRun: false
});

// ---- 内购 ----
installMicroTxnHooks(SteamUser);
const frames = {};
function newClient(list) {
	const client = new SteamUser({autoRelogin: false});
	client.steamID = new SteamID('76561197960265729');
	client._sessionID = 4242;
	client._connection = {connectionType: 'WS', connectionId: 1, send: buffer => { list.push(Buffer.from(buffer)); client.onSent?.(Buffer.from(buffer)); }, end() {}};
	client.webLogOn = () => {};
	return client;
}
const ORDER = '77', TRANS = '18446744073709551000';
function plain(msg, target, body) {
	const h = Buffer.alloc(36);
	h.writeUInt32LE(msg, 0); h[4] = 36; h.writeUInt16LE(2, 5);
	h.writeBigUInt64LE(target, 7); h.writeBigUInt64LE(0xffffffffffffffffn, 15); h[23] = 239;
	h.writeBigUInt64LE(76561197960265729n, 24); h.writeInt32LE(4242, 32);
	return Buffer.concat([h, body]);
}
const incoming = {};
const sheet = require('zlib').gunzipSync(require('fs').readFileSync(new URL('tf2-sheet.bkv.gz', import.meta.url)));
const cases = {
	cs2_usd: {game: 'cs2', iso: 'USD', wallet: 1, store: 1, country: 'US', items: [[1200, 3, 199]]},
	cs2_chf: {game: 'cs2', iso: 'CHF', wallet: 4, store: 4, country: 'CH', items: [[1200, 2, 155], [1203, 1, 90]]},
	cs2_uyu: {game: 'cs2', iso: 'UYU', wallet: 41, store: 41, country: 'UY', items: [[1200, 1, 8000]]},
	tf2_cny: {game: 'tf2', iso: 'CNY', wallet: 23, store: 25, country: 'CN', items: [[5021, 20, 1700]]},
	tf2_usd: {game: 'tf2', iso: 'USD', wallet: 1, store: 1, country: 'US', items: [[5021, 1, 249]]},
	tf2_uyu: {game: 'tf2', iso: 'UYU', wallet: 41, store: 40, country: 'UY', items: [[5021, 2, 9600]]}
};
const protos = {cs2: require('globaloffensive/protobufs/generated/base_gcmessages'), tf2: require('tf2/protobufs/generated/_load')};
const events = {addLog() {}, emit() {}};
for (const [name, c] of Object.entries(cases)) {
	const list = [];
	const client = newClient(list);
	const appid = c.game === 'cs2' ? 730 : 440;
	const attempt = {id: 'a', accountName: 'a', client, cs2GcConnected: c.game === 'cs2', tf2GcConnected: c.game === 'tf2', activeGame: c.game,
		currency: c.wallet, currencyISO: c.iso, country: c.country, loginGeoCountry: c.country, balance: 100, hasWallet: true};
	const reply = (type, proto, body) => client.emit('receivedFromGC', appid, type, Buffer.from(protos[c.game][proto].encode(body).finish()));
	let seen = 0;
	client.onSent = buffer => setImmediate(() => {
		const emsg = buffer.readUInt32LE(0) & 0x7fffffff;
		if (emsg === 5505) {
			const body = Buffer.alloc(4); body.writeUInt32LE(1);
			client._handleNetMessage(plain(5506, buffer.readBigUInt64LE(15), body), client._connection);
			return;
		}
		if (++seen === 1) return reply(2501, 'CMsgStoreGetUserDataResponse', {result: 1, currency: c.store, country: c.country, price_sheet_version: 1, price_sheet: sheet});
		if (seen === 2) {
			const request = plain(5504, 0xffffffffffffffffn, microTxnAuthRequestBody({orderId: ORDER, transId: TRANS, appId: appid, billingTotal: 1}));
			incoming[name] = request.toString('hex');
			client._handleNetMessage(request, client._connection);
			return reply(2511, 'CMsgGCStorePurchaseInitResponse', {result: 1, txn_id: ORDER});
		}
		reply(c.game === 'cs2' ? 2505 : 2513, 'CMsgGCStorePurchaseFinalizeResponse', {result: 1, item_ids: ['5']});
		client.emit('wallet', true, c.wallet, 90);
	});
	const dir = workDir + '/sheets'; mkdirSync(dir, {recursive: true});
	const key = {def_index: 5021, name: 'Key', type: '', category: '', prices: {[c.iso]: c.items[0][2]}};
	const gc = createStoreGc({items: {buildCatalog: () => [key]}, events, priceSheetDir: dir});
	const data = await gc.queryUserData(attempt, c.game).catch(e => { console.log(name, 'userdata', e.message); });
	const store = data ?? {country: c.country, currency: c.store, currencyISO: c.iso, list: [key]};
	const done = await gc.purchase(attempt, c.game, {currencyISO: c.iso, country: c.country, items: c.items.map(([itemDefId, quantity, unitPriceCents]) => ({itemDefId, quantity, unitPriceCents}))}, store);
	console.log(name, JSON.stringify(done));
	frames[name] = {...c, frames: list.map(b => b.toString('hex'))};
}
// 代币、打招呼、进游戏
{
	const list = [];
	const client = newClient(list);
	const attempt = {id: 'a', accountName: 'a', status: 'web_session', client, cs2GcConnected: true, activeGame: 'cs2', csgo: {inventory: [{id: '123456789012', def_index: 5409}]}};
	const major = createMajorTokens({attempts: () => [attempt], addLog() {}, stickerName: String, isBusy: () => false, dumpDir: workDir, timeoutMs: 200});
	major.attach(attempt);
	for (const step of [() => major.activate('a', '123456789012'), () => major.prices('a')]) await step().catch(e => console.log('major', e.message));
	client.gamesPlayed([440]);
	client._playingAppIds = [];
	const tf2 = new Tf2(client); client.emit('appLaunched', 440);
	await new Promise(r => setTimeout(r, 300));
	client.emit('appQuit', 440);
	const cs = new Csgo(client); client.emit('appLaunched', 730);
	await new Promise(r => setTimeout(r, 800));
	frames.other = {frames: list.map(b => b.toString('hex'))};
}
writeFileSync(new URL('web-requests.json', import.meta.url), JSON.stringify({http, gc: frames, incoming}, null, '\t'));
console.log(http.length, Object.entries(frames).map(([k, v]) => k + ':' + v.frames.length).join(' '));
process.exit(0);
