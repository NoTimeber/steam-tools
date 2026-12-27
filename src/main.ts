// Steam 工具台服务端入口:读配置、打开加密库、组装各业务模块、挂 HTTP 路由和 socket.io、监听端口、优雅关机。
// 业务逻辑都在各模块里(src/<模块>/index.ts),路由在 src/<模块>/routes.ts;这里只做组装。
//
// 运行:node src/main.ts(Node 24 直接跑 TypeScript,不需要构建)。

// 这两个 import 必须在最前面:先加载 .env,再加载 GC 库并修好 protobuf 共享根(见各自文件头)
import {APP_DIR, APP_ROOT, WEB_DIST_DIR} from './core/env.ts';
import {GlobalOffensive, TeamFortress2} from './steam/gc-libs.ts';

import {existsSync, mkdirSync} from 'node:fs';
import {createServer} from 'node:http';
import {createRequire} from 'node:module';
import {dirname, join} from 'node:path';
import type {Server as SocketServer} from 'socket.io';
import {loadConfig} from './config.ts';
import {readJsonFileSafe, writeFileAtomic, writeJsonAtomic} from './core/atomic-file.ts';
import {createAuth} from './core/auth.ts';
import {createOriginCheck, parseCookieSecure, parseTrustProxy} from './core/http.ts';
import {createSelfUpdate} from './core/self-update.ts';
import {createVersionCheck} from './core/version-check.ts';
import {openStore} from './store/index.ts';
import type {Store} from './store/index.ts';
import {loadNameDb} from './items/names.ts';
import {describeGcItem, loadItemsGameSchema, stickerKitName} from './items/schema.ts';
import type {ItemSchema} from './items/schema.ts';
import {createFingerprintStore} from './steam/fingerprint.ts';
import {createSessionManager, safeName} from './steam/session-manager.ts';
import type {SteamClient} from './steam/session-manager.ts';
import {currencyIdToIso} from './steam/currencies.ts';
import {installMicroTxnHooks} from './steam/microtxn.ts';
import type {SteamUserClass} from './steam/microtxn.ts';
import {findAttemptByKey, listAccountRefs, listCookieFlowAccounts} from './steam/attempts.ts';
import {useCommunityProxy} from './steam/community.ts';
import {createGcModuleAttacher} from './steam/gc-modules.ts';
import {LOCAL_CM_FALLBACKS} from './steam/cm-fallback.ts';
import {createAccountService, createProfiles, resolveAccountCountry} from './accounts/index.ts';
import {accountRoutes} from './accounts/routes.ts';
import {createInventoryService} from './inventory/index.ts';
import {inventoryRoutes} from './inventory/routes.ts';
import {createTerminalService} from './terminal/index.ts';
import {terminalRoutes} from './terminal/routes.ts';
import {createPurchaseService} from './purchase/index.ts';
import {purchaseRoutes} from './purchase/routes.ts';
import {createUuService} from './uu/index.ts';
import {uuRoutes} from './uu/routes.ts';
import {createMarketService} from './market/index.ts';
import {marketRoutes} from './market/routes.ts';
import {createBuyGameService} from './buygame/index.ts';
import {buyGameRoutes} from './buygame/routes.ts';
import {createWalletService} from './wallet/index.ts';
import {walletRoutes} from './wallet/routes.ts';
import {createEcoService} from './eco/index.ts';
import {ecoRoutes} from './eco/routes.ts';
import {createProxyService} from './proxy/index.ts';
import {proxyRoutes} from './proxy/routes.ts';
import {createUsageMeter} from './proxy/usage.ts';
import {accountKey} from './store/accounts.ts';
import {createWebApp} from './web/app.ts';
import {debugOnly} from './web/http.ts';
import {systemRoutes} from './web/system-routes.ts';

const require = createRequire(import.meta.url);

interface SteamUserModule extends SteamUserClass {
	new (options: Record<string, unknown>): SteamClient;
	EConnectionProtocol: {WebSocket: number};
	EResult?: Record<string, number>;
}

const SteamUser = require('steam-user') as SteamUserModule;
const SteamTotp = require('steam-totp') as {generateAuthCode(sharedSecret: string): string};
const {Server} = require('socket.io') as typeof import('socket.io');

