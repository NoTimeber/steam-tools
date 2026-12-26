// CS2 Major 代币:从 HTTP 接口读余额、激活、查贴纸价格(假 GC 见 support/offline-preload.cjs 的 FAKE_MAJOR_TOKENS)。

import {after, before, describe, test} from 'node:test';
import assert from 'node:assert/strict';
import {randomBytes} from 'node:crypto';
import {existsSync, mkdirSync, writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {Client, removeDir, sleep, startServer, tempDir} from './support/server.ts';
import type {TestServer} from './support/server.ts';

describe('Major 代币', () => {
	const password = randomBytes(9).toString('base64url');
	let appRoot: string;
	let server: TestServer;
	let client: Client;

	before(async () => {
		appRoot = tempDir('major');
		mkdirSync(join(appRoot, 'data', 'config'), {recursive: true});
		writeFileSync(join(appRoot, 'data', 'config', 'accounts.json'), JSON.stringify([{accountName: 'alpha', password: 'pw-good'}]));
		server = await startServer({appRoot, env: {APP_PASSWORD: password, FAKE_MAJOR_TOKENS: '1'}});
		client = new Client(server.baseUrl);
		await client.login(password);
		await client.post('/api/login', {accountName: 'alpha'});
		for (let i = 0; i < 80 && !(await client.get('/api/purchase/major')).json.accounts?.length; i++) {
			await sleep(100);
		}
	});

	after(async () => {
		await server?.kill();
		removeDir(appRoot);
	});

	test('读取 → 激活 → 查价格', async () => {
		const before = await client.get('/api/purchase/major');
		assert.deepEqual(before.json.accounts, [{account: 'alpha', gcConnected: false, balance: null, inactive: []}]);

		const loaded = await client.post('/api/purchase/major/load', {account: 'alpha'});
		assert.deepEqual(loaded.json.account, {account: 'alpha', gcConnected: true, balance: 0, inactive: [{itemId: '5550001', amount: 100}]}, loaded.text);

		const activated = await client.post('/api/purchase/major/activate', {account: 'alpha', itemId: '5550001'});
		assert.equal(activated.json.confirmed, true, activated.text);
		assert.deepEqual([activated.json.account.balance, activated.json.account.inactive], [100, []]);
		assert.equal((await client.post('/api/purchase/major/activate', {account: 'alpha', itemId: '5550001'})).status, 404, '不能重复激活');
		assert.equal(server.steamEvents().filter(event => event.event === 'sendToGC' && event.msgType === 1025).length, 1);

		const prices = await client.post('/api/purchase/major/prices', {account: 'alpha'});
		assert.deepEqual(prices.json.prices, [
			{stickerId: 11814, price: 15, regularPrice: 25, name: 'MOUZ | Singapore 2026'},
			{stickerId: 11815, price: 60, regularPrice: 150, name: 'MOUZ (Foil) | Singapore 2026'}
		], prices.text);
		assert.ok(existsSync(join(server.dataDir, 'price-sheets', 'cs2-major-prices-5416.bin')), '价格回包留样');
		assert.ok(!server.steamEvents().some(event => event.event === 'sendToGC' && event.msgType === 9209), '不发兑换消息');
	});
});
