// 币种相关的静态表(从 app/server.js 和 app/services/currency-rates.js 移来)。

// Steam 钱包币种 ID → ISO 代码
export const CURRENCY_ID_TO_ISO: Readonly<Record<string, string>> = Object.freeze({
	1: 'USD',
	2: 'GBP',
	3: 'EUR',
	4: 'CHF',
	5: 'RUB',
	6: 'PLN',
	7: 'BRL',
	8: 'JPY',
	9: 'NOK',
	10: 'IDR',
	11: 'MYR',
	12: 'PHP',
	13: 'SGD',
	14: 'THB',
	15: 'VND',
	16: 'KRW',
	17: 'TRY',
	18: 'UAH',
	19: 'MXN',
	20: 'CAD',
	21: 'AUD',
	22: 'NZD',
	23: 'CNY',
	24: 'INR',
	25: 'CLP',
	26: 'PEN',
	27: 'COP',
	28: 'ZAR',
	29: 'HKD',
	30: 'TWD',
	31: 'SAR',
	32: 'AED',
	34: 'ARS',
	35: 'ILS',
	36: 'BYN',
	37: 'KZT',
	38: 'KWD',
	39: 'QAR',
	40: 'CRC',
	41: 'UYU',
	42: 'BGN',
	43: 'HRK',
	44: 'CZK',
	45: 'DKK',
	46: 'HUF'
});

/** 钱包币种 ID → ISO;未知或空为 '' */
export function currencyIdToIso(currency: unknown): string {
	if (currency == null || currency === '') {
		return '';
	}
	return String(CURRENCY_ID_TO_ISO[String(currency)] || '').trim().toUpperCase();
}

// ISO 代码 → GC 商店币种编号。GC 商店(内购)用自己的一套编号,和上面的钱包币种 ID 不同且互相重叠
// (例如 4:钱包是 CHF,商店是 BRL)。来源:Valve source-sdk-2013 的 game/shared/econ/econ_store.h,enum ECurrency。
export const CURRENCY_ISO_TO_STORE_ID: Readonly<Record<string, number>> = Object.freeze({
	USD: 0,
	GBP: 1,
	EUR: 2,
	RUB: 3,
	BRL: 4,
	JPY: 8,
	NOK: 9,
	IDR: 10,
	MYR: 11,
	PHP: 12,
	SGD: 13,
	THB: 14,
	VND: 15,
	KRW: 16,
	TRY: 17,
	UAH: 18,
	MXN: 19,
	CAD: 20,
	AUD: 21,
	NZD: 22,
	PLN: 23,
	CHF: 24,
	CNY: 25,
	TWD: 26,
	HKD: 27,
	INR: 28,
	AED: 29,
	SAR: 30,
	ZAR: 31,
	COP: 32,
	PEN: 33,
	CLP: 34,
	ARS: 35,
	CRC: 36,
	ILS: 37,
	KWD: 38,
	QAR: 39,
	UYU: 40,
	KZT: 41,
	BYN: 42
});

const STORE_ID_TO_ISO: ReadonlyMap<number, string> = new Map(Object.entries(CURRENCY_ISO_TO_STORE_ID).map(([iso, id]) => [id, iso]));

/** GC 商店币种编号 → ISO;0(USD 或没填,分不清)和未知为 '' */
export function storeCurrencyIdToIso(currency: unknown): string {
	return STORE_ID_TO_ISO.get(Number(currency || 0) || -1) ?? '';
}

/** 2~3 位字母的国家/地区代码转大写,其它一律 '' */
export function normalizeCountryCode(value: unknown): string {
	const country = String(value || '').trim().toUpperCase();
	return /^[A-Z]{2,3}$/.test(country) ? country : '';
}

// 币种 → 对应国家/地区代码,用于从钱包币种推断账号国家。
// 故意不含 USD:很多国家/地区的 Steam 钱包都是美元,推不出国家。
export const CURRENCY_ISO_TO_COUNTRY: Readonly<Record<string, string>> = Object.freeze({
	AED: 'AE',
	ARS: 'AR',
	AUD: 'AU',
	BGN: 'BG',
	BRL: 'BR',
	BYN: 'BY',
	CAD: 'CA',
	CHF: 'CH',
	CLP: 'CL',
	CNY: 'CN',
	COP: 'CO',
	CRC: 'CR',
	CZK: 'CZ',
	DKK: 'DK',
	EUR: 'EU',
	GBP: 'GB',
	HKD: 'HK',
	HRK: 'HR',
	HUF: 'HU',
	IDR: 'ID',
	ILS: 'IL',
	INR: 'IN',
	JPY: 'JP',
	KRW: 'KR',
	KWD: 'KW',
	KZT: 'KZ',
	MYR: 'MY',
	MXN: 'MX',
	NOK: 'NO',
	NZD: 'NZ',
	PEN: 'PE',
	PHP: 'PH',
	PLN: 'PL',
	QAR: 'QA',
	RUB: 'RU',
	SAR: 'SA',
	SGD: 'SG',
	THB: 'TH',
	TRY: 'TR',
	TWD: 'TW',
	UAH: 'UA',
	UYU: 'UY',
	VND: 'VN',
	ZAR: 'ZA'
});