const config = loadConfig(process.env, {appRoot: APP_ROOT, appDir: APP_DIR, webDir: WEB_DIST_DIR});

mkdirSync(config.steamUserDir, {recursive: true});
mkdirSync(config.cookiesDir, {recursive: true});
mkdirSync(config.priceSheetDir, {recursive: true});
mkdirSync(config.catalogCacheDir, {recursive: true});
mkdirSync(config.legacy.uuDir, {recursive: true});

// 不存在返回 null;损坏时先备份坏文件再返回 null(见 src/core/atomic-file.ts)
const readJson = (file: string) => readJsonFileSafe(file);

// ===== 物品 schema(CS2 / TF2)=====
const cs2Schema = loadItemsGameSchema(config.schema.cs2ItemsGame, {
	localizationFile: config.schema.cs2Schinese,
	englishLocalizationFile: config.schema.cs2English
});
if (cs2Schema.error) {
	console.warn('[items_game] failed to load schema:', cs2Schema.error);
}
const tf2Schema = loadItemsGameSchema(config.schema.tf2ItemsGame, {
	localizationFile: existsSync(config.schema.tf2Schinese) ? config.schema.tf2Schinese : config.schema.tf2English,
	englishLocalizationFile: config.schema.tf2English
});
if (tf2Schema.error) {
	console.warn('[tf2 items_game] failed to load schema:', tf2Schema.error);
}

// ===== HTTP / socket.io / 口令鉴权 =====
// 写操作和 WebSocket 握手的 CSRF 兜底:浏览器带的 Origin 必须和请求的 Host 同域,或在 ALLOWED_ORIGINS 里
const isAllowedOrigin = createOriginCheck(config.http.allowedOrigins);
const auth = createAuth({
	envPassword: config.auth.envPassword,
	authFile: config.authFile,
	// 登录会话存盘(只存 token 的哈希):服务重启、改代码自动重启后不用重新输口令
	sessionFile: join(dirname(config.authFile), 'auth-sessions.json'),
	ttlMs: config.auth.sessionTtlMs,
	cookieSecure: parseCookieSecure(config.http.cookieSecure),
	setupToken: config.auth.setupToken
});

// ===== 加密数据库 =====
// 账户名单、maFile、Steam session、UU token/发货配置、ECO 私钥/扫货流水都存在这里(敏感字段 AES-256-GCM)。
// 首次启动时把旧版明文 JSON 导入,原文件挪到 data/_migrated_plaintext/ 下等你确认后删除。
// 主密钥:MASTER_KEY 环境变量 > MASTER_KEY_FILE > <安装根>/secrets/master.key(开发环境缺失时自动生成)。
let store: Store;
try {
	store = openStore({
		dataDir: config.dataDir,
		defaultKeyFile: config.defaultKeyFile,
		env: process.env,
		legacy: config.legacy
	});
} catch (err) {
	console.error('[store] 打开数据库失败:', err && (err as Error).message ? (err as Error).message : err);
	process.exit(1);
}

const httpServer = createServer((req, res) => {
	// socket.io 自己处理 /socket.io/ 的请求(握手鉴权见下面的 io.use)
	if (String(req.url || '').startsWith('/socket.io/')) {
		return;
	}
	app(req, res);
});
const io: SocketServer = new Server(httpServer, {
	allowRequest: (req, callback) => callback(null, isAllowedOrigin(req.headers))
});
io.use(auth.socketAuth);
io.on('connection', socket => {
	socket.emit('hello', {ts: Date.now()});
});

// ===== 账号资料、Steam 会话 =====
// 账户指纹(machineID / machineName / User-Agent),按账号名稳定复用
const fingerprints = createFingerprintStore({
	dataDir: config.dataDir,
	log: (level, message) => console.log(`[fingerprint:${level}] ${message}`)
});

// 账号资料:maFile、会话 cookies(加密库)+ 旧版 cookies 文件 / account_cache.json(只读)
const profiles = createProfiles({
	mafiles: store.mafiles,
	sessions: store.sessions,
	cookiesDir: config.cookiesDir,
	accountCacheFile: config.accountCacheFile,
	readJson
});

// 代理用量:经代理的 Steam 网页请求按天、代理、账号、类型累计,30 秒写一次库
const proxyUsage = createUsageMeter({db: store.db});

