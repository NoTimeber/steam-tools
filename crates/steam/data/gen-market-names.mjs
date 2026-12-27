// 生成 market-names.tsv.gz:每行「英文市场名 \t 中文名 \t item_nameid」,按英文名的字节序排;CS2 在前,空一行,然后是 TF2。
// 用法:node crates/steam/data/gen-market-names.mjs ../steam-tools crates/steam/data/market-names.tsv.gz
// 来源(都取自网页版随包的文件):中文名 ByMykel/CSGO-API,nameid somespecialone/steam-market-ids。
import {readFileSync, writeFileSync} from 'node:fs';
import {gunzipSync, gzipSync} from 'node:zlib';

const [web, out] = process.argv.slice(2);
const read = file => readFileSync(`${web}/app/${file}`);
const zh = JSON.parse(gunzipSync(read('data/cs2-names-zh.json.gz'))).names;
// TF2 没有中文名词库,只给常用的配上(和国区市场一致)
const zhTf2 = {'Mann Co. Supply Crate Key': '曼恩公司补给箱钥匙'};

function table(names, ids) {
	return [...new Set([...Object.keys(names), ...Object.keys(ids)])]
		.sort((a, b) => Buffer.compare(Buffer.from(a), Buffer.from(b)))
		.map(name => [name, names[name] ?? '', ids[name] ?? ''].join('\t'))
		.join('\n');
}

const ids = game => JSON.parse(read(`services/nameid-db/${game}.json`));
writeFileSync(out, gzipSync(`${table(zh, ids('CS2'))}\n\n${table(zhTf2, ids('TF2'))}`, {level: 9}));
