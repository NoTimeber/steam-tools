'use strict';
// 端到端测试的离线环境:在服务端入口 src/main.ts 之前预加载(node --require),保证测试不碰任何外部服务。
//
// 1. 假 steam-user:
//    - refreshToken 以 "RT-GOOD-" 开头,或密码是 "pw-good" → 登录成功
//      (依次触发 loggedOn / wallet / refreshToken / webSession);
//    - 其它 → error(refreshToken 登录报 AccessDenied=15,密码登录报 InvalidPassword=5)。
// 2. 最小 GC 模拟(CS2 730 / TF2 440):
//    - gamesPlayed 进入游戏 → appLaunched,GC 模块随后发 ClientHello,这里回 ClientWelcome(→ connectedToGC);
//    - StoreGetUserData(2500)→ 回 StoreGetUserDataResponse(2501),price_sheet 用 test/fixtures 里的真实样本
//      (可用 FAKE_GC_PRICE_SHEET_730 / FAKE_GC_PRICE_SHEET_440 换文件)。
//    - FAKE_MAJOR_TOKENS=1 时:欢迎消息带一份未激活的新加坡 Major 代币(100 枚,余额 0),UseItem(1025)激活它,
//      VolatileShopSubscribe(9228)回两种贴纸的价格。消息形状按公开的 protobuf 定义推断,不是抓包样本。
// 3. GC 商店下单(钱包初始 10.00 美元):
//    - StorePurchaseInit(2510)→ 回 txn_id,随后经 steam-user 的消息分发推一条 ClientMicroTxnAuthRequest;
//      按真实 GC 实测的规则拒单:带 currency=1(美元)或 purchase_type=0 → result=8,不推授权请求;
//    - ClientMicroTxnAuthorize(_send)→ 记下已授权,回 OK;
//    - StorePurchaseFinalize(CS2 2504 / TF2 2512)→ 已授权的回 result=1 和新 item_id,扣钱包并发 wallet 事件;未授权回 5。
// 4. 假悠悠接口(*.youpin898.com):按 FAKE_UU_FILE 里的场景回包(测试随时改这个文件),见 fakeUu();
//    token 不在场景里的一律回登录失效(84101)。
// 5. 报价接受:steam-tradeoffer-manager / steamcommunity 换成替身,报价从场景的 offers 里取;
//    接受、手机确认只记日志,不连 Steam。充值码兑换的 steamstore 也换成替身,按码的前缀决定结果。
// 6. 假 Steam 市场(steamcommunity.com/market/*),有状态:挂求购、手机确认、撤单、我的求购单,见 fakeMarket();
//    出售也有状态:sellitem(从假库存里上架,默认要手机确认)、mylistings 的在售 / 待确认、removelisting 下架、
//    myhistory/render 的成交记录(上架 / 下架 / 卖出),见 fakeSell();场景 sellNoConfirmation / sellFail / soldListings。
//    场景开关在 FAKE_MARKET_FILE。手机确认 mobileconf/getlist、ajaxop(求购确认自己发,见 fakeMobileconf)列出 / 确认待确认的求购单
//    和上架(type=3,creator_id = listingid;确认一条或 multiajaxop 一次确认多条,记 sellConfirm);
//    FAKE_CONFIRMATIONS_FILE 里的确认项(账户管理「令牌确认」演示 / 测试用)每个账号都有一份,ajaxop / multiajaxop 确认或拒绝后消失;
//    steam-totp 的 getTimeOffset 换成离线版(返回 0)。
// 7. 假 Steam 商店结算(store / api / checkout.steampowered.com 上买游戏用到的那几个端点),有状态:
//    每个账号钱包 10.00 美元、已拥有的包,见 fakeStore();商品可用 FAKE_STORE_PACKAGES 追加。
//    购买记录页(store.steampowered.com/account/history/ + AjaxLoadMoreHistory):每个账号 37 条,每页 15 条,见 historyRow()。
// 8. 假社区库存(steamcommunity.com/inventory/<steamID>/730/2):两页共 3 件;FAKE_INVENTORY_FILE 可设成私密(403)或整个换掉(assets + descriptions,演示服务用),见 fakeInventory()。
//    在市场上架(待确认 / 在售 / 已卖出)的物品不在库存里,下架后回来。
//    交易报价隐私设置页(steamcommunity.com/profiles/<steamID>/tradeoffers/privacy):带会话 cookie 时给出这个账号的
//    交易链接(partner = SteamID 低 32 位),没 cookie 时 302 去登录页,见 fakeTradeUrlPage()。
// 9. 假 ECOSteam 开放平台(openapi.ecosteam.cn),有状态:余额、绑定账号、在售、按商品编号 / 按类别购买、订单状态,
//    初始场景在 FAKE_ECO_FILE,见 fakeEco()。场景里给了公钥就独立验签,PartnerId 不对回 5005。
// 10. 外网拦截:全局 fetch 只放行本机;汇率接口返回固定数据;其余外部请求直接失败。
//
// logOn / logOff / gamesPlayed / sendToGC / 下单各步 / 悠悠请求 / 报价接受 / 市场请求和确认 / 商店结算请求 / 社区库存请求 / ECO 请求 /
// 被拦的外部请求都追加一行 JSON 到 FAKE_STEAM_LOG(设置了才写)。

const path = require('path');
const fs = require('fs');
const EventEmitter = require('events');
const {microTxnAuthRequestBody} = require('../../support/binary-kv.cjs');

const ROOT = path.join(__dirname, '..', '..', '..');
const appDir = path.join(ROOT, 'app');
const realPath = require.resolve('steam-user', {paths: [appDir]});
const real = require(realPath);
const LOG = process.env.FAKE_STEAM_LOG || '';
const RUN = process.env.FAKE_STEAM_RUN || '0';

const GC_CLIENT_HELLO = 4006;
const GC_CLIENT_WELCOME = 4004;
const GC_SO_UPDATE = 22;
const GC_SO_DESTROY = 23;
const GC_USE_ITEM = 1025;
const GC_VOLATILE_SHOP = 9228;
const MAJOR_TOKEN_ITEM = {id: '5550001', def_index: 5409, inventory: 1};
const MAJOR_SEASON = 13;
const GC_STORE_GET_USER_DATA = 2500;
const GC_STORE_GET_USER_DATA_RESPONSE = 2501;
const GC_STORE_PURCHASE_INIT = 2510;
const GC_STORE_PURCHASE_INIT_RESPONSE = 2511;
const GC_STORE_PURCHASE_FINALIZE = {730: 2504, 440: 2512};
const GC_STORE_PURCHASE_FINALIZE_RESPONSE = {730: 2505, 440: 2513};
const INITIAL_WALLET_CENTS = 1000;
const PRICE_SHEETS = {
	730: process.env.FAKE_GC_PRICE_SHEET_730 || path.join(ROOT, 'test', 'fixtures', 'price-sheets', 'cs2-usd.bkv'),
	440: process.env.FAKE_GC_PRICE_SHEET_440 || path.join(ROOT, 'test', 'fixtures', 'price-sheets', 'tf2-usd.bkv')
};

function record(entry) {
	if (LOG) {
		fs.appendFileSync(LOG, JSON.stringify({run: RUN, ...entry}) + '\n');
	}
}

// GC 消息的 protobuf 类型(在用到时才加载,不改变服务端自己的模块加载顺序)
function gcProtos(appid) {
	const load = name => require(require.resolve(name, {paths: [appDir]}));
	const store = protos => ({
		storeResponse: protos.CMsgStoreGetUserDataResponse,
		purchaseInit: protos.CMsgGCStorePurchaseInit,
		purchaseInitResponse: protos.CMsgGCStorePurchaseInitResponse,
		purchaseFinalize: protos.CMsgGCStorePurchaseFinalize,
		purchaseFinalizeResponse: protos.CMsgGCStorePurchaseFinalizeResponse
	});
	if (appid === 730) {
		return {welcome: load('globaloffensive/protobufs/generated/_load').CMsgClientWelcome, ...store(load('globaloffensive/protobufs/generated/base_gcmessages'))};
	}
	const tf2 = load('tf2/protobufs/generated/_load');
	return {welcome: tf2.CMsgClientWelcome, ...store(tf2)};
}

// 代币用到的 CS2 消息类型(globaloffensive 自带的定义里没有价目表,补在这里)
function majorProtos() {
	const load = name => require(require.resolve(name, {paths: [appDir]}));
	const {root} = load('protobufjs').parse(`syntax = "proto2";
		message Subscribe { optional uint32 defidx = 1; optional bytes payload = 5; }
		message Entry { optional fixed64 key = 1; optional uint32 cost = 2; optional uint32 low = 4; optional uint32 high = 5; }
		message Sheet { optional uint32 version = 1; repeated Entry entries = 2; }`, {keepCase: true});
	const cs2 = load('globaloffensive/protobufs/generated/_load');
	return {cs2, useItem: load('globaloffensive/protobufs/generated/base_gcmessages').CMsgUseItem, Subscribe: root.lookupType('Subscribe'), Sheet: root.lookupType('Sheet')};
}

const decode = (type, payload) => type.toObject(type.decode(payload), {longs: String});

const encode = (type, body) => Buffer.from(type.encode(body).finish());

let seq = 0;
let txnSeq = 0;
// steam-user 的消息分发表:app 用 installMicroTxnHooks 往这里挂 ClientMicroTxnAuthRequest 的处理器
const messageHandlers = new Map();

class FakeSteamUser extends EventEmitter {
	constructor(options) {
		super();
		this.options = options;
		// globaloffensive / tf2 会校验这两个字段
		this.packageName = 'steam-user';
		this.packageVersion = '5.3.0';
		this.steamID = null;
		this.publicIP = '203.0.113.9';
		this.cellID = 1;
		this.playing = [];
		this.n = `${RUN}.${++seq}`;
		this.walletCents = INITIAL_WALLET_CENTS;
		this.txns = new Map();   // txn_id -> {appid, total, transId, authorized}
	}