// Steam 代理池:代理、代理组、账号 / 账户分组的绑定,只给 Steam 的请求用(ECO / 悠悠照旧直连)。
// 走 fetch 的 Steam 请求按 Cookie 里的 SteamID 认账号;steamcommunity(手机确认、交易报价)按要设的 cookie 选
const proxy = createProxyService({
	store: store.proxies,
	accountGroups: {
		groupOf: accountName => store.groups.members().get(accountKey(accountName)) ?? '',
		exists: id => store.groups.list().some(group => group.id === id)
	},
	usage: proxyUsage,
	onChange: () => io.emit('proxies:update', proxy.state()),
	accountForSteamId: steamId => {
		for (const attempt of sessions.attempts.values()) {
			if (attempt.steamID === steamId) {
				return attempt.accountName;
			}
		}
		const stored = store.accounts.list().find(account => profiles.local(account.accountName).steamID === steamId
			|| String(store.sessions.get(safeName(account.accountName))?.steamID || '') === steamId);
		return stored?.accountName ?? '';
	},
	testUrl: config.proxyTestUrl || undefined
});
useCommunityProxy(cookies => proxy.proxyForCookies(cookies));

// 库存:CS2 物品名靠本地 schema 描述 GC 物品;库存数量变了推送会话;库存页替账号连 CS2 GC 时写会话日志
const inventory = createInventoryService({
	describeGcItem: item => describeGcItem(cs2Schema, item),
	cookiesFor: profiles.cookiesFor,
	fetch: proxy.fetch,
	emit: attempt => sessions.emit(attempt),
	addLog: (attempt, level, message) => sessions.addLog(attempt, level, message)
});

// CS2 终端机:报价皮肤中文名用 ByMykel 皮肤库(data/cs2-skin-db.json 缓存,app/data/ 随包副本),揭示过的报价记在 data/terminal-offers.json
const terminal = createTerminalService({
	findAttempt: key => findAttemptByKey(sessions.attempts, key),
	addLog: (attempt, level, message) => sessions.addLog(attempt, level, message),
	inventory,
	describeGcItem: item => describeGcItem(cs2Schema, item),
	historyFile: join(config.dataDir, 'terminal-offers.json'),
	skinCacheFile: join(config.dataDir, 'cs2-skin-db.json'),
	skinBundledFile: join(config.appDir, 'data', 'cs2-skin-db.json'),
	readJson,
	writeJson: writeJsonAtomic,
	writeCompactJson: (file, value) => writeJsonAtomic(file, value, 0)
});

// 新建 Steam 客户端时挂 CS2/TF2 GC 模块;终端机和 Major 代币在 CS2 模块上挂 GC 消息监听
const gcModules = createGcModuleAttacher({
	GlobalOffensive,
	TeamFortress2,
	events: {addLog: (attempt, level, message) => sessions.addLog(attempt, level, message), emit: attempt => sessions.emit(attempt)},
	inventory,
	onCs2Module: attempt => {
		purchase.major.attach(attempt);
		terminal.attach(attempt);
	}
});

