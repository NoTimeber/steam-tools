import {test} from 'node:test';
import type {TestContext} from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {existsSync, mkdtempSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import type {Attempt} from '../steam/session-manager.ts';
import {CMsgVolatileShopSubscribe, GcBaseMessages, GcProtos} from '../terminal/protocol.ts';
import {ACTIVE_MAJOR, CMsgVolatileContainerPricesheet, createMajorTokens, parseStickerPrices, stickerIdFromFauxId} from './major-tokens.ts';

const fauxId = (stickerId: number, defIndex = 1209) => ((0xFn << 60n) | (BigInt(stickerId) << 16n) | BigInt(defIndex)).toString();
const encode = (type: {encode(body: Record<string, unknown>): {finish(): Uint8Array}}, body: Record<string, unknown>) => Buffer.from(type.encode(body).finish());
const operation = (season: number, balance: number) => encode(GcProtos.CSOAccountSeasonalOperation!, {season_value: season, redeemable_balance: balance});
const sheet = (entries: Array<Record<string, unknown>>) => encode(CMsgVolatileContainerPricesheet, {version: 1, entries});
/** 容器 5425 的真实回包,里面只有贴纸编号和价格 */
const REAL_SHEET_5425 = Buffer.from(
	'4c5a4d41c90100007f0000005d00000400000401179131c7abed0d8b89bcf97e90171418824b1bb8a3120e19f40aaee2' +
	'36ee99e0fe6d884419cf034b9a4c88bdd023b6b282b4dce7cf02d163077b57f3e3e9af3cfc724207eec9837db4676af2' +
	'dd99e5f3e4ac37a5e8d2e43583906b9a6647e73e6430664ac260277fe763119da0bd720ba8cafb7b0d666fb78996c400',
	'hex'
);
const level = (amount: number) => {
	const bytes = Buffer.alloc(4);
	bytes.writeUInt32LE(amount);
	return [{def_index: 268, value_bytes: bytes}];
};

class FakeClient extends EventEmitter {
	sent: Array<{msgType: number; payload: Buffer}> = [];
	onSend: (msgType: number, payload: Buffer) => void = () => {};

	sendToGC(appid: number, msgType: number, header: unknown, payload: Uint8Array) {
		assert.equal(appid, 730);
		assert.deepEqual(header, {}, 'protobuf 消息要带头');
		this.sent.push({msgType, payload: Buffer.from(payload)});
		this.onSend(msgType, Buffer.from(payload));
	}

	receive(msgType: number, payload: Buffer) {
		this.emit('receivedFromGC', 730, msgType, payload);
	}

	welcome(objects: Array<{type_id: number; object_data: Buffer[]}>) {
		this.receive(4004, encode(GcProtos.CMsgClientWelcome!, {version: 1, outofdate_subscribed_caches: [{objects}]}));
	}
}

function setup(t: TestContext, inventory: Array<Record<string, unknown>> = [], isBusy = false) {
	const dumpDir = mkdtempSync(join(tmpdir(), 'major-'));
	t.after(() => rmSync(dumpDir, {recursive: true, force: true}));
	const client = new FakeClient();
	const csgo = Object.assign(new EventEmitter(), {inventory});
	const attempt = {id: 'a1', accountName: 'alpha', status: 'web_session', client, csgo, cs2GcConnected: true} as unknown as Attempt;
	const major = createMajorTokens({
		attempts: () => [attempt], addLog: () => {}, stickerName: id => `印花 ${id}`, isBusy: () => isBusy, dumpDir, timeoutMs: 250, logger: {warn: () => {}}
	});
	major.attach(attempt);
	major.attach(attempt);
	assert.equal(client.listenerCount('receivedFromGC'), 1, '重复挂只算一次');
	return {client, csgo, attempt, major, dumpDir};
}

test('余额:欢迎消息里取本届的,之后跟着增量更新;没读到过是 null', t => {
	const {client, major} = setup(t);
	const balance = () => major.list().accounts[0]?.balance;
	assert.equal(balance(), null);
	client.welcome([{type_id: 41, object_data: [operation(12, 999), operation(ACTIVE_MAJOR.seasonId, 300)]}]);
	assert.equal(balance(), 300);
	client.receive(22, encode(GcProtos.CMsgSOSingleObject!, {type_id: 41, object_data: operation(ACTIVE_MAJOR.seasonId, 285)}));
	assert.equal(balance(), 285);
	client.receive(26, encode(GcProtos.CMsgSOMultipleObjects!, {objects_modified: [{type_id: 41, object_data: operation(12, 5)}]}));
	assert.equal(balance(), 285, '别的赛季不影响');
	client.welcome([{type_id: 1, object_data: [encode(GcProtos.CSOEconItem!, {id: 1})]}]);
	assert.equal(balance(), 0, '重连后全量里没有本届记录');
});

test('未激活代币:枚数取属性 268,没有就是 100', t => {
	const {major} = setup(t, [{id: '11', def_index: 5409, attribute: level(250)}, {id: '12', def_index: 5409, attribute: []}, {id: '13', def_index: 5309}]);
	assert.deepEqual(major.list().accounts[0]?.inactive, [{itemId: '11', amount: 250}, {itemId: '12', amount: 100}]);
});

test('激活:只发一次 UseItem,等物品消失和余额更新;别的物品不发', async t => {
	const {client, csgo, major} = setup(t, [{id: '11', def_index: 5409, attribute: level(100)}, {id: '13', def_index: 1200}]);
	client.welcome([{type_id: 41, object_data: [operation(ACTIVE_MAJOR.seasonId, 20)]}]);
	await assert.rejects(major.activate('alpha', '13'), {statusCode: 404});
	assert.equal(client.sent.length, 0);

	client.onSend = () => {
		setTimeout(() => csgo.inventory.shift(), 10);
		setTimeout(() => client.receive(22, encode(GcProtos.CMsgSOSingleObject!, {type_id: 41, object_data: operation(ACTIVE_MAJOR.seasonId, 120)})), 150);
	};
	const first = major.activate('alpha', '11');
	await assert.rejects(major.activate('alpha', '11'), {statusCode: 409});
	const result = await first;
	assert.deepEqual([result.confirmed, result.amount, result.account.balance, result.account.inactive], [true, 100, 120, []]);
	assert.deepEqual(client.sent.map(message => message.msgType), [1025]);
	assert.equal(String(GcBaseMessages.CMsgUseItem!.decode(client.sent[0]!.payload).item_id), '11');
});

test('激活没等到变化:如实返回未确认,不重发', async t => {
	const {client, major} = setup(t, [{id: '11', def_index: 5409}]);
	const result = await major.activate('alpha', '11');
	assert.equal(result.confirmed, false);
	assert.equal(client.sent.length, 1);
});

test('没连 CS2:激活和查价格拒绝;有内购任务在跑时不切游戏', async t => {
	const {attempt, client, major} = setup(t, [{id: '11', def_index: 5409}], true);
	attempt.cs2GcConnected = false;
	await assert.rejects(major.activate('alpha', '11'), {statusCode: 409});
	await assert.rejects(major.prices('alpha'), {statusCode: 409});
	await assert.rejects(major.load('alpha'), /正在进行的内购任务/);
	await assert.rejects(major.load('nobody'), {statusCode: 404});
	assert.equal(client.sent.length, 0);
});

test('贴纸 id 和价格:打折取 low,没有 low/high 用 cost,不是印花的跳过,乱码返回空', async () => {
	assert.equal(stickerIdFromFauxId(fauxId(11815)), 11815);
	assert.equal(stickerIdFromFauxId(fauxId(11815, 1355)), 0);
	assert.equal(stickerIdFromFauxId('11815'), 0);
	assert.deepEqual(await parseStickerPrices(sheet([
		{key: fauxId(11814), cost: 15, low: 15, high: 25},
		{key: fauxId(11815), cost: 150, low: 150, high: 150},
		{key: fauxId(11816), cost: 800},
		{key: fauxId(90, 1355), cost: 10}
	])), [
		{stickerId: 11814, price: 15, regularPrice: 25},
		{stickerId: 11815, price: 150, regularPrice: 150},
		{stickerId: 11816, price: 800, regularPrice: 800}
	]);
	assert.deepEqual(await parseStickerPrices(Buffer.from('not a price sheet')), []);
	assert.deepEqual(await parseStickerPrices(REAL_SHEET_5425.subarray(0, 60)), [], '压缩数据不完整');
});

test('真实回包:LZMA 压缩的价目表能解出全部贴纸', async () => {
	const prices = (await parseStickerPrices(REAL_SHEET_5425)).sort((left, right) => left.stickerId - right.stickerId);
	assert.deepEqual(prices.map(price => price.stickerId), Array.from({length: 20}, (_, index) => 12711 + index));
	assert.deepEqual(prices.slice(0, 4), [
		{stickerId: 12711, price: 15, regularPrice: 25},
		{stickerId: 12712, price: 60, regularPrice: 150},
		{stickerId: 12713, price: 200, regularPrice: 800},
		{stickerId: 12714, price: 750, regularPrice: 3000}
	]);
});

test('查价格:两个容器都订阅,合并排序,回包留样;只回一个也给结果', async t => {
	const {client, major, dumpDir} = setup(t);
	let answered: number[] = [];
	client.onSend = (msgType, payload) => {
		assert.equal(msgType, 9228);
		const defidx = Number(CMsgVolatileShopSubscribe.decode(payload).defidx);
		if (answered.includes(defidx)) {
			client.receive(9228, encode(CMsgVolatileShopSubscribe, {defidx, payload: sheet([{key: fauxId(defidx), low: defidx === 5416 ? 60 : 15, high: 150}])}));
		}
	};
	answered = [5416, 5425];
	assert.deepEqual((await major.prices('alpha')).map(price => [price.stickerId, price.name, price.price]), [[5425, '印花 5425', 15], [5416, '印花 5416', 60]]);
	assert.ok(existsSync(join(dumpDir, 'cs2-major-prices-5416.bin')));
	answered = [5416];
	assert.deepEqual((await major.prices('alpha')).map(price => price.stickerId), [5416]);
	answered = [];
	await assert.rejects(major.prices('alpha'), {statusCode: 502});
});
