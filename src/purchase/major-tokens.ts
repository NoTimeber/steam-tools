// CS2 Major 代币:查余额、激活买来的代币、查贴纸价格。兑换贴纸(9209)还没有抓包确认过,这里不提供。
//
// 依据 SteamDatabase/GameTracking-CS2:
//   - 余额:SO 缓存里的 CSOAccountSeasonalOperation(season_value = 赛季编号,redeemable_balance = 代币余额);
//   - 激活:游戏结账界面对代币物品调 UseTool,这里发 UseItemRequest(1025) + CMsgUseItem。不可逆:激活后代币不能退款;
//   - 价格:VolatileShopSubscribe(9228),回包同号,payload 是 Valve LZMA 压缩的 CMsgVolatileContainerPricesheet
//     (用真实回包核对过;回包会原样存一份到 dumpDir,格式变了照着它改)。
// 激活的消息内容是按公开定义推断的,没有真实回包样本。

import {writeFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {join} from 'node:path';
import type {EventEmitter} from 'node:events';
import {ensureGameSession, waitForGcConnection} from '../steam/gc-client.ts';
import {CS2_APP_ID} from '../steam/games.ts';
import {decompressValveLzma, isValveLzma} from '../steam/price-sheet.ts';
import {findOnlineAttempt, isAttemptOnline} from '../steam/attempts.ts';
import type {Attempt} from '../steam/session-manager.ts';
import {CMsgVolatileShopSubscribe, extractSoObjects, extractWelcomeObjects, GcBaseMessages, GcProtos, MSG} from '../terminal/protocol.ts';
import type {GcItem, ProtoType, SoObject} from '../terminal/protocol.ts';

const require = createRequire(import.meta.url);
const protobuf = require('protobufjs') as {parse(source: string, options: {keepCase: boolean}): {root: {lookupType(name: string): ProtoType}}};

/** 当前 Major。换届时照 panorama/scripts/generated/items_event_current_generated_store.js 的 g_ActiveTournamentInfo 改 */
export const ACTIVE_MAJOR = Object.freeze({
	name: '新加坡 2026',
	/** credits_id:余额所在的赛季编号 */
	seasonId: 13,
	/** itemid_charge:代币商品 */
	tokenDefIndex: 5409,
	/** itemid_dynamic_stickers / itemid_champion_stickers:贴纸价格所在的容器 */
	stickerContainers: [5416, 5425] as readonly number[]
});

/** CSOAccountSeasonalOperation 的 SO type_id(client.dll 里登记了 40 和 41,一个给客户端、一个给游戏服务器) */
const SEASONAL_OPERATION_SO_TYPES: ReadonlySet<number> = new Set([40, 41]);
/** 属性 upgrade level:一份代币的枚数;物品上没带时用 items_game 里的默认值 */
const ATTR_UPGRADE_LEVEL = 268;
const DEFAULT_TOKENS_PER_ITEM = 100;
const STICKER_DEF_INDEX = 1209;
const POLL_MS = 100;
const BALANCE_SETTLE_MS = 2000;

export const CMsgVolatileContainerPricesheet = protobuf.parse(`
syntax = "proto2";
message CMsgVolatileContainerPricesheet {
	message Entry {
		optional fixed64 key = 1;
		optional uint32 cost = 2;
		optional sint32 trend = 3;
		optional uint32 low = 4;
		optional uint32 high = 5;
	}
	optional uint32 version = 1;
	repeated Entry entries = 2;
}
`, {keepCase: true}).root.lookupType('CMsgVolatileContainerPricesheet');

export interface TokenItem {
	itemId: string;
	amount: number;
}

export interface MajorAccount {
	account: string;
	gcConnected: boolean;
	/** 已激活、可以用的代币;null = 还没读到(没连过 CS2) */
	balance: number | null;
	/** 买了还没激活的代币 */
	inactive: TokenItem[];
}

export interface StickerPrice {
	/** 印花编号 */
	stickerId: number;
	name: string;
	/** 现价(枚);打折时低于 regularPrice */
	price: number;
	regularPrice: number;
}

export interface ActivateResult {
	/** 代币已从库存里消失(或余额变多);false = 发出去了但没等到变化 */
	confirmed: boolean;
	amount: number;
	account: MajorAccount;
}

interface ClientState {
	/** 收到过带内容的 SO 缓存 */
	loaded: boolean;
	balance: number;
	/** 容器 → 最近一次回包的 payload */
	payloads: Map<number, Buffer>;
}

interface GcClient extends EventEmitter {
	sendToGC(appid: number, msgType: number, header: Record<string, unknown>, payload: Uint8Array): void;
}

export interface MajorTokensOptions {
	attempts(): Iterable<Attempt>;
	addLog(attempt: Attempt, level: string, message: string): void;
	/** 印花编号 → 名称 */
	stickerName(stickerId: number): string;
	/** 这个账号有没有正在跑的内购任务(切到 CS2 会断开它的 TF2 GC) */
	isBusy(accountName: string): boolean;
	/** 价格回包留样目录 */
	dumpDir: string;
	timeoutMs?: number;
	logger?: Pick<Console, 'warn'>;
}

function majorError(message: string, statusCode: number): Error & {statusCode: number} {
	return Object.assign(new Error(message), {statusCode});
}

/** 价目表的键 → 印花编号;键是 0xF<<60 | 印花编号<<16 | 1209,其它物品返回 0 */
export function stickerIdFromFauxId(key: string): number {
	const id = BigInt(key);
	return id >> 60n === 0xFn && Number(id & 0xFFFFn) === STICKER_DEF_INDEX ? Number((id >> 16n) & 0xFFFFFFFFn) : 0;
}

/** payload 是压缩的就先解压。价格取法和游戏商店界面一致:high 是原价,low 比它低就是打折价;两个都没有时用 cost。解不出印花返回空数组 */
export async function parseStickerPrices(payload: Buffer): Promise<Array<Omit<StickerPrice, 'name'>>> {
	let entries: Array<{key?: unknown; cost?: number; low?: number; high?: number}>;
	try {
		const sheet = isValveLzma(payload) ? await decompressValveLzma(payload) : payload;
		entries = CMsgVolatileContainerPricesheet.decode(sheet).entries || [];
	} catch {
		return [];
	}
	const prices = [];
	for (const entry of entries) {
		const stickerId = stickerIdFromFauxId(String(entry.key ?? 0));
		const regularPrice = Number(entry.high || entry.cost || 0);
		const low = Number(entry.low || 0);
		if (stickerId && regularPrice > 0) {
			prices.push({stickerId, price: low > 0 && low < regularPrice ? low : regularPrice, regularPrice});
		}
	}
	return prices;
}

function tokenAmount(item: GcItem): number {
	const attribute = (item.attribute || []).find(entry => Number(entry.def_index) === ATTR_UPGRADE_LEVEL);
	const bytes = attribute?.value_bytes ? Buffer.from(attribute.value_bytes) : null;
	return bytes && bytes.length >= 4 ? bytes.readUInt32LE(0) : DEFAULT_TOKENS_PER_ITEM;
}

function inactiveTokens(attempt: Attempt): TokenItem[] {
	const inventory = (attempt.csgo as {inventory?: GcItem[]} | null)?.inventory;
	return (Array.isArray(inventory) ? inventory : [])
		.filter(item => Number(item.def_index) === ACTIVE_MAJOR.tokenDefIndex)
		.map(item => ({itemId: String(item.id), amount: tokenAmount(item)}));
}

async function until(done: () => boolean, timeoutMs: number): Promise<boolean> {
	const deadline = Date.now() + timeoutMs;
	while (!done()) {
		if (Date.now() >= deadline) {
			return false;
		}
		await new Promise(resolve => setTimeout(resolve, POLL_MS));
	}
	return true;
}

export function createMajorTokens(options: MajorTokensOptions) {
	const timeoutMs = options.timeoutMs ?? 15000;
	const logger = options.logger ?? console;
	const states = new WeakMap<object, ClientState>();
	/** 正在激活的账号:同一账号一次只激活一份 */
	const activating = new Set<string>();

	function readBalance(state: ClientState, objects: SoObject[]): void {
		for (const object of objects) {
			if (!SEASONAL_OPERATION_SO_TYPES.has(Number(object.type_id)) || !object.data.length) {
				continue;
			}
			const operation = GcProtos.CSOAccountSeasonalOperation!.decode(object.data);
			if (Number(operation.season_value) === ACTIVE_MAJOR.seasonId) {
				state.balance = Number(operation.redeemable_balance || 0);
			}
		}
	}

	function onMessage(state: ClientState, msgType: number, payload: Buffer): void {
		if (msgType === MSG.ClientWelcome) {
			const objects = extractWelcomeObjects(payload);
			if (objects.length) {
				// 欢迎消息带的是全量:里面没有这届的记录就是没有代币
				state.loaded = true;
				state.balance = 0;
				readBalance(state, objects);
			}
		} else if (msgType === MSG.VolatileShopSubscribe) {
			const message = CMsgVolatileShopSubscribe.decode(payload);
			if (message.payload?.length) {
				state.payloads.set(Number(message.defidx), Buffer.from(message.payload));
			}
		} else {
			// 不是 SO 消息时是空数组
			readBalance(state, extractSoObjects(msgType, payload));
		}
	}

	/** 监听这个客户端的 GC 消息(幂等)。要在 GC 欢迎消息之前挂上,余额在欢迎消息里 */
	function attach(attempt: Attempt): void {
		const client = attempt.client as unknown as GcClient | null;
		if (!client || states.has(client)) {
			return;
		}
		const state: ClientState = {loaded: false, balance: 0, payloads: new Map()};
		states.set(client, state);
		client.on('receivedFromGC', (appid: unknown, msgType: unknown, payload: unknown) => {
			if (Number(appid) !== CS2_APP_ID || !Buffer.isBuffer(payload)) {
				return;
			}
			try {
				onMessage(state, Number(msgType), payload);
			} catch (err) {
				logger.warn('[major] GC 消息解析出错:', err instanceof Error ? err.message : err);
			}
		});
	}

	function stateOf(attempt: Attempt): ClientState | undefined {
		return attempt.client ? states.get(attempt.client) : undefined;
	}

	function view(attempt: Attempt): MajorAccount {
		const state = stateOf(attempt);
		return {
			account: attempt.accountName,
			gcConnected: !!attempt.cs2GcConnected,
			balance: state?.loaded ? state.balance : null,
			inactive: inactiveTokens(attempt)
		};
	}

	function attemptOf(accountName: unknown): Attempt {
		const attempt = findOnlineAttempt(options.attempts(), accountName);
		if (!attempt || !attempt.csgo) {
			throw majorError('账号不在线', 404);
		}
		return attempt;
	}

	function connectedAttempt(accountName: unknown): {attempt: Attempt; state: ClientState; client: GcClient} {
		const attempt = attemptOf(accountName);
		const state = stateOf(attempt);
		if (!attempt.cs2GcConnected || !state) {
			throw majorError('该账号还没连接 CS2,请先点「读取」', 409);
		}
		return {attempt, state, client: attempt.client as unknown as GcClient};
	}

	/** 在线账号的代币情况,只读已有数据,不连 GC */
	function list(): {major: string; accounts: MajorAccount[]} {
		const accounts = Array.from(options.attempts())
			.filter(attempt => isAttemptOnline(attempt) && !!attempt.csgo)
			.map(view)
			.sort((left, right) => left.account.localeCompare(right.account, 'zh-CN'));
		return {major: ACTIVE_MAJOR.name, accounts};
	}

	/** 连上 CS2 GC 并读余额和未激活的代币 */
	async function load(accountName: unknown): Promise<MajorAccount> {
		const attempt = attemptOf(accountName);
		if (!attempt.cs2GcConnected) {
			if (options.isBusy(attempt.accountName)) {
				throw majorError('该账号有正在进行的内购任务,请等它结束', 409);
			}
			ensureGameSession(attempt, 'cs2');
			await waitForGcConnection(attempt, 'cs2', timeoutMs);
		}
		return view(attempt);
	}

	/** 激活一份代币(不可逆,激活后不能退款) */
	async function activate(accountName: unknown, itemIdInput: unknown): Promise<ActivateResult> {
		const {attempt, state, client} = connectedAttempt(accountName);
		const itemId = String(itemIdInput || '');
		const token = inactiveTokens(attempt).find(item => item.itemId === itemId);
		if (!token) {
			throw majorError('库存里没有这份未激活的代币,请重新读取', 404);
		}
		if (activating.has(attempt.id)) {
			throw majorError('该账号正在激活代币,请稍等', 409);
		}
		activating.add(attempt.id);
		try {
			const balanceBefore = state.balance;
			const balanceUp = () => state.balance > balanceBefore;
			options.addLog(attempt, 'warn', `[Major代币] 激活 ${token.amount} 枚代币 item=${itemId}(激活后不能退款)`);
			client.sendToGC(CS2_APP_ID, MSG.UseItemRequest, {}, GcBaseMessages.CMsgUseItem!.encode({item_id: itemId}).finish());
			const confirmed = await until(() => balanceUp() || !inactiveTokens(attempt).some(item => item.itemId === itemId), timeoutMs);
			if (confirmed) {
				// 物品消失和余额更新是两条消息,先后不定
				await until(balanceUp, Math.min(BALANCE_SETTLE_MS, timeoutMs));
			}
			options.addLog(attempt, confirmed ? 'info' : 'warn', confirmed
				? `[Major代币] 激活完成,余额 ${state.balance}`
				: '[Major代币] 激活请求已发出,但没等到库存或余额变化');
			return {confirmed, amount: token.amount, account: view(attempt)};
		} finally {
			activating.delete(attempt.id);
		}
	}

	function dump(container: number, payload: Buffer): void {
		try {
			writeFileSync(join(options.dumpDir, `cs2-major-prices-${container}.bin`), payload);
		} catch (err) {
			logger.warn('[major] 价格回包留样失败:', err instanceof Error ? err.message : err);
		}
	}

	/** 用这个账号查全部贴纸的价格,便宜的在前 */
	async function prices(accountName: unknown): Promise<StickerPrice[]> {
		const {attempt, state, client} = connectedAttempt(accountName);
		const containers = ACTIVE_MAJOR.stickerContainers;
		for (const container of containers) {
			state.payloads.delete(container);
			client.sendToGC(CS2_APP_ID, MSG.VolatileShopSubscribe, {}, CMsgVolatileShopSubscribe.encode({defidx: container}).finish());
		}
		await until(() => containers.every(container => state.payloads.has(container)), timeoutMs);

		const found = new Map<number, StickerPrice>();
		const missing: number[] = [];
		const unreadable: number[] = [];
		for (const container of containers) {
			const payload = state.payloads.get(container);
			if (!payload) {
				missing.push(container);
				continue;
			}
			dump(container, payload);
			const parsed = await parseStickerPrices(payload);
			if (!parsed.length) {
				unreadable.push(container);
			}
			for (const price of parsed) {
				found.set(price.stickerId, {...price, name: options.stickerName(price.stickerId)});
			}
		}
		const problem = [
			missing.length ? `没有返回价格的容器: ${missing.join(', ')}` : '',
			unreadable.length ? `价格格式无法识别的容器: ${unreadable.join(', ')}(原始数据已保存到 ${options.dumpDir})` : ''
		].filter(Boolean).join(';');
		if (problem) {
			options.addLog(attempt, 'warn', `[Major代币] ${problem}`);
		}
		if (!found.size) {
			throw majorError(`没有查到贴纸价格。${problem}`, 502);
		}
		return [...found.values()].sort((left, right) => left.price - right.price || left.name.localeCompare(right.name, 'zh-CN'));
	}

	return {attach, list, load, activate, prices};
}

export type MajorTokens = ReturnType<typeof createMajorTokens>;