	logOn(details) {
		record({
			event: 'logOn',
			client: this.n,
			details: {...details, password: details.password ? `<${details.password}>` : undefined}
		});
		setTimeout(() => {
			const name = details.accountName || String(details.refreshToken || '').replace(/^RT-GOOD-/, '');
			if (details.password === 'pw-guard' && !details.twoFactorCode) {
				this.askGuard(name, false);
				return;
			}
			const ok = (details.refreshToken && String(details.refreshToken).startsWith('RT-GOOD-')) || details.password === 'pw-good';
			if (!ok) {
				const err = new Error(details.refreshToken ? 'AccessDenied' : 'InvalidPassword');
				err.eresult = details.refreshToken ? 15 : 5;
				this.emit('error', err);
				return;
			}
			this.succeed(name);
		}, 30);
	}

	// 密码 pw-guard:要移动令牌验证码,24680 才对
	askGuard(name, lastCodeWrong) {
		this.emit('steamGuard', null, code => {
			record({event: 'guardCode', client: this.n, code});
			setTimeout(() => (code === '24680' ? this.succeed(name) : this.askGuard(name, true)), 10);
		}, lastCodeWrong);
	}

	succeed(name) {
		this.steamID = {getSteamID64: () => '76561190' + String(100000000 + name.length * 1111)};
		this.emit('loggedOn', {});
		this.emit('wallet', true, 1, this.walletCents / 100);
		this.emit('refreshToken', 'RT-GOOD-' + name);
		this.emit('webSession', 'sid-' + this.n, ['steamLoginSecure=fake-' + this.n]);
		this.sessionReady = true;
	}

	logOff() {
		record({event: 'logOff', client: this.n});
		for (const appid of this.playing) {
			this.emit('appQuit', appid);
		}
		this.playing = [];
	}

	// 登录完成后再调(手动刷新 WebSession、进游戏时)才回新的 webSession;登录过程中那次由 succeed() 发
	webLogOn() {
		if (!this.sessionReady) {
			return;
		}
		record({event: 'webLogOn', client: this.n});
		setTimeout(() => this.emit('webSession', 'sid-' + this.n, ['steamLoginSecure=fake-' + this.n]), 10);
	}

	gamesPlayed(apps) {
		const next = (apps || []).map(Number);
		record({event: 'gamesPlayed', client: this.n, apps: next});
		const quit = this.playing.filter(appid => !next.includes(appid));
		const launched = next.filter(appid => !this.playing.includes(appid));
		this.playing = next;
		setImmediate(() => {
			quit.forEach(appid => this.emit('appQuit', appid));
			launched.forEach(appid => this.emit('appLaunched', appid));
		});
	}

	sendToGC(appid, msgType, protoHeader, payload) {
		record({event: 'sendToGC', client: this.n, appid, msgType});
		if (!this.playing.includes(appid)) {
			return;
		}
		setImmediate(() => {
			if (msgType === GC_CLIENT_HELLO) {
				const caches = appid === 730 && process.env.FAKE_MAJOR_TOKENS ? this.majorCaches() : [];
				this.emit('receivedFromGC', appid, GC_CLIENT_WELCOME, encode(gcProtos(appid).welcome, {version: 1, outofdate_subscribed_caches: caches}));
			} else if (process.env.FAKE_MAJOR_TOKENS && (msgType === GC_USE_ITEM || msgType === GC_VOLATILE_SHOP)) {
				this.majorMessage(appid, msgType, payload);
			} else if (msgType === GC_STORE_GET_USER_DATA) {
				const priceSheet = fs.readFileSync(PRICE_SHEETS[appid]);
				this.emit('receivedFromGC', appid, GC_STORE_GET_USER_DATA_RESPONSE, encode(gcProtos(appid).storeResponse, {
					result: 1,
					price_sheet_version: 1,
					price_sheet: priceSheet
				}));
			} else if (msgType === GC_STORE_PURCHASE_INIT) {
				this.purchaseInit(appid, decode(gcProtos(appid).purchaseInit, payload));
			} else if (msgType === GC_STORE_PURCHASE_FINALIZE[appid]) {
				this.purchaseFinalize(appid, decode(gcProtos(appid).purchaseFinalize, payload));
			}
		});
	}

	purchaseInit(appid, body) {
		const lines = body.line_items || [];
		const total = lines.reduce((sum, line) => sum + Number(line.cost_in_local_currency || 0), 0);
		// 真实 GC 实测:美元账号带 currency=1、或行项带 purchase_type=0,都会 InvalidParam(8)
		const invalid = Number(body.currency) === 1 || lines.some(line => line.purchase_type === 0);
		const txnId = invalid ? '0' : String(1700000000000n * 1000n + BigInt(++txnSeq));
		record({event: 'purchaseInit', client: this.n, appid, body, txnId});
		this.emit('receivedFromGC', appid, GC_STORE_PURCHASE_INIT_RESPONSE, encode(gcProtos(appid).purchaseInitResponse, {result: invalid ? 8 : 1, txn_id: txnId}));
		if (invalid) {
			return;
		}
		const transId = String(9000000000000000000n + BigInt(txnSeq));
		this.txns.set(txnId, {appid, total, transId, authorized: false});
		setImmediate(() => {
			const handler = messageHandlers.get(real.EMsg.ClientMicroTxnAuthRequest);
			if (handler) {
				handler.call(this, microTxnAuthRequestBody({orderId: txnId, transId, appId: appid, billingTotal: total}), {msg: real.EMsg.ClientMicroTxnAuthRequest});
			}
		});
	}

	majorCaches() {
		const {cs2} = majorProtos();
		return [{objects: [
			{type_id: 1, object_data: [encode(cs2.CSOEconItem, MAJOR_TOKEN_ITEM)]},
			{type_id: 41, object_data: [encode(cs2.CSOAccountSeasonalOperation, {season_value: MAJOR_SEASON, redeemable_balance: 0})]}
		]}];
	}

	majorMessage(appid, msgType, payload) {
		const {cs2, useItem, Subscribe, Sheet} = majorProtos();
		if (msgType === GC_USE_ITEM) {
			if (String(decode(useItem, payload).item_id) !== MAJOR_TOKEN_ITEM.id) {
				return;
			}
			const send = (type, typeId, data) => this.emit('receivedFromGC', appid, type, encode(cs2.CMsgSOSingleObject, {type_id: typeId, object_data: data}));
			send(GC_SO_DESTROY, 1, encode(cs2.CSOEconItem, {id: MAJOR_TOKEN_ITEM.id}));
			send(GC_SO_UPDATE, 41, encode(cs2.CSOAccountSeasonalOperation, {season_value: MAJOR_SEASON, redeemable_balance: 100}));
			return;
		}
		const {defidx} = decode(Subscribe, payload);
		const key = stickerId => ((0xFn << 60n) | (BigInt(stickerId) << 16n) | 1209n).toString();
		const entries = defidx === 5416
			? [{key: key(11814), cost: 15, low: 15, high: 25}, {key: key(11815), cost: 60, low: 60, high: 150}]
			: [];
		this.emit('receivedFromGC', appid, GC_VOLATILE_SHOP, encode(Subscribe, {defidx, payload: encode(Sheet, {version: 1, entries})}));
	}

	purchaseFinalize(appid, body) {
		const txnId = String(body.txn_id || '');
		const txn = this.txns.get(txnId);
		const ok = !!(txn && txn.authorized && txn.appid === appid);
		record({event: 'purchaseFinalize', client: this.n, appid, txnId, ok});
		this.emit('receivedFromGC', appid, GC_STORE_PURCHASE_FINALIZE_RESPONSE[appid], encode(gcProtos(appid).purchaseFinalizeResponse, {
			result: ok ? 1 : 5,
			item_ids: ok ? [String(BigInt(txnId) + 1n)] : []
		}));
		if (ok) {
			this.txns.delete(txnId);
			this.walletCents -= txn.total;
			setTimeout(() => this.emit('wallet', true, 1, this.walletCents / 100), 10);
		}
	}

	_send(header, body, callback) {
		if (header.msg !== real.EMsg.ClientMicroTxnAuthorize) {
			return;
		}
		const transId = body.readBigUInt64LE(0).toString();
		const approve = body.readUInt32LE(8);
		const txn = [...this.txns.values()].find(item => item.transId === transId);
		record({event: 'microTxnAuthorize', client: this.n, transId, approve});
		if (txn && approve === 1) {
			txn.authorized = true;
		}
		const result = Buffer.alloc(4);
		result.writeUInt32LE(txn ? 1 : 2);
		setImmediate(() => callback(result, {msg: real.EMsg.ClientMicroTxnAuthorizeResponse}));
	}

	async _apiRequest() {
		throw new Error('fake steam-user: offline');
	}
}

Object.assign(FakeSteamUser, {EResult: real.EResult, EConnectionProtocol: real.EConnectionProtocol, EMsg: real.EMsg});
FakeSteamUser.prototype._handlerManager = {add: (msg, handler) => messageHandlers.set(msg, handler)};
require.cache[realPath] = {id: realPath, filename: realPath, loaded: true, exports: FakeSteamUser, children: [], paths: []};

// ===== 假悠悠接口 =====
// 场景文件形如:
// {tokens: {<token>: {steamId}}, smsToken, orders: {730: [{orderNo, subStatus, subStatusName, itemName}], 440: [...]},
//  details: {<orderNo>: {tradeOfferId, buyer: {steamId}, commodity: {assetId}}},
//  offers: {<tradeOfferId>: {partner, state, give: [{appid, assetid}], receive: []}}}
function uuScenario() {
	const file = process.env.FAKE_UU_FILE;
	try {
		return file ? JSON.parse(fs.readFileSync(file, 'utf8')) : {};
	} catch (_) {
		return {};
	}
}

