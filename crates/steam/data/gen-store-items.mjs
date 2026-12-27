// 生成 store-items.tsv.gz 和 sticker-names.tsv.gz(内购页用),行的顺序就是显示顺序(分类、再按中文名拼音)。
//   store-items:   物品编号 \t 内部名 \t 本地化标记 \t 显示名 \t 分类;名字撞车时只有第一个物品(编号最小)留着内部名或标记
//   sticker-names: 印花编号 \t 中文名
// 用法:node crates/steam/data/gen-store-items.mjs ../steam-tools crates/steam/data
// 来源:网页版随包的 CS2 items_game.txt 和中文本地化文本,名称和分类用网页版自己的代码算,两边一致。
import {writeFileSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {pathToFileURL} from 'node:url';
import {gzipSync} from 'node:zlib';

const [web, out] = process.argv.slice(2);
const load = file => import(pathToFileURL(resolve(web, file)).href);
const {describeGcItem, loadItemsGameSchema, stickerKitName} = await load('src/items/schema.ts');
const {compareCatalogItems, createCatalogItemBuilder} = await load('src/purchase/catalog-items.ts');

const text = file => join(web, 'app/schema', file);
const schema = loadItemsGameSchema(text('items_game.txt'), {
	localizationFile: text('csgo_schinese.txt'),
	englishLocalizationFile: text('csgo_english.txt')
});
const builder = createCatalogItemBuilder({schemas: {cs2: schema, tf2: {items: {}}}, describeGcItem});
const clean = value => String(value ?? '').replace(/[\t\r\n]+/g, ' ').trim();
const save = (file, rows) => writeFileSync(join(out, file), gzipSync(rows.map(row => row.join('\t')).join('\n'), {level: 9}));

const taken = new Set();
const first = key => {
	if (!key || taken.has(key)) {
		return '';
	}
	taken.add(key);
	return key;
};
const items = [];
for (const [index, definition] of Object.entries(schema.items)) {
	const defIndex = Number(index);
	if (!(defIndex > 0)) {
		continue;
	}
	const name = first(clean(definition.name).toLowerCase());
	const token = first(clean(definition.item_name).toLowerCase().replace(/^#/, ''));
	items.push({...builder.buildItem(defIndex, {USD: 1}), keys: [name, token]});
}
items.sort(compareCatalogItems);
save('store-items.tsv.gz', items.map(item => [item.def_index, ...item.keys, clean(item.name), item.category]));

const kits = Object.keys(schema.stickerKits ?? schema.sticker_kits ?? {}).map(Number).filter(id => id > 0);
const stickers = kits.map(id => [id, clean(stickerKitName(schema, id))]).filter(([, name]) => name);
stickers.sort((a, b) => a[1].localeCompare(b[1], 'zh-CN') || a[0] - b[0]);
save('sticker-names.tsv.gz', stickers);
console.log(`${items.length} 个物品,${stickers.length} 个印花`);
