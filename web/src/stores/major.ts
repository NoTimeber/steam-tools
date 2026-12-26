// CS2 Major 代币:各在线账号的余额和未激活代币、激活、查贴纸价格。

import {reactive} from 'vue';
import {api, errorText} from '../api/http.ts';
import {addLog} from './logs.ts';

export interface TokenItem {
	itemId: string;
	amount: number;
}

export interface MajorAccount {
	account: string;
	gcConnected: boolean;
	/** null = 还没读到 */
	balance: number | null;
	inactive: TokenItem[];
}

export interface StickerPrice {
	stickerId: number;
	name: string;
	price: number;
	regularPrice: number;
}

export const major = reactive({
	name: '',
	accounts: [] as MajorAccount[],
	error: '',
	/** 正在读取 / 激活 / 查价格的账号 */
	busy: new Set<string>(),
	prices: [] as StickerPrice[],
	pricesAt: '',
	loadingPrices: false
});

function mergeAccount(account: MajorAccount): void {
	const index = major.accounts.findIndex(item => item.account === account.account);
	if (index >= 0) {
		major.accounts[index] = account;
	}
}

async function withAccount(name: string, failed: string, run: () => Promise<void>): Promise<void> {
	major.busy.add(name);
	major.error = '';
	try {
		await run();
	} catch (err) {
		major.error = `${name}: ${failed}: ${errorText(err)}`;
		addLog('error', major.error);
	} finally {
		major.busy.delete(name);
	}
}

export async function loadMajor(): Promise<void> {
	major.error = '';
	try {
		const data = await api.get<{major: string; accounts: MajorAccount[]}>('/api/purchase/major');
		major.name = data.major;
		major.accounts = data.accounts;
	} catch (err) {
		major.error = errorText(err);
	}
}

export function loadAccount(name: string): Promise<void> {
	return withAccount(name, '读取代币失败', async () => {
		mergeAccount((await api.post<{account: MajorAccount}>('/api/purchase/major/load', {account: name})).account);
	});
}

export function activateToken(name: string, token: TokenItem): Promise<void> {
	return withAccount(name, '激活代币失败', async () => {
		const result = await api.post<{confirmed: boolean; amount: number; account: MajorAccount}>('/api/purchase/major/activate', {account: name, itemId: token.itemId});
		mergeAccount(result.account);
		if (result.confirmed) {
			addLog('success', `${name}: 已激活 ${result.amount} 枚代币,余额 ${result.account.balance ?? '未知'}`);
		} else {
			major.error = `${name}: 激活请求已发出,但没等到 GC 确认。请先到游戏里核对,不要直接重复激活`;
			addLog('warn', major.error);
		}
	});
}

export async function loadPrices(name: string): Promise<void> {
	major.loadingPrices = true;
	await withAccount(name, '查询贴纸价格失败', async () => {
		major.prices = (await api.post<{prices: StickerPrice[]}>('/api/purchase/major/prices', {account: name})).prices;
		major.pricesAt = new Date().toLocaleString('zh-CN', {hour12: false});
		addLog('success', `已查到 ${major.prices.length} 种贴纸的代币价格`);
	});
	major.loadingPrices = false;
}