function fakeUu(url, init) {
	const scenario = uuScenario();
	const headers = Object.fromEntries(Object.entries((init && init.headers) || {}).map(([key, value]) => [key.toLowerCase(), String(value)]));
	const body = init && init.body ? JSON.parse(String(init.body)) : {};
	const token = String(headers.authorization || '').replace(/^Bearer /, '');
	record({event: 'uuRequest', host: url.hostname, path: url.pathname, gameid: headers.gameid || headers.Gameid || '', body});
	const json = (value, status = 200) => new Response(JSON.stringify(value), {status, headers: {'content-type': 'application/json'}});
	const known = (scenario.tokens || {})[token];
	switch (url.pathname) {
		case '/api/deviceW2':
			return new Response('fake uu: no uk', {status: 500});
		case '/api/user/Auth/SendSignInSmsCode':
			return json({Code: 0, Msg: '发送成功'});
		case '/api/user/Auth/SmsSignIn':
			return json(scenario.smsToken ? {Code: 0, Data: {Token: scenario.smsToken}} : {Code: 1, Msg: '验证码错误'});
	}
	if (!known) {
		return json({code: 84101, msg: '登录状态失效'});
	}
	switch (url.pathname) {
		case '/api/youpin/bff/steam/cookie/pull':
			return json({code: 0, data: {steamCookie: JSON.stringify({steamId: known.steamId})}});
		case '/api/youpin/bff/trade/sell/page/v1/waitDeliver/waitDeliverList':
			return json({code: 0, data: {waitDeliverList: ((scenario.orders || {})[String(body.gameId)] || []).map(order => ({
				orderInfoVO: {orderNo: order.orderNo, orderSubStatus: order.subStatus, orderSubStatusName: order.subStatusName},
				commodityInfoVO: {commodityName: order.itemName}
			}))}});
		case '/api/youpin/bff/trade/v1/order/query/detail': {
			const detail = (scenario.details || {})[body.orderNo];
			return json(detail ? {code: 0, data: detail} : {code: 1, msg: '订单不存在'});
		}
		case '/api/youpin/bff/trade/v1/order/sell/delivery/confirmOffer':
			return json({code: 0, data: {success: true}});
	}
	return json({code: -1, msg: 'fake uu: 未实现 ' + url.pathname});
}

// ===== 报价接受的替身 =====
const ACTIVE_OFFER_STATE = 2;
class FakeTradeOfferManager {
	constructor(options) {
		this.community = (options && options.community) || null;
	}
	setCookies(cookies, callback) {
		callback(null);
	}
	getOffer(id, callback) {
		const offer = (uuScenario().offers || {})[id];
		if (!offer) {
			callback(new Error('fake steam: 报价不存在 ' + id));
			return;
		}
		callback(null, {
			id: String(id),
			partner: {getSteamID64: () => String(offer.partner)},
			state: offer.state == null ? ACTIVE_OFFER_STATE : offer.state,
			isOurOffer: false,
			itemsToGive: offer.give || [],
			itemsToReceive: offer.receive || [],
			accept: done => {
				record({event: 'offerAccept', offerId: String(id)});
				// 要手机确认:mobileconf 的待确认列表里出现一条 creator_id = 报价 id 的(见 fakeMobileconf)
				market.trades.set(String(8000000000 + ++market.seq), {owner: this.community ? this.community.owner : '', offerId: String(id), allowed: false});
				done(null, 'pending');
			}
		});
	}
}
FakeTradeOfferManager.ETradeOfferState = {Active: ACTIVE_OFFER_STATE};

class FakeSteamCommunity {
	constructor() {
		this.owner = '';
	}
	setCookies(cookies) {
		this.owner = cookieValue((cookies || []).join('; '), 'steamLoginSecure');
	}
	acceptConfirmationForObject(identitySecret, objectId, callback) {
		record({event: 'offerConfirm', offerId: String(objectId), identitySecret});
		callback(null);
	}
}

// ===== 充值码兑换(steamstore)替身 =====
// 码按前缀决定结果:GOOD- 成功(余额 +5.00);USED- 码已被使用(steamstore 抛错);
// LIMIT- 被限流(steamstore 不抛错,而是回 eresult=2 / detail=53,真实库就是这样)
class FakeSteamStore {
	constructor() {
		this.cookies = [];
	}
	setCookies(cookies) {
		this.cookies = cookies;
	}
	async redeemWalletCode(code) {
		record({event: 'walletRedeem', code, owner: cookieValue(this.cookies.join('; '), 'steamLoginSecure')});
		if (code.startsWith('GOOD-')) {
			return {eresult: 1, detail: 0, formattedNewWalletBalance: '$15.00', amount: 500};
		}
		if (code.startsWith('USED-')) {
			throw Object.assign(new Error('Wallet code is not valid'), {eresult: 2, purchaseresultdetail: 15});
		}
		if (code.startsWith('LIMIT-')) {
			return {eresult: 2, detail: 53, formattedNewWalletBalance: undefined, amount: undefined};
		}
		throw Object.assign(new Error('Wallet code is not valid'), {eresult: 2, purchaseresultdetail: 14});
	}
}

for (const [name, exports] of [['steam-tradeoffer-manager', FakeTradeOfferManager], ['steamcommunity', FakeSteamCommunity], ['steamstore', FakeSteamStore]]) {
	const resolved = require.resolve(name, {paths: [ROOT]});
	require.cache[resolved] = {id: resolved, filename: resolved, loaded: true, exports, children: [], paths: []};
}

// steam-totp 查 Steam 时间差走的是 https 模块(不经 fetch),换成离线版
const steamTotp = require(require.resolve('steam-totp', {paths: [ROOT]}));
steamTotp.getTimeOffset = callback => {
	record({event: 'timeOffset'});
	setImmediate(() => callback(null, 0, 0));
};

// ===== 假 Steam 市场 =====
// 场景文件(可选)形如:{needConfirmation: true, createFail: {success: 25}, filled: [<buy_orderid>...]}
//   needConfirmation:挂单先回 success=22,手机确认后带 confirmation 重发才落单(和真实流程一样);
//   createFail:挂单一律回这个;filled:这些求购单已成交,从「我的求购单」里消失。
// 账号按 cookie 里的 steamLoginSecure 区分;表单里的 sessionid 必须等于 cookie 里的(CSRF),否则回 success=15。
// confs:待确认的求购单;trades:接受后等手机确认的交易报价
// listings:出售单(listingid → {owner, appid, contextid, assetid, newAssetId, amount, price, fee, status, description});
// sellConfs:上架的待确认项(confId → {owner, listingId, allowed});history:成交记录事件(新的在后)
const market = {seq: 0, orders: new Map(), confs: new Map(), trades: new Map(), listings: new Map(), sellConfs: new Map(), history: []};

// 新版市场的分组页(分组 id 和真实 Steam 一致):标题是分组名
const MARKET_GROUPS = {G18A8263004: 'Kilowatt Case', G1807209A023004: 'AK-47 | Redline', G18072096023004: 'AWP | Redline'};

function marketScenario() {
	const file = process.env.FAKE_MARKET_FILE;
	try {
		return file ? JSON.parse(fs.readFileSync(file, 'utf8')) : {};
	} catch (_) {
		return {};
	}
}

function cookieValue(header, name) {
	const match = new RegExp('(?:^|;\\s*)' + name + '=([^;]*)').exec(String(header || ''));
	return match ? decodeURIComponent(match[1]) : '';
}

function placeMarketOrder(owner, form) {
	const id = String(7000000000 + ++market.seq);
	const quantity = Number(form.quantity);
	market.orders.set(id, {owner, appid: Number(form.appid), name: form.market_hash_name, price: Number(form.price_total) / quantity, quantity, currency: Number(form.currency)});
	return id;
}

// 「令牌确认」的确认项:FAKE_CONFIRMATIONS_FILE 是 getlist 的 conf[] 原样(id、creator_id、type、type_name、headline、summary……,
// nonce 固定是 nonce-<id>),每个账号一份;handled 记各账号(steamLoginSecure)确认 / 拒绝掉的 id。测试随时改这个文件
const seededHandled = new Map();

function seededConfirmations() {
	const file = process.env.FAKE_CONFIRMATIONS_FILE;
	try {
		const list = file ? JSON.parse(fs.readFileSync(file, 'utf8')) : [];
		return Array.isArray(list) ? list : [];
	} catch (_) {
		return [];
	}
}

function handledBy(owner) {
	if (!seededHandled.has(owner)) {
		seededHandled.set(owner, new Set());
	}
	return seededHandled.get(owner);
}

