<script setup lang="ts">
// CS2 Major 代币:每个在线账号的余额、激活买来的代币、查贴纸价格。暂不支持兑换贴纸。
import {computed, h, ref, watch} from 'vue';
import {NAlert, NButton, NCard, NDataTable, NInput, NModal, NSpace, useDialog} from 'naive-ui';
import type {DataTableColumns} from 'naive-ui';
import {activateToken, loadAccount, loadMajor, loadPrices, major} from '../../stores/major.ts';
import type {MajorAccount, StickerPrice, TokenItem} from '../../stores/major.ts';

const props = defineProps<{show: boolean}>();
const emit = defineEmits<{close: []}>();
const dialog = useDialog();
const search = ref('');

watch(() => props.show, show => {
	if (show) {
		loadMajor();
	}
});

const visiblePrices = computed(() => {
	const needle = search.value.trim().toLowerCase();
	return needle ? major.prices.filter(price => `${price.name} ${price.stickerId}`.toLowerCase().includes(needle)) : major.prices;
});

function confirmActivate(account: string, token: TokenItem): void {
	dialog.warning({
		title: '激活代币',
		content: `给 ${account} 激活 ${token.amount} 枚代币?激活后不能退款。`,
		positiveText: '激活',
		negativeText: '取消',
		onPositiveClick: () => {
			activateToken(account, token);
		}
	});
}

const accountColumns: DataTableColumns<MajorAccount> = [
	{title: '账号', key: 'account', ellipsis: {tooltip: true}},
	{title: '代币余额', key: 'balance', width: 100, render: row => row.balance ?? '未读取'},
	{
		title: '未激活',
		key: 'inactive',
		render: row => (row.inactive.length
			? h(NSpace, {size: 4}, () => row.inactive.map(token => h(NButton, {
				size: 'tiny', type: 'warning', secondary: true, disabled: major.busy.has(row.account) || !row.gcConnected,
				onClick: () => confirmActivate(row.account, token)
			}, () => `激活 ${token.amount} 枚`)))
			: '-')
	},
	{
		title: '操作',
		key: 'actions',
		width: 170,
		render: row => h(NSpace, {size: 4}, () => [
			h(NButton, {size: 'tiny', loading: major.busy.has(row.account), disabled: major.busy.has(row.account), onClick: () => loadAccount(row.account)}, () => '读取'),
			h(NButton, {size: 'tiny', disabled: !row.gcConnected || major.busy.has(row.account) || major.loadingPrices, onClick: () => loadPrices(row.account)}, () => '查贴纸价格')
		])
	}
];

const priceColumns: DataTableColumns<StickerPrice> = [
	{title: '贴纸', key: 'name', ellipsis: {tooltip: true}},
	{title: '编号', key: 'stickerId', width: 80},
	{title: '现价(枚)', key: 'price', width: 100, sorter: (left, right) => left.price - right.price},
	{title: '原价(枚)', key: 'regularPrice', width: 100, render: row => (row.regularPrice > row.price ? row.regularPrice : '-')}
];
</script>

<template>
	<NModal :show="show" @update:show="(value: boolean) => !value && emit('close')">
		<NCard :title="`Major 代币 ${major.name}`" style="width: 760px" :bordered="false" closable role="dialog" aria-modal="true" @close="emit('close')">
			<NSpace vertical :size="12">
				<NAlert v-if="major.error" type="error" :show-icon="false">{{ major.error }}</NAlert>
				<NDataTable size="small" :columns="accountColumns" :data="major.accounts" :row-key="(row: MajorAccount) => row.account" :max-height="220">
					<template #empty>没有在线账号</template>
				</NDataTable>
				<NSpace justify="space-between" align="center">
					<span class="muted">{{ major.pricesAt ? `贴纸价格 ${major.pricesAt}` : '贴纸价格' }}</span>
					<NInput v-model:value="search" size="small" clearable placeholder="搜索贴纸名称 / 编号" />
				</NSpace>
				<NDataTable
					size="small"
					:columns="priceColumns"
					:data="visiblePrices"
					:row-key="(row: StickerPrice) => row.stickerId"
					:loading="major.loadingPrices"
					:max-height="320"
					virtual-scroll
				>
					<template #empty>{{ major.prices.length ? '没有匹配的贴纸' : '选一个已连接的账号,点「查贴纸价格」' }}</template>
				</NDataTable>
			</NSpace>
		</NCard>
	</NModal>
</template>
