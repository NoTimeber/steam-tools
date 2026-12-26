// 用 Node 版的代码造测试数据,全是假账号。用法:node make-node-fixture.mjs <steam-tools 目录> <输出目录>
import {mkdirSync, rmSync, writeFileSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {pathToFileURL} from 'node:url';

const [root, out] = process.argv.slice(2).map(path => resolve(path));
const load = path => import(pathToFileURL(join(root, 'src', path)).href);
const {openDatabase, migrate} = await load('core/db.ts');
const {createVault} = await load('core/vault.ts');
const {MIGRATIONS} = await load('store/schema.ts');
const {createSettingsStore} = await load('store/settings.ts');
const {createAccountStore} = await load('store/accounts.ts');
const {createAccountGroupStore} = await load('store/account-groups.ts');
const {createMaFileStore} = await load('store/mafiles.ts');
const {createSteamSessionStore} = await load('store/steam-sessions.ts');
const {createLoginIntentStore} = await load('store/login-intents.ts');
const {createProxyStore, newStoredProxy, emptyProxyConfig} = await load('store/proxies.ts');

rmSync(out, {recursive: true, force: true});
mkdirSync(out, {recursive: true});
const key = Buffer.alloc(32, 5);
writeFileSync(join(out, 'fake-master.key'), key.toString('base64') + '\n');
const vault = createVault(key);
const db = openDatabase(join(out, 'steam-tools.db'));
migrate(db, MIGRATIONS);
const settings = createSettingsStore(db);
settings.set('vault.keyId', vault.keyId);
createAccountStore(db, vault, settings).replaceAll([
	{accountName: 'Fake_One', password: '假密码 1', steamID: '76561198000000001', balance: 12.34, currency: 23, hasWallet: true},
	{accountName: 'fake2', password: 'x'}
]);
const groups = createAccountGroupStore(db);
groups.assign(['Fake_One'], groups.create('主力').id);
createMaFileStore(db, vault).put('Fake_One', {account_name: 'Fake_One', identity_secret: 'aWRlbnRpdHk=', shared_secret: 'c2hhcmVk'});
createSteamSessionStore(db, vault).put('Fake_One', {accountName: 'Fake_One', steamID: '76561198000000001', refreshToken: '假的.refresh.token', cookies: []});
createLoginIntentStore(db).setOnline('Fake_One', true);
const proxy = newStoredProxy({host: 'proxy.example.com', port: 80, username: 'u', password: 'p:w'});
createProxyStore(settings, vault).save({...emptyProxyConfig(), proxies: [proxy], accounts: {fake2: {mode: 'bind', proxyIds: [proxy.id], groupIds: []}}});
db.exec('PRAGMA wal_checkpoint(TRUNCATE)');
db.close();