// 手机令牌确认(steamcommunity.com/mobileconf/*):getlist 列出这个账号还没确认的求购单、交易报价和 FAKE_CONFIRMATIONS_FILE 里的确认项,
// ajaxop 按 cid + ck(nonce)确认(GET),multiajaxop 一次处理多条(POST 表单 cid[] ck[]);
// 确认交易报价记 offerConfirm,处理 FAKE_CONFIRMATIONS_FILE 里的记 mobileconfRespond
function fakeMobileconf(url, init) {
	const headers = Object.fromEntries(Object.entries((init && init.headers) || {}).map(([key, value]) => [key.toLowerCase(), String(value)]));
	const owner = cookieValue(headers.cookie, 'steamLoginSecure');
	const form = new URLSearchParams(init && init.body ? String(init.body) : '');
	const params = Object.fromEntries(url.pathname === '/mobileconf/multiajaxop' ? form : url.searchParams);
	const json = value => new Response(JSON.stringify(value), {status: 200, headers: {'content-type': 'application/json'}});
	if (!owner) {
		return json({success: false, needauth: true});
	}
	const seeded = seededConfirmations();
	const handled = handledBy(owner);
	if (url.pathname === '/mobileconf/getlist') {
		record({event: 'marketConfirmList', owner, tag: params.tag, params});
		const conf = [...market.confs.entries()]
			.filter(([, item]) => item.owner === owner && !item.allowed)
			.map(([id, item]) => ({id, creator_id: item.creator, nonce: 'nonce-' + id, type: 12, headline: item.form.market_hash_name}));
		const trades = [...market.trades.entries()]
			.filter(([, item]) => item.owner === owner && !item.allowed)
			.map(([id, item]) => ({id, creator_id: item.offerId, nonce: 'nonce-' + id, type: 2, headline: 'trade'}));
		const extra = seeded.filter(item => !handled.has(String(item.id))).map(item => ({...item, id: String(item.id), nonce: 'nonce-' + item.id}));
		const sells = [...market.sellConfs.entries()]
			.filter(([, item]) => item.owner === owner && !item.allowed)
			.map(([id, item]) => ({id, creator_id: item.listingId, nonce: 'nonce-' + id, type: 3, type_name: 'Market Listing',
				headline: (market.listings.get(item.listingId) || {}).description?.market_hash_name || ''}));
		return json({success: true, conf: [...conf, ...trades, ...extra, ...sells]});
	}
	// 上架的确认项:ajaxop 一条或 multiajaxop 多条,全是这个账号的上架确认才算数;确认后出售单转为在售
	const sellIds = url.pathname === '/mobileconf/multiajaxop' ? form.getAll('cid[]') : [params.cid];
	if (sellIds.length && sellIds.every(id => market.sellConfs.has(id))) {
		const nonces = url.pathname === '/mobileconf/multiajaxop' ? form.getAll('ck[]') : [params.ck];
		const items = sellIds.map(id => market.sellConfs.get(id));
		record({event: 'sellConfirm', owner, path: url.pathname, confIds: sellIds, listingIds: items.map(item => item.listingId), tag: params.tag, op: params.op, accept: params.op === 'allow', params});
		const ok = params.tag === params.op && ['allow', 'cancel'].includes(params.op) && nonces.length === sellIds.length
			&& items.every((item, index) => item.owner === owner && !item.allowed && nonces[index] === 'nonce-' + sellIds[index]);
		if (ok) {
			items.forEach(item => {
				item.allowed = true;
				const listing = market.listings.get(item.listingId);
				if (listing && listing.status === 'to_confirm') {
					listing.status = params.op === 'allow' ? 'active' : 'cancelled';
				}
			});
		}
		return json({success: ok});
	}
	const respond = (ids, nonces) => {
		record({event: 'mobileconfRespond', owner, path: url.pathname, method: (init && init.method) || 'GET', confIds: ids, tag: params.tag, op: params.op, accept: params.op === 'allow', params});
		const ok = ids.length > 0 && ids.length === nonces.length && params.tag === params.op && ['allow', 'cancel'].includes(params.op)
			&& ids.every((id, index) => seeded.some(item => String(item.id) === id) && !handled.has(id) && nonces[index] === 'nonce-' + id);
		if (ok) {
			ids.forEach(id => handled.add(id));
		}
		return json({success: ok});
	};
	if (url.pathname === '/mobileconf/multiajaxop') {
		return respond(form.getAll('cid[]'), form.getAll('ck[]'));
	}
	if (url.pathname === '/mobileconf/ajaxop' && seeded.some(item => String(item.id) === params.cid)) {
		return respond([params.cid], [params.ck]);
	}
	if (url.pathname === '/mobileconf/ajaxop' && market.trades.has(params.cid)) {
		const trade = market.trades.get(params.cid);
		record({event: 'offerConfirm', offerId: trade.offerId, owner, confId: params.cid, tag: params.tag, accept: params.op === 'allow', params});
		if (trade.owner !== owner || params.ck !== 'nonce-' + params.cid) {
			return json({success: false});
		}
		trade.allowed = params.op === 'allow';
		return json({success: true});
	}
	if (url.pathname === '/mobileconf/ajaxop') {
		const item = market.confs.get(params.cid);
		record({event: 'marketConfirm', owner, confId: params.cid, tag: params.tag, accept: params.op === 'allow', params});
		if (!item || item.owner !== owner || params.ck !== 'nonce-' + params.cid) {
			return json({success: false});
		}
		item.allowed = params.op === 'allow';
		return json({success: true});
	}
	return json({success: false});
}

function fakeMarket(url, init) {
	const headers = Object.fromEntries(Object.entries((init && init.headers) || {}).map(([key, value]) => [key.toLowerCase(), String(value)]));
	const owner = cookieValue(headers.cookie, 'steamLoginSecure');
	const form = init && init.body ? Object.fromEntries(new URLSearchParams(String(init.body))) : {};
	const scenario = marketScenario();
	record({event: 'marketRequest', method: (init && init.method) || 'GET', path: url.pathname, query: Object.fromEntries(url.searchParams), owner, form, referer: headers.referer || ''});
	const json = value => new Response(JSON.stringify(value), {status: 200, headers: {'content-type': 'application/json'}});
	if (url.pathname.startsWith('/market/listings/')) {
		const name = decodeURIComponent(url.pathname.split('/')[4] || '');
		// 新版分组页(真实的有好几 MB,标题在开头)
		if (/^G[0-9A-F]{8,}$/i.test(name)) {
			return MARKET_GROUPS[name]
				? new Response(`<!DOCTYPE html><html><head><title>${MARKET_GROUPS[name]} - Steam Community Market</title></head><body>${'x'.repeat(100000)}</body></html>`, {status: 200})
				: new Response('Not Found', {status: 404});
		}
		return new Response(`<html><title>Steam Community Market :: Listings for ${name}</title></html>`, {status: 200});
	}
	if (url.pathname === '/market/itemordershistogram') {
		// 盘口分档(累计数量):在售 1.50×3、1.52×2、1.60×10;求购 1.20×5、1.15×20
		return json({success: 1, highest_buy_order: '120', lowest_sell_order: '150',
			sell_order_graph: [[1.5, 3, ''], [1.52, 5, ''], [1.6, 15, '']], buy_order_graph: [[1.2, 5, ''], [1.15, 25, '']],
			sell_order_count: '15', buy_order_count: '25'});
	}
	// 价格走势:没登录回 [](和真 Steam 一样);登录了给最近 3 天每天一个点
	if (url.pathname === '/market/pricehistory/') {
		if (!owner) {
			return json([]);
		}
		return json({success: true, price_prefix: '$', price_suffix: '', prices: [
			['Nov 15 2026 01: +0', 1.4, '12'], ['Nov 16 2026 01: +0', 1.45, '20'], ['Nov 17 2026 01: +0', 1.5, '7']
		]});
	}
	if (url.pathname === '/market/priceoverview/') {
		return json({success: true, lowest_price: '$1.50', median_price: '$1.40', volume: '321'});
	}
	if (!owner) {
		return new Response('<html>Sign In</html>', {status: 200});   // 没登录:Steam 回登录页
	}
	const csrfOk = !!form.sessionid && form.sessionid === cookieValue(headers.cookie, 'sessionid');
	const sold = fakeSell(url, owner, form, csrfOk, scenario, json);
	if (sold) {
		return sold;
	}
	switch (url.pathname) {
		case '/market/createbuyorder/': {
			if (!csrfOk) {
				return json({success: 15});
			}
			if (scenario.createFail) {
				return json(scenario.createFail);
			}
			if (form.confirmation) {
				const conf = market.confs.get(form.confirmation);
				if (conf && conf.owner === owner && conf.allowed) {
					market.confs.delete(form.confirmation);
					return json({success: 1, buy_orderid: placeMarketOrder(owner, conf.form)});
				}
				return json({success: 22, need_confirmation: true, confirmation: {confirmation_id: form.confirmation}});
			}
			if (scenario.needConfirmation) {
				const confId = String(9000 + ++market.seq);
				market.confs.set(confId, {owner, form, creator: String(5000 + market.seq), allowed: false});
				return json({success: 22, need_confirmation: true, confirmation: {confirmation_id: confId}});
			}
			return json({success: 1, buy_orderid: placeMarketOrder(owner, form)});
		}
		case '/market/cancelbuyorder/': {
			const order = market.orders.get(form.buy_orderid);
			if (!csrfOk || !order || order.owner !== owner) {
				return json({success: csrfOk ? 8 : 15});
			}
			market.orders.delete(form.buy_orderid);
			return json({success: 1});
		}
		case '/market/mylistings/': {
			const filled = new Set((scenario.filled || []).map(String));
			const buyOrders = [...market.orders.entries()]
				.filter(([id, order]) => order.owner === owner && !filled.has(id))
				.map(([id, order]) => ({buy_orderid: id, price: String(order.price), quantity: String(order.quantity), quantity_remaining: String(order.quantity),
					description: {appid: order.appid, market_hash_name: order.name}}));
			return json({success: true, buy_orders: buyOrders, ...myListingsBody(owner, url)});
		}
	}
	return json({success: 8});
}

// ===== 假市场出售 =====
// 手续费和 Steam 网页一样:Steam 5%、发行商 10%,各至少 1 分(price 是卖家到手)
function sellFees(price) {
	const steam = Math.floor(Math.max(price * 0.05, 1));
	const publisher = Math.floor(Math.max(price * 0.1, 1));
	return {steam, publisher, fee: steam + publisher};
}

/** 卖家库存里(730/2)这件物品的描述;不在库存里为 null */
function ownedDescription(owner, assetid) {
	const {assets, descriptions} = inventoryData();
	const asset = assets.find(item => String(item.assetid) === String(assetid));
	if (!asset || listedAssets(owner).has(String(assetid))) {
		return null;
	}
	return descriptions.find(item => item.classid === asset.classid && item.instanceid === asset.instanceid) || null;
}