// Steam 登录会话。sessions.attempts 是会话表(id -> attempt),内购/库存/UU 等直接读它。
const sessions = createSessionManager({
	createClient(fingerprint, accountName) {
		const clientOptions: Record<string, unknown> = {
			dataDirectory: config.steamUserDir,
			// 长连接因空闲/CM 轮换/网络抖动断开后,让 steam-user 用已存的 refreshToken 自动重连重登
			// (会重新触发 loggedOn→webSession,状态与 cookie 自动恢复)。会话管理里的重连看门狗再做兜底。
			autoRelogin: true,
			renewRefreshTokens: true,
			webCompatibilityMode: true,
			protocol: SteamUser.EConnectionProtocol.WebSocket
		};
		// 覆盖 machineID 格式(去掉库默认特征、每账号稳定随机);UA 注入 steam-user 的 web 请求。
		if (Array.isArray(fingerprint.machineIdFormat) && fingerprint.machineIdFormat.length === 3) {
			clientOptions.machineIdFormat = fingerprint.machineIdFormat;
		}
		if (fingerprint.userAgent) {
			clientOptions.additionalHeaders = {'User-Agent': fingerprint.userAgent};
		}
		// 登录连接(CM WebSocket)和取网页 cookie 都走这个账号的 Steam 代理;改了代理要重新登录才换
		const httpProxy = proxy.proxyFor(accountName);
		if (httpProxy) {
			clientOptions.httpProxy = httpProxy;
		}
		return new SteamUser(clientOptions);
	},
	getFingerprint: accountName => fingerprints.getAccountFingerprint(accountName),
	generateAuthCode: sharedSecret => SteamTotp.generateAuthCode(sharedSecret),
	// 被顶号/会话被替换/封禁/密码错:不自动重连(避免与你在别处的登录抢号/无效硬冲)
	fatalEResults: new Set(['LoggedInElsewhere', 'LogonSessionReplaced', 'AccountDisabled', 'Banned', 'InvalidPassword']
		.map(name => (SteamUser.EResult || {})[name])
		.filter((value): value is number => typeof value === 'number')),
	cmFallbackServers: [...LOCAL_CM_FALLBACKS],
	sessions: store.sessions,
	intents: store.loginIntents,
	onChange: attempt => io.emit('attempt:update', sessions.publicAttempt(attempt)),
	onClientCreated: (attempt, client) => gcModules.attach(attempt, client),
	// 代理设了登录速率限制:这分钟的次数用完了就排队;账号绑定的代理都停用了不登
	queueLogon: (accountName, cancelled) => proxy.queueLogin(accountName, cancelled),
	refuseLogon: accountName => proxy.loginRefusal(accountName),
	onWebSession: attempt => accounts.refreshCountry(attempt),   // 后台查真实账户国家(USD 等无法从货币推断)
	currencyIdToIso,
	resolveWalletCountry: attempt => resolveAccountCountry({
		country: attempt.country,
		currency: attempt.currency,
		currencyISO: attempt.currencyISO
	}),
	timing: {
		loginTimeoutMs: config.sessions.loginTimeoutMs,
		loginRetryMax: config.sessions.loginRetryMax,
		reconnectIntervalMs: config.sessions.reconnectIntervalMs,
		reconnectGraceMs: config.sessions.reconnectGraceMs,
		reconnectMaxAttempts: config.sessions.reconnectMaxAttempts,
		restoreIntervalMs: config.sessions.restoreIntervalMs
	}
});
const attempts = sessions.attempts;
const findAttempt = (key: unknown) => findAttemptByKey(attempts, key);
const cookieFlowAccounts = () => listCookieFlowAccounts(attempts.values(), profiles.cookiesFor);

// 账号与登录路由的逻辑;拿到 WebSession 后查真实账户国家也在这里
const accounts = createAccountService({
	store, sessions, profiles, fetch: proxy.fetch,
	fingerprintOf: accountName => fingerprints.peekAccountFingerprint(accountName)
});

// ===== 业务模块 =====
// GC 内购下单时要响应 Steam 的钱包扣款授权请求(steam-user 本身不处理这条消息)
installMicroTxnHooks(SteamUser);

// 游戏内购:商品目录(内存 + data/purchase-catalogs 缓存)和下单任务
const purchase = createPurchaseService({
	attempts,
	events: sessions,
	emitTask: (event, task) => io.emit(event, task),
	schemas: {cs2: cs2Schema, tf2: tf2Schema},
	// 内购只声明了它用到的 schema 字段;传回来的就是上面这两个完整 schema
	describeGcItem: (schema, item) => describeGcItem(schema as ItemSchema, item),
	stickerName: stickerId => stickerKitName(cs2Schema, stickerId),
	cacheDir: config.catalogCacheDir,
	priceSheetDir: config.priceSheetDir,
	readJson,
	writeJson: writeJsonAtomic
});

// UU 发货:token 和发货配置在加密库(store.uu);上架时 UU 没给磨损,用外部检视服务兜底
const uu = createUuService({
	store: store.uu,
	attempts: () => attempts.values(),
	emit: (event, payload) => io.emit(event, payload),
	hasMaFile: accountName => profiles.local(accountName).hasMaFile,
	// 接受报价后的手机确认自己发 mobileconf,和市场求购一样按账号走代理、用 maFile 的 device_id
	fetch: proxy.fetch,
	deviceIdFor: accountName => profiles.local(accountName).deviceId,
	pollIntervalMs: config.uu.pollIntervalMs,
	inspect: {url: config.uu.inspectUrl, key: config.uu.inspectKey}
});

