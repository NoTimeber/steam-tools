//! 侧边栏的页面表,顺序和分栏照网页版。

use cpui::IconName;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Accounts,
    Library,
    Proxies,
    Inventory,
    Purchase,
    BuyGame,
    Market,
    Uu,
    Terminal,
    Wallet,
    Settings,
}

pub struct Entry {
    pub page: Page,
    pub label: &'static str,
    pub group: &'static str,
    pub icon: IconName,
    /// 这一页要做什么,页面还没迁移时显示
    pub summary: &'static str,
}

const fn entry(page: Page, label: &'static str, group: &'static str, icon: IconName, summary: &'static str) -> Entry {
    Entry { page, label, group, icon, summary }
}

pub const PAGES: [Entry; 11] = [
    entry(Page::Accounts, "账户管理", "账户", IconName::Users, "导入账号、分组、登录、令牌验证码和手机确认"),
    entry(Page::Library, "资料库", "账户", IconName::Bookmark, "批量改个人资料用的名称、简介、头像、国家/地区"),
    entry(Page::Proxies, "代理管理", "账户", IconName::Globe, "代理池、代理组和用量统计"),
    entry(Page::Inventory, "库存管理", "账户", IconName::Package, "查看已登录账号的库存和交易冷却"),
    entry(Page::Purchase, "内购任务", "交易", IconName::ShoppingCart, "CS2 / TF2 游戏内商店下单"),
    entry(Page::BuyGame, "买游戏", "交易", IconName::Tag, "按 subid 走 Steam 商店结算"),
    entry(Page::Market, "市场", "交易", IconName::Layers, "求购、出售、在售、成交记录和行情"),
    entry(Page::Uu, "UU发货", "交易", IconName::Truck, "悠悠有品自动发货和上架"),
    entry(Page::Terminal, "终端机开箱", "工具", IconName::Gift, "CS2 终端机解封和报价"),
    entry(Page::Wallet, "充值码兑换", "工具", IconName::CreditCard, "批量兑换钱包充值码"),
    entry(Page::Settings, "运行设置", "系统", IconName::Settings, "外观、内存占用和连接检测"),
];

pub fn find(page: Page) -> &'static Entry {
    PAGES.iter().find(|entry| entry.page == page).expect("每个页面都在表里")
}