/** 这个账号挂在市场上的物品(待确认 / 在售 / 已卖出),不在库存里 */
function listedAssets(owner) {
	return new Set([...market.listings.values()].filter(item => item.owner === owner && item.status !== 'cancelled').map(item => item.assetid));
}

function historyEvent(owner, listing, eventType, extra) {
	market.history.push({owner, listingid: listing.listingid, event_type: eventType, time_event: Math.floor(Date.now() / 1000) + market.history.length, ...extra});
}

function listingJson(listing) {
	const d = listing.description || {};
	return {
		listingid: listing.listingid, time_created: listing.created, steamid_lister: '', price: listing.price, original_price: listing.price, fee: listing.fee,
		steam_fee: listing.steamFee, publisher_fee: listing.publisherFee, publisher_fee_percent: '0.100000001490116119', currencyid: '2001',
		active: listing.status === 'active' ? 1 : 0, status: listing.status === 'active' ? 1 : 2,
		asset: {currency: 0, appid: listing.appid, contextid: listing.contextid, id: listing.newAssetId, amount: String(listing.amount), unowned_id: listing.assetid, unowned_contextid: listing.contextid,
			market_hash_name: d.market_hash_name, name: d.name, icon_url: d.icon_url || ''}
	};
}

/** mylistings 里出售那部分:在售分页(start / count),待确认全给 */
function myListingsBody(owner, url) {
	const mine = [...market.listings.values()].filter(item => item.owner === owner);
	const active = mine.filter(item => item.status === 'active');
	const start = Number(url.searchParams.get('start') || 0);
	const count = Number(url.searchParams.get('count') || 10);
	return {
		start, pagesize: count, total_count: active.length, num_active_listings: active.length,
		listings: active.slice(start, start + count).map(listingJson),
		listings_on_hold: [],
		listings_to_confirm: mine.filter(item => item.status === 'to_confirm').map(listingJson),
		assets: {}
	};
}

/** 场景 soldListings 里的在售单:变成已卖出,记一条卖出事件 */
function applySold(scenario) {
	for (const id of (scenario.soldListings || []).map(String)) {
		const listing = market.listings.get(id);
		if (listing && listing.status === 'active') {
			listing.status = 'sold';
			historyEvent(listing.owner, listing, 3, {purchaseid: String(8000 + ++market.seq), steamid_actor: '76561190000099999'});
		}
	}
}

/** 出售的几个端点;不是这几个返回 null */
function fakeSell(url, owner, form, csrfOk, scenario, json) {
	applySold(scenario);
	if (url.pathname === '/market/sellitem/') {
		if (!csrfOk) {
			return json({success: false, message: 'There was a problem listing your item. Refresh the page and try again.'});
		}
		const fail = (scenario.sellFail || {})[form.assetid];
		if (fail) {
			return new Response(JSON.stringify({success: false, message: fail}), {status: 502, headers: {'content-type': 'application/json'}});
		}
		const description = ownedDescription(owner, form.assetid);
		const price = Number(form.price);
		if (!description || !description.marketable || form.appid !== '730' || form.contextid !== '2') {
			return json({success: false, message: 'The item specified is no longer in your inventory or is not allowed to be traded on the Community Market.'});
		}
		if (!Number.isInteger(price) || price < 1 || Number(form.amount) !== 1) {
			return json({success: false, message: 'The price entered is invalid.'});
		}
		const listingid = String(6000000000 + ++market.seq);
		const fees = sellFees(price);
		const confirm = !scenario.sellNoConfirmation;
		const listing = {
			listingid, owner, appid: 730, contextid: '2', assetid: String(form.assetid), newAssetId: String(30000 + market.seq), amount: 1,
			price, fee: fees.fee, steamFee: fees.steam, publisherFee: fees.publisher, status: confirm ? 'to_confirm' : 'active',
			created: Math.floor(Date.now() / 1000), description
		};
		market.listings.set(listingid, listing);
		if (confirm) {
			market.sellConfs.set(String(9500 + ++market.seq), {owner, listingId: listingid, allowed: false});
		}
		historyEvent(owner, listing, 1, {});
		return json({success: true, requires_confirmation: confirm ? 1 : 0, needs_mobile_confirmation: confirm, needs_email_confirmation: false, email_domain: ''});
	}
	const remove = /^\/market\/removelisting\/(\d+)$/.exec(url.pathname);
	if (remove) {
		const listing = market.listings.get(remove[1]);
		if (!csrfOk || !listing || listing.owner !== owner || !['active', 'to_confirm'].includes(listing.status)) {
			return new Response('', {status: 500});
		}
		listing.status = 'cancelled';
		for (const [id, conf] of market.sellConfs) {
			if (conf.listingId === listing.listingid) {
				market.sellConfs.delete(id);
			}
		}
		historyEvent(owner, listing, 2, {});
		return json([]);
	}
	if (url.pathname === '/market/myhistory/render/') {
		const start = Number(url.searchParams.get('start') || 0);
		const count = Number(url.searchParams.get('count') || 10);
		const all = market.history.filter(event => event.owner === owner).slice().reverse();
		const page = all.slice(start, start + count);
		const listings = {};
		const purchases = {};
		const assets = {730: {2: {}}};
		for (const event of page) {
			const listing = market.listings.get(event.listingid);
			const d = listing.description || {};
			assets[730][2][listing.newAssetId] = {appid: 730, contextid: '2', id: listing.newAssetId, market_hash_name: d.market_hash_name, name: d.name, icon_url: d.icon_url || ''};
			listings[listing.listingid] = {listingid: listing.listingid, price: listing.price, fee: listing.fee, currencyid: '2001',
				asset: {currency: 0, appid: 730, contextid: '2', id: listing.newAssetId, amount: '1'}};
			if (event.purchaseid) {
				purchases[`${listing.listingid}_${event.purchaseid}`] = {listingid: listing.listingid, purchaseid: event.purchaseid, steamid_purchaser: event.steamid_actor,
					paid_amount: listing.price, paid_fee: listing.fee, currencyid: '2001', received_amount: listing.price, received_currencyid: '2001',
					persona_actor: 'Fake Buyer', avatar_actor: '', asset: {currency: 0, appid: 730, contextid: '2', id: listing.newAssetId, amount: '1'}};
			}
		}
		return json({success: true, pagesize: count, total_count: all.length, start, assets, events: page.map(({owner: _, ...event}) => event), listings, purchases});
	}
	return null;
}

// ===== 假 Steam 商店结算 =====
// 商品默认:10 = 4.99 美元的游戏,20 = 免费包;FAKE_STORE_PACKAGES(JSON)可追加,形如 {"30": {"name": "...", "final": 5000}}。
// 账号按 cookie 里的 steamLoginSecure 区分,webapi_token 是 "WT-" + 它;inittransaction 的 sessionid 必须等于 cookie 里的。
// 钱包:每个账号 1000 分,finalizetransaction 成功才扣;已拥有的包再买,交易状态回 purchaseresultdetail=9。
const store = {seq: 0, wallets: new Map(), owned: new Map(), carts: new Map(), txns: new Map()};

function storePackages() {
	let extra = {};
	try {
		extra = JSON.parse(process.env.FAKE_STORE_PACKAGES || '{}');
	} catch (_) {}
	return {10: {name: 'Fake Game', final: 499, appid: 1010}, 20: {name: 'Free Pack', final: 0, appid: 2020, free: true}, ...extra};
}

function storeWallet(owner) {
	if (!store.wallets.has(owner)) {
		store.wallets.set(owner, 1000);
	}
	return store.wallets.get(owner);
}

function cartTotal(items, packages) {
	return items.reduce((sum, id) => sum + Number(packages[id].final || 0), 0);
}

// 购买记录(消费记录用):每个账号 37 条,结构照真实页面(列 class、.wth_payment、g_historyCursor);
// 第一页 15 条在整页 HTML 里,「加载更多」按游标里的页号每次再给 15 条,最后一页不带游标。
const HISTORY_TOTAL = 37;
const HISTORY_PAGE = 15;

function historyRow(index) {
	const date = new Date(Date.UTC(2026, 9, 14) - index * 3 * 86400000);
	const dateText = `${date.getUTCFullYear()} 年 ${date.getUTCMonth() + 1} 月 ${date.getUTCDate()} 日`;
	const balance = `$${(20 + index * 0.37).toFixed(2)}`;
	const cell = (cls, html) => `<td class="${cls}">${html}</td>`;
	const divs = texts => texts.map(text => `<div>${text}</div>`).join('');
	const pay = texts => `<div class="wth_payment">${texts.length > 1 ? divs(texts) : texts.join('')}</div>`;
	const row = (items, type, payment, total, change, refunded = false) => `
<tr class="wallet_table_row wallet_table_row_amt_change " onclick="HandleTransactionClick( event, 'https://help.steampowered.com/zh-cn/wizard/HelpWithPurchase?transid=${700000 + index}' )">
	${cell('wht_date', dateText)}
	${cell('wht_items', items)}
	${cell(refunded ? 'wht_type wht_refunded' : 'wht_type ', type + payment)}
	${cell('wht_total ', total)}
	${cell('wht_wallet_change wallet_column', change)}
	${cell('wht_wallet_balance wallet_column', change ? balance : '')}
</tr>`;
	switch (index % 6) {
		case 0: {
			const count = 1 + (index % 4);
			const amount = (0.42 * count).toFixed(2);
			return row(divs(['Counter-Strike 2']) + '<div class="wth_payment">Steam 社区市场</div>', divs([count > 1 ? `${count} 笔市场交易` : '市场交易']), pay([]), `$${amount}`, `+$${amount}`);
		}
		case 1:
			return row(divs([`Fake Game ${index}`]), divs(['购买']), pay(['$1.00 Steam 钱包', '$3.99 Visa']), '$4.99', '-$1.00');
		case 2:
			return row(divs(['Counter-Strike 2', '武器箱钥匙']), divs(['游戏内购买']), pay(['Steam 钱包']), '$2.49', '-$2.49');
		case 3:
			return row(divs(['Counter-Strike 2']) + '<div class="wth_payment">Steam 社区市场</div>', divs(['市场交易']), pay([]), '$0.35', '-$0.35');
		case 4:
			return row(divs(['$10.00 钱包资金']), divs(['购买']), pay(['支付宝']), '$10.00', '+$10.00');
		default:
			return index % 12 === 5
				? row(divs(['Stardew Valley']), divs(['礼物购买']), pay(['Visa']), '$14.99', '')
				: row(divs([`Fake Game ${index - 10}`]), divs(['退款']), pay(['Steam 钱包']), '$4.99', '+$4.99', true);
	}
}