// CS2 饰品中英文名词库(随包 app/data/cs2-names-zh.json.gz,第一次用到才读):ECO 扫货、市场求购搜商品共用
const itemNames = loadNameDb(join(config.appDir, 'data', 'cs2-names-zh.json.gz'));

// 市场求购:账本 data/market-buyorders.json 只记本工具挂出的求购;item_nameid 先查缓存 data/market-nameids.json,
// 再查随程序打包的社区库 app/services/nameid-db/;按名字搜商品:CS2 搜这份词库,TF2 搜 nameid 库的英文名
const market = createMarketService({
	findAttempt,
	cookiesFor: profiles.cookiesFor,
	deviceIdFor: name => profiles.local(name).deviceId,
	fetch: proxy.fetch,
	names: itemNames,
	ledgerFile: join(config.dataDir, 'market-buyorders.json'),
	nameIdCacheFile: join(config.dataDir, 'market-nameids.json'),
	nameIdDbDir: join(config.appDir, 'services', 'nameid-db'),
	readJson,
	writeJson: writeJsonAtomic,
	writeText: (file, text) => writeFileAtomic(file, text, 'utf8')
});

// 买游戏:任务只在内存里(最多 50 个),进度经 socket.io 推送
const buyGame = createBuyGameService({
	findAttempt,
	cookiesFor: profiles.cookiesFor,
	refreshWebSession: attempt => sessions.refreshWebSession(attempt),
	fetch: proxy.fetch,
	emit: (event, task) => io.emit(event, task)
});

// 充值码兑换:没填密码的账号用本地 maFile / 旧 cookies 文件里的 refreshToken 登录,有 shared_secret 自动过令牌
const wallet = createWalletService({
	profileFor: accountName => profiles.local(accountName),
	proxyFor: accountName => proxy.proxyFor(accountName),
	queueLogin: accountName => proxy.queueLogin(accountName),
	emit: payload => io.emit('wallet:redeem', payload)
});

// ECO 扫货:PartnerId、RSA 私钥(加密)、设置、监控列表、购买流水在数据库(store.eco);到价自动买,运行状态重启后恢复。
// 收货账号从 ECO 上绑定的 Steam 账号里选(带交易链接);账户管理里的账号只用来认是谁
const eco = createEcoService({
	store: store.eco,
	names: itemNames,
	localAccounts: () => listAccountRefs(store.accounts.list().map(account => account.accountName), attempts.values(), {
		steamIdOf: accountName => profiles.local(accountName).steamID
			|| String(store.sessions.get(safeName(accountName))?.steamID || ''),
		cookiesFor: profiles.cookiesFor
	}),
	// 导入令牌绑定 ECO:SteamID 只用登录会话里记下的(精确值);名单和 maFile 里的可能被 JSON 舍入过
	guardSources: () => {
		const groupNames = new Map(store.groups.list().map(group => [group.id, group.name]));
		const members = store.groups.members();
		return store.accounts.list().map(account => ({
			account: account.accountName,
			steamId: String(store.sessions.get(safeName(account.accountName))?.steamID || ''),
			group: groupNames.get(members.get(accountKey(account.accountName)) ?? '') ?? '',
			hasMaFile: store.mafiles.has(account.accountName),
			hasPassword: !!account.password
		}));
	},
	// 更新交易链接:在线的用当前会话,否则用上次登录存下的 refreshToken;steamLoginSecure 有就带上
	steamTokens: accountName => {
		const attempt = findAttempt(accountName);
		const saved = store.sessions.get(safeName(accountName)) as {refreshToken?: unknown} | null;
		// 当前会话、上次存下的、maFile 里带的,取第一个没过期的(refreshToken 是 JWT,exp 是秒)
		const unexpired = (token: unknown) => {
			const text = String(token || '');
			let exp = NaN;
			try {
				exp = Number(JSON.parse(Buffer.from(text.split('.')[1] || '', 'base64url').toString('utf8')).exp);
			} catch {
				// 不是 JWT、读不出过期时间:当作能用,交给平台判断
			}
			return Number.isFinite(exp) && exp * 1000 <= Date.now() ? '' : text;
		};
		const refreshToken = [attempt?.refreshToken, saved?.refreshToken, profiles.local(accountName).refreshToken].map(unexpired).find(Boolean) ?? '';
		if (!refreshToken) {
			return null;
		}
		const secure = profiles.cookiesFor(attempt ?? {accountName}).find(cookie => cookie.startsWith('steamLoginSecure='));
		return {refreshToken, accessToken: secure ? secure.slice('steamLoginSecure='.length) : undefined};
	},
	guardCredentials: accountName => ({
		maFile: store.mafiles.get(accountName),
		password: store.accounts.get(accountName)?.password ?? ''
	}),
	emit: (event, payload) => io.emit(event, payload)
});