function historyChunk(page) {
	const start = (page - 1) * HISTORY_PAGE;
	const html = Array.from({length: Math.max(0, Math.min(HISTORY_PAGE, HISTORY_TOTAL - start))}, (_, i) => historyRow(start + i)).join('');
	const more = start + HISTORY_PAGE < HISTORY_TOTAL;
	return {html, ...(more ? {cursor: {wallet_txnid: String(page + 1), timestamp_newest: 1760400000 - page * 86400, balance: '2000', currency: 1}} : {})};
}

function historyPage(owner, sessionid) {
	const first = historyChunk(1);
	return `<!DOCTYPE html><html><body><div id="account_pulldown">${owner}</div>
<table class="wallet_history_table"><thead><tr><th class="wht_date">日期</th><th class="wht_items">物品</th><th class="wht_type">类型</th><th class="wht_total">总计</th></tr></thead>
<tbody>${first.html}
<tr id="more_history"><td colspan="6"><a id="load_more_button">加载更多交易</a></td></tr></tbody></table>
<script>var g_sessionID = "${sessionid}"; var g_historyCursor = ${first.cursor ? JSON.stringify(first.cursor) : 'null'};</script></body></html>`;
}

// 不认识的路径返回 null(交给外网拦截)
function fakeStore(url, init) {
	const headers = Object.fromEntries(Object.entries((init && init.headers) || {}).map(([key, value]) => [key.toLowerCase(), String(value)]));
	const owner = cookieValue(headers.cookie, 'steamLoginSecure');
	const body = init && init.body ? String(init.body) : '';
	const form = body && !body.startsWith('input_json=') ? Object.fromEntries(new URLSearchParams(body)) : {};
	const rawInput = body.startsWith('input_json=') ? decodeURIComponent(body.slice('input_json='.length)) : url.searchParams.get('input_json');
	const input = rawInput ? JSON.parse(rawInput) : null;
	const where = url.hostname + url.pathname;
	const json = value => new Response(JSON.stringify(value), {status: 200, headers: {'content-type': 'application/json'}});
	const packages = storePackages();
	const tokenOk = !!owner && url.searchParams.get('access_token') === 'WT-' + owner;

	switch (where) {
		// 账户页(查真实国家用),只在设了 FAKE_STORE_COUNTRY 时模拟,否则照旧被拦(其它测试的国家不受影响)。
		// 和真实 Steam 一样:第一次没有 browserid 会 302 回自己并下发 cookie
		case 'store.steampowered.com/account/': {
			const country = process.env.FAKE_STORE_COUNTRY;
			if (!country) {
				return null;
			}
			record({event: 'storeRequest', method: 'GET', path: where, owner});
			if (!owner) {
				return new Response('', {status: 302, headers: {location: 'https://store.steampowered.com/login/'}});
			}
			if (!cookieValue(headers.cookie, 'browserid')) {
				return new Response('', {status: 302, headers: {location: '/account/', 'set-cookie': 'browserid=4242; Path=/'}});
			}
			return new Response(`<div id="account_pulldown">${owner}</div><div id="application_config" data-config="{&quot;COUNTRY&quot;:&quot;${country}&quot;}"></div>`, {status: 200});
		}
		// 购买记录页:和账户页一样第一次 302 下发 browserid(cookie 里没 sessionid 的也一并下发);
		// 「加载更多」的表单 sessionid 必须和 cookie 里的一致,否则回 success: false
		case 'store.steampowered.com/account/history/': {
			record({event: 'storeRequest', method: 'GET', path: where, owner});
			if (!owner) {
				return new Response('', {status: 302, headers: {location: 'https://store.steampowered.com/login/'}});
			}
			if (!cookieValue(headers.cookie, 'browserid')) {
				const setCookies = [['set-cookie', 'browserid=4242; Path=/']];
				if (!cookieValue(headers.cookie, 'sessionid')) {
					setCookies.push(['set-cookie', `sessionid=store-${owner}; Path=/`]);
				}
				return new Response('', {status: 302, headers: [['location', '/account/history/?l=schinese'], ...setCookies]});
			}
			return new Response(historyPage(owner, cookieValue(headers.cookie, 'sessionid')), {status: 200});
		}
		case 'store.steampowered.com/account/AjaxLoadMoreHistory/': {
			record({event: 'storeRequest', method: 'POST', path: where, owner, form});
			if (!owner || !form.sessionid || form.sessionid !== cookieValue(headers.cookie, 'sessionid')) {
				return json({success: false});
			}
			return json(historyChunk(Number(form['cursor[wallet_txnid]'])));
		}
		case 'store.steampowered.com/api/packagedetails': {
			record({event: 'storeRequest', method: 'GET', path: where, owner, query: Object.fromEntries(url.searchParams)});
			const ids = String(url.searchParams.get('packageids') || '').split(',');
			return json(Object.fromEntries(ids.map(id => {
				const pkg = packages[id];
				if (!pkg) {
					return [id, {success: false}];
				}
				const data = {name: pkg.name, apps: [{id: pkg.appid || 0, name: pkg.name}]};
				if (pkg.free) {
					data.is_free_license = true;
				} else {
					data.price = {currency: 'USD', initial: pkg.final, final: pkg.final, discount_percent: 0};
				}
				return [id, {success: true, data}];
			})));
		}
		case 'store.steampowered.com/pointssummary/ajaxgetasyncconfig':
			record({event: 'storeRequest', method: 'GET', path: where, owner});
			return json(owner ? {success: 1, data: {webapi_token: 'WT-' + owner}} : {success: 1, data: {}});
		case 'api.steampowered.com/IShoppingCartService/CreateNewShoppingCart/v1/': {
			record({event: 'storeRequest', method: 'POST', path: where, owner});
			if (!tokenOk) {
				return new Response('Unauthorized', {status: 401});
			}
			const gid = String(8800000000 + ++store.seq);
			store.carts.set(gid, {owner, items: []});
			return json({response: {gidshoppingcart: gid}});
		}
		case 'api.steampowered.com/IShoppingCartService/AddPackages/v1/': {
			record({event: 'storeRequest', method: 'POST', path: where, owner, input});
			const cart = store.carts.get(String(input && input.gidshoppingcart));
			if (!tokenOk || !cart || cart.owner !== owner) {
				return json({response: {}});
			}
			for (const item of input.cart_items || []) {
				if (packages[item.packageid]) {
					cart.items.push(Number(item.packageid));
				}
			}
			return json({response: {contents: {lineitems: cart.items.map(packageid => ({packageid}))}}});
		}
		case 'api.steampowered.com/ICheckoutService/ValidateCart/v1/': {
			record({event: 'storeRequest', method: 'GET', path: where, owner});
			const cart = store.carts.get(String(input && input.gidshoppingcart));
			if (!tokenOk || !cart) {
				return json({response: {}});
			}
			const subtotal = cartTotal(cart.items, packages);
			const wallet = storeWallet(owner);
			const money = cents => ({amount_in_cents: String(cents), formatted_amount: '$' + (cents / 100).toFixed(2)});
			return json({response: {estimated_totals: {subtotal: money(subtotal), wallet_balance: money(wallet), exceeding_wallet_balance: money(Math.max(0, subtotal - wallet))}}});
		}
		case 'checkout.steampowered.com/checkout/inittransaction/': {
			record({event: 'storeRequest', method: 'POST', path: where, owner, form});
			const cart = store.carts.get(String(form.gidShoppingCart));
			if (!owner || form.sessionid !== cookieValue(headers.cookie, 'sessionid') || !cart || cart.owner !== owner) {
				return json({success: 2});
			}
			const transid = String(7700000000 + ++store.seq);
			store.txns.set(transid, {owner, items: cart.items.slice(), done: false, detail: null});
			return json({success: 1, transid, paymentmethod: 'steamaccount'});
		}
		case 'checkout.steampowered.com/checkout/getfinalprice/': {
			record({event: 'storeRequest', method: 'GET', path: where, owner});
			const txn = store.txns.get(String(url.searchParams.get('transid')));
			if (!txn || txn.owner !== owner) {
				return json({success: 2});
			}
			return json({success: 1, base: cartTotal(txn.items, packages), discount: 0, tax: 0, shipping: 0, importfee: 0, currencycode: 1});
		}
		case 'checkout.steampowered.com/checkout/finalizetransaction/': {
			record({event: 'storeRequest', method: 'POST', path: where, owner, form});
			const txn = store.txns.get(String(form.transid));
			if (!txn || txn.owner !== owner) {
				return json({success: 2});
			}
			const owned = store.owned.get(owner) || new Set();
			const total = cartTotal(txn.items, packages);
			if (txn.items.some(id => owned.has(id))) {
				txn.detail = 9;
			} else if (total > storeWallet(owner)) {
				txn.detail = 2;
			} else {
				store.wallets.set(owner, storeWallet(owner) - total);
				txn.items.forEach(id => owned.add(id));
				store.owned.set(owner, owned);
				txn.detail = 0;
			}
			txn.done = true;
			return json({success: 22});
		}
		case 'checkout.steampowered.com/checkout/transactionstatus/': {
			record({event: 'storeRequest', method: 'GET', path: where, owner});
			const txn = store.txns.get(String(url.searchParams.get('transid')));
			if (!txn || !txn.done) {
				return json({success: 22});
			}
			return json({success: txn.detail === 0 ? 1 : 2, purchaseresultdetail: txn.detail});
		}
	}
	return null;
}

// ===== 假社区库存 =====
// steamcommunity.com/inventory/<steamID>/730/2:两页共 3 件(第一页 2 件,带 more_items / last_assetid)。
// FAKE_INVENTORY_FILE 里写 {"private": true} 时回 403(和库存设为私密时一样),写了 assets + descriptions 就一页回这些;测试随时改这个文件。
function fakeInventory(url, init) {
	const headers = Object.fromEntries(Object.entries((init && init.headers) || {}).map(([key, value]) => [key.toLowerCase(), String(value)]));
	const owner = cookieValue(headers.cookie, 'steamLoginSecure');
	record({event: 'inventoryRequest', path: url.pathname, query: Object.fromEntries(url.searchParams), owner});
	let scenario = {};
	try {
		scenario = process.env.FAKE_INVENTORY_FILE ? JSON.parse(fs.readFileSync(process.env.FAKE_INVENTORY_FILE, 'utf8')) : {};
	} catch (_) {}
	if (!owner || scenario.private) {
		return new Response('Forbidden', {status: 403});
	}
	const json = value => new Response(JSON.stringify(value), {status: 200, headers: {'content-type': 'application/json'}});
	const listed = listedAssets(owner);
	const {assets, descriptions, custom} = inventoryData(scenario);
	const left = assets.filter(asset => !listed.has(String(asset.assetid)));
	if (custom) {
		return json({success: 1, total_inventory_count: left.length, assets: left, descriptions});
	}
	// 默认两页:第一页 101、102,第二页 103
	const first = left.filter(asset => asset.assetid !== '103');
	if (!url.searchParams.get('start_assetid')) {
		return json({success: 1, more_items: 1, last_assetid: '102', total_inventory_count: left.length, descriptions, assets: first});
	}
	return json({success: 1, total_inventory_count: left.length, descriptions, assets: left.filter(asset => asset.assetid === '103')});
}

/** 假库存的全部物品:FAKE_INVENTORY_FILE 里给了 assets + descriptions 就用它(custom),否则默认 3 件 */
function inventoryData(scenario) {
	if (!scenario) {
		try {
			scenario = process.env.FAKE_INVENTORY_FILE ? JSON.parse(fs.readFileSync(process.env.FAKE_INVENTORY_FILE, 'utf8')) : {};
		} catch (_) {
			scenario = {};
		}
	}
	if (Array.isArray(scenario.assets) && Array.isArray(scenario.descriptions)) {
		return {assets: scenario.assets, descriptions: scenario.descriptions, custom: true};
	}
	const rifle = {
		classid: '1', instanceid: '0', name: 'AK-47 | 红线 (久经沙场)', market_hash_name: 'AK-47 | Redline (Field-Tested)', tradable: 1, marketable: 1, icon_url: 'ak',
		tags: [{category: 'Type', internal_name: 'CSGO_Type_Rifle', localized_tag_name: '步枪'}, {category: 'Rarity', internal_name: 'Rarity_Legendary_Weapon', localized_tag_name: '保密', color: 'd32ce6'}, {category: 'Exterior', internal_name: 'WearCategory2', localized_tag_name: '久经沙场'}]
	};
	const key = {
		classid: '2', instanceid: '0', name: '武器箱钥匙', market_hash_name: 'CS:GO Case Key', tradable: 0, marketable: 0,
		owner_descriptions: [{value: 'Tradable After Feb 03, 2099 (7:00:00) GMT'}], tags: [{category: 'Type', internal_name: 'CSGO_Tool_WeaponCase_KeyTag', localized_tag_name: '钥匙'}]
	};
	return {
		assets: [{assetid: '101', classid: '1', instanceid: '0', amount: '1'}, {assetid: '102', classid: '2', instanceid: '0', amount: '1'}, {assetid: '103', classid: '1', instanceid: '0', amount: '1'}],
		descriptions: [rifle, key],
		custom: false
	};
}

// ===== 假交易报价隐私设置页 =====
function fakeTradeUrlPage(url, init) {
	const headers = Object.fromEntries(Object.entries((init && init.headers) || {}).map(([key, value]) => [key.toLowerCase(), String(value)]));
	if (!cookieValue(headers.cookie, 'steamLoginSecure')) {
		return new Response('', {status: 302, headers: {location: 'https://steamcommunity.com/login/home/'}});
	}
	const steamId = url.pathname.split('/')[2];
	const link = `https://steamcommunity.com/tradeoffer/new/?partner=${BigInt(steamId) & 0xFFFFFFFFn}&amp;token=demo${steamId.slice(-4)}`;
	return new Response(`<html><body><input class="trade_offer_access_url" id="trade_offer_access_url" type="text" value="${link}" readonly></body></html>`,
		{status: 200, headers: {'content-type': 'text/html'}});
}

// ===== 假 ECOSteam 开放平台 =====
// 场景文件 FAKE_ECO_FILE(启动时读一次,之后状态都在内存里):
// {partnerId, publicKey, balance: 20, steamAccounts: [{SteamId, NickName, TradeLink, ...}],
//  items: {<HashName>: {goodsName, listings: [价格, ...], qgMax}}, restock: false}
// 有 publicKey 时按官方 Python 示例的规则(参数名不分大小写排序、数组 / 对象写成紧凑 JSON)独立验签,验不过回 5004;
// PartnerId 不对回 5005。restock: true 时每次查行情都可能在原价附近补一件新在售(演示服务用,让页面有东西可看)。
const eco = {loaded: false, partnerId: '', publicKey: '', balance: 0, steamAccounts: [], items: new Map(), orders: new Map(), seq: 0, restock: false};

function ecoState() {
	if (!eco.loaded) {
		eco.loaded = true;
		let scenario = {};
		try {
			scenario = process.env.FAKE_ECO_FILE ? JSON.parse(fs.readFileSync(process.env.FAKE_ECO_FILE, 'utf8')) : {};
		} catch (_) {}
		eco.partnerId = String(scenario.partnerId || '');
		eco.publicKey = String(scenario.publicKey || '');
		eco.balance = Number(scenario.balance ?? 100);
		const steamId = String(scenario.steamId || '76561190100005555');
		// ECO 上绑定的 Steam 账号;默认只有 alpha(假 steam-user 按账号名长度算出来的 SteamID)
		eco.steamAccounts = Array.isArray(scenario.steamAccounts) ? scenario.steamAccounts : [{
			SteamId: steamId, NickName: '演示收货号', IsDefaultSteam: true, AccountStatus: 1, TradeLinkIsEnable: true, Remark: '',
			TradeLink: `https://steamcommunity.com/tradeoffer/new/?partner=${BigInt(steamId) & 0xFFFFFFFFn}&token=eco${steamId.slice(-4)}`
		}];
		eco.restock = !!scenario.restock;
		for (const [name, item] of Object.entries(scenario.items || {})) {
			const prices = item.listings || [];
			eco.items.set(name, {
				goodsName: item.goodsName || name,
				base: prices.length ? Math.min(...prices) : 1,
				qgMax: item.qgMax ?? null,
				listings: prices.map(price => ({goodsNum: ecoGoodsNum(), price}))
			});
		}
	}
	return eco;
}

function ecoGoodsNum() {
	eco.seq += 1;
	return `G${String(eco.seq).padStart(8, '0')}`;
}

function ecoRestock() {
	if (!eco.restock) {
		return;
	}
	for (const item of eco.items.values()) {
		if (item.listings.length < 25 && Math.random() < 0.35) {
			const price = Math.round(item.base * (0.92 + Math.random() * 0.16) * 100) / 100;
			item.listings.push({goodsNum: ecoGoodsNum(), price});
		}
	}
}

/** 官方 Python 示例 sign_data 的写法:sorted(key=str.lower),dict / list 用 json.dumps(separators=(',', ':')) */
function ecoSigningString(params) {
	return Object.keys(params)
		.filter(key => key !== 'Sign')
		.sort((a, b) => (a.toLowerCase() < b.toLowerCase() ? -1 : a.toLowerCase() > b.toLowerCase() ? 1 : 0))
		.map(key => `${key}=${typeof params[key] === 'object' ? JSON.stringify(params[key]) : String(params[key])}`)
		.join('&');
}