// 新版本提示:启动时先查一次,之后前端来问时过期了再查
const versionCheck = createVersionCheck({current: (require('../package.json') as {version: string}).version, repo: config.updateRepo});
void versionCheck.check();
// 面板「立即更新」:请求放进数据目录,宿主机上的更新器(deploy/install-updater.sh 装)执行,进度从只读的 updater 目录读
const selfUpdate = createSelfUpdate({dataDir: config.dataDir, updaterDir: config.updaterDir, log: message => console.log(message)});

// ===== 路由 =====
const debug = debugOnly(config.http.debugEndpoints);
const app = createWebApp({
	auth,
	isAllowedOrigin,
	trustProxy: parseTrustProxy(config.http.trustProxy),
	webDir: config.webDir,
	routes: [
		router => systemRoutes(router, {sessionCount: () => attempts.size, versionCheck, selfUpdate}),
		router => accountRoutes(router, {accounts, debug}),
		router => inventoryRoutes(router, {inventory, getAttempt: id => attempts.get(id), publicAttempt: sessions.publicAttempt}),
		router => terminalRoutes(router, {terminal}),
		router => purchaseRoutes(router, {purchase}),
		router => buyGameRoutes(router, {buyGame, listAccounts: cookieFlowAccounts, debug}),
		router => marketRoutes(router, {market, listAccounts: cookieFlowAccounts}),
		router => uuRoutes(router, {uu}),
		router => walletRoutes(router, {wallet}),
		router => ecoRoutes(router, {eco}),
		router => proxyRoutes(router, {proxy})
	]
});

// ===== 启动 =====
httpServer.listen(config.port, config.host, () => {
	const shownHost = config.host === '0.0.0.0' ? '<本机所有网卡>' : config.host;
	console.log(`Steam 工具台 listening on http://${shownHost}:${config.port}`);
	if (!auth.configured) {
		console.warn(`[auth] 尚未设置口令, 请用浏览器打开 /login 设置初始口令(设置前已锁定)`);
		console.warn(`[auth] 初始化令牌: ${auth.setupToken}  (本次启动有效;可用 SETUP_TOKEN 环境变量固定)`);
	}
});

// 未处理的 Promise 拒绝只记日志不退出:进程一退,所有在线 Steam 会话都会掉。
process.on('unhandledRejection', reason => {
	console.error('[unhandledRejection]', reason && (reason as Error).stack ? (reason as Error).stack : reason);
});

// docker stop / Ctrl+C:先登出所有 Steam 会话再退出;10 秒兜底强退。
let shuttingDown = false;
function shutdown(signal: string): void {
	if (shuttingDown) {
		return;
	}
	shuttingDown = true;
	console.log(`[shutdown] 收到 ${signal},登出 ${attempts.size} 个会话并关闭服务`);
	sessions.shutdown();   // 不改登录意图:下次启动照常自动恢复
	uu.stop();
	eco.stop();
	proxyUsage.stop();
	io.close();
	httpServer.close(() => process.exit(0));
	httpServer.closeAllConnections();
	setTimeout(() => process.exit(0), 10000).unref();
}
process.on('SIGTERM', () => shutdown('SIGTERM'));
process.on('SIGINT', () => shutdown('SIGINT'));

sessions.start();
if (config.sessions.restoreEnabled) {
	// 按登录意图恢复上次在线的账号:优先用保存的 refreshToken,失效再用名单里的密码 + maFile 令牌
	sessions.restoreAll(accountName => accounts.restoreCredentials(accountName));
}
purchase.catalog.preload();
uu.start();
eco.start();