function fakeEco(url, init) {
	const state = ecoState();
	const body = init && init.body ? JSON.parse(String(init.body)) : {};
	record({event: 'ecoRequest', path: url.pathname, body});
	const reply = (code, msg, data) => new Response(JSON.stringify({ResultCode: String(code), ResultMsg: msg, ResultData: data}),
		{status: 200, headers: {'content-type': 'application/json'}});
	const ok = data => reply(0, '成功', data);
	if (state.partnerId && body.PartnerId !== state.partnerId) {
		return reply(5005, '身份ID无效', null);
	}
	if (!body.Timestamp || Math.abs(Date.now() / 1000 - Number(body.Timestamp)) > 300) {
		return reply(5003, '时间戳已失效', null);
	}
	if (state.publicKey) {
		const pem = `-----BEGIN PUBLIC KEY-----\n${state.publicKey}\n-----END PUBLIC KEY-----\n`;
		let valid = false;
		try {
			valid = require('node:crypto').verify('sha256', Buffer.from(ecoSigningString(body), 'utf8'), pem, Buffer.from(String(body.Sign || ''), 'base64'));
		} catch (_) {}
		if (!valid) {
			return reply(5004, '验签失败', null);
		}
	}
	const nameOf = target => [...state.items].find(([, item]) => item === target)[0];
	const placeOrder = (merchantNo, item, listing) => {
		item.listings.splice(item.listings.indexOf(listing), 1);
		state.balance = Math.round((state.balance - listing.price) * 100) / 100;
		const orderNo = `DB${String(++state.seq).padStart(10, '0')}`;
		state.orders.set(String(merchantNo), {orderNo, goodsNum: listing.goodsNum, name: nameOf(item), price: listing.price});
		return {OrderNo: orderNo, MerchantNo: merchantNo, PaymentPrice: listing.price, UsedWaitSettlementMoney: 0};
	};
	const duplicate = merchantNo => {
		const order = state.orders.get(String(merchantNo));
		return order ? reply(7008, '商户号重复', {OrderIdList: [order.orderNo]}) : null;
	};
	switch (url.pathname) {
		case '/Api/Merchant/GetTotalMoney':
			return ok({UserName: 'e2e', Money: state.balance, LockMoney: 0, PurchaseMoney: 0, PurchaseFrozenMoney: 0, WaitSettlementMoney: 0});
		case '/Api/Merchant/QuerySteamAccountPageList':
			return ok({PageIndex: 1, PageSize: 100, TotalRecord: state.steamAccounts.length, PageResult: state.steamAccounts});
		case '/Api/Market/BatchSearchSellingPrice': {
			ecoRestock();
			const out = [];
			for (const name of body.HashName || []) {
				const item = state.items.get(name);
				if (item) {
					const prices = item.listings.map(listing => listing.price);
					out.push({HashName: name, GoodsName: item.goodsName, MinPrice: prices.length ? String(Math.min(...prices)) : '0',
						SellCount: String(prices.length), QGMaxPrice: item.qgMax == null ? '0' : String(item.qgMax)});
				}
			}
			return ok(out);
		}
		case '/Api/Market/SellGoodsList': {
			const item = state.items.get(body.HashName);
			// 故意不按价格排:调用方自己排
			const list = (item ? [...item.listings].reverse() : [])
				.map(listing => ({GoodsNum: listing.goodsNum, HashName: body.HashName, GoodsName: item.goodsName, SellingPrice: listing.price}));
			return ok({PageIndex: 1, PageSize: Number(body.PageSize) || 20, TotalRecord: list.length, PageResult: list});
		}
		case '/Api/open/buy/BuyByGoodsNum': {
			const dup = duplicate(body.MerchantNo);
			if (dup) {
				return dup;
			}
			let found = null;
			for (const item of state.items.values()) {
				const listing = item.listings.find(entry => entry.goodsNum === body.GoodsNum);
				if (listing) {
					found = {item, listing};
				}
			}
			if (!found) {
				return reply(7005, '商品不可购买', null);
			}
			if (Math.abs(found.listing.price - Number(body.Price)) > 1e-9) {
				return reply(7009, '商品价格发生变化，不可购买', {NewPrice: found.listing.price});
			}
			if (state.balance < found.listing.price) {
				return reply(1, '余额不足,请充值或者使用其他支付方式', null);
			}
			return ok(placeOrder(body.MerchantNo, found.item, found.listing));
		}
		case '/Api/open/buy/BuyByHashName': {
			const dup = duplicate(body.MerchantNo);
			if (dup) {
				return dup;
			}
			const item = state.items.get(body.HashName);
			const listing = item && item.listings.filter(entry => entry.price <= Number(body.Price)).sort((a, b) => a.price - b.price)[0];
			if (!listing) {
				return reply(1, '没有符合条件的商品', null);
			}
			if (state.balance < listing.price) {
				return reply(1, '余额不足,请充值或者使用其他支付方式', null);
			}
			return ok([placeOrder(body.MerchantNo, item, listing)]);
		}
		case '/Api/Merchant/CheckTradeLink':
			// 是某个绑定账号当前的链接、token 不以 bad 开头才算有效
			return ok(state.steamAccounts.some(account => account.TradeLink === body.TradeLink) && !/token=bad/.test(String(body.TradeLink)));
		case '/Api/Merchant/UserSteamHandle': {
			// 用 refreshToken 重新取链接:假 Steam 发的 RT-GOOD- 开头才认;换一个新 token 的链接
			if (!/^RT-GOOD-/.test(String(body.RefreshToken || ''))) {
				return reply(1, 'Steam登录状态已失效', null);
			}
			const steamId = String(body.SteamID || '');
			const tradeLink = `https://steamcommunity.com/tradeoffer/new/?partner=${BigInt(steamId) & 0xFFFFFFFFn}&token=new${steamId.slice(-4)}`;
			const existing = state.steamAccounts.find(account => account.SteamId === steamId);
			if (existing) {
				existing.TradeLink = tradeLink;
				existing.TradeLinkIsEnable = true;
			} else {
				state.steamAccounts.push({SteamId: steamId, NickName: steamId, Remark: '', AccountStatus: 1, IsDefaultSteam: false, TradeLinkIsEnable: true, TradeLink: tradeLink});
			}
			return ok({SteamId: steamId, Apikey: '', TradeLink: tradeLink, InventoryPublic: true});
		}
		case '/Api/Merchant/ImportSteamGuardAccount': {
			// 令牌 JSON 按原文解析(17 位 SteamID 不舍入);密码 pw-wrong 当作密码错;同一个 SteamID 再绑就更新分组
			let guard = null;
			try {
				guard = JSON.parse(String(body.GuardContent || ''), (key, value, context) =>
					typeof value === 'number' && !Number.isSafeInteger(value) && context && /^-?\d+$/.test(context.source) ? context.source : value);
			} catch (_) {}
			if (!guard || !guard.shared_secret) {
				return reply(2001, '令牌内容格式错误', false);
			}
			if (!body.Account || !body.Password || body.Password === 'pw-wrong') {
				return reply(1, 'Steam账号或密码错误', false);
			}
			const steamId = String((guard.Session && guard.Session.SteamID) || '');
			if (!/^\d{17}$/.test(steamId)) {
				return reply(2001, '令牌里没有有效的SteamID', false);
			}
			const existing = state.steamAccounts.find(account => account.SteamId === steamId);
			if (existing) {
				existing.GroupName = body.GroupName || existing.GroupName || '';
			} else {
				state.steamAccounts.push({
					SteamId: steamId, NickName: body.Account, Remark: body.Account, GroupName: body.GroupName || '', AccountStatus: 1, IsDefaultSteam: false,
					TradeLinkIsEnable: true, TradeLink: `https://steamcommunity.com/tradeoffer/new/?partner=${BigInt(steamId) & 0xFFFFFFFFn}&token=eco${steamId.slice(-4)}`
				});
			}
			return ok(true);
		}
		case '/Api/open/order/OrderStatusQuery': {
			const rows = [];
			for (const merchantNo of body.MerchantNos || []) {
				const order = state.orders.get(String(merchantNo));
				if (order) {
					rows.push({OrderNum: order.orderNo, MerchantNo: String(merchantNo), OrderAmount: order.price, OrderState: '等待发货', OrderStateCode: 1});
				}
			}
			return ok(rows);
		}
	}
	return new Response('not found', {status: 404});
}

// ===== 外网拦截 =====
const FIXED_USD_RATES = {result: 'success', base_code: 'USD', rates: {USD: 1, EUR: 0.9, GBP: 0.78, CNY: 7.1, UYU: 40, JPY: 150, RUB: 90}};
const realFetch = globalThis.fetch;
globalThis.fetch = async function offlineFetch(input, init) {
	const url = new URL(typeof input === 'string' || input instanceof URL ? String(input) : input.url);
	if (url.hostname === '127.0.0.1' || url.hostname === 'localhost' || url.hostname === '[::1]') {
		return realFetch(input, init);
	}
	if (url.hostname.endsWith('.youpin898.com')) {
		return fakeUu(url, init);
	}
	if (url.hostname === 'openapi.ecosteam.cn') {
		return fakeEco(url, init);
	}
	if (url.hostname === 'steamcommunity.com' && url.pathname.startsWith('/market/')) {
		return fakeMarket(url, init);
	}
	if (url.hostname === 'steamcommunity.com' && url.pathname.startsWith('/mobileconf/')) {
		return fakeMobileconf(url, init);
	}
	// Steam 时间(求购确认签 key 用)
	if (url.origin + url.pathname === 'https://api.steampowered.com/ITwoFactorService/QueryTime/v1/') {
		record({event: 'timeOffset'});
		return new Response(JSON.stringify({response: {server_time: String(Math.floor(Date.now() / 1000))}}), {status: 200, headers: {'content-type': 'application/json'}});
	}
	if (url.hostname === 'steamcommunity.com' && /^\/inventory\/\d+\/730\/2$/.test(url.pathname)) {
		return fakeInventory(url, init);
	}
	if (url.hostname === 'steamcommunity.com' && /^\/profiles\/\d{17}\/tradeoffers\/privacy$/.test(url.pathname)) {
		return fakeTradeUrlPage(url, init);
	}
	if (['store.steampowered.com', 'api.steampowered.com', 'checkout.steampowered.com'].includes(url.hostname)) {
		const reply = fakeStore(url, init);
		if (reply) {
			return reply;
		}
	}
	if (url.origin + url.pathname === 'https://open.er-api.com/v6/latest/USD') {
		return new Response(JSON.stringify(FIXED_USD_RATES), {status: 200, headers: {'content-type': 'application/json'}});
	}
	record({event: 'blockedFetch', url: url.origin + url.pathname});
	throw new TypeError(`e2e 离线环境:不允许访问外部地址 ${url.origin}`);
};
