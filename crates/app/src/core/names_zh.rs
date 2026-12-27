//! 随机取中文名称和简介。
//!
//! 名称照用户给的样板:五个字的小吃名,一半是叠字加小吃,一半是口味加小吃。
//! 什么能配什么分了组,拼出来的要像真有这种吃的。

use super::names::Maker;

/// 叠字、能跟在后面的小吃(三个字)
const DOUBLED: [(&str, &str); 7] = [
    (
        "软软 糯糯 绵绵 香香 甜甜 圆圆",
        "糯米糍 麻薯团 青团子 豆沙包 奶黄包 红豆糕 绿豆糕 桂花糕 马蹄糕 山药糕 南瓜饼 紫薯球 芋头糕 芋泥包 \
         枣泥糕 米糕团 小汤圆 豆沙团 驴打滚 雪媚娘 糍粑团 艾草糕 椰蓉球 红薯饼 栗子糕 糖年糕 芋圆球 奶糕团",
    ),
    (
        "脆脆 酥酥 香香",
        "蛋黄酥 麻花卷 小锅巴 春卷皮 虾片干 炸鲜奶 藕夹饼 桃酥饼 花生酥 芝麻饼 海苔卷 薯角块 糖油饼 炸麻球 \
         葱油饼 核桃酥 鸡蛋卷 苹果脆 萝卜糕 椒盐饼 南瓜条 米花糖 香蕉片 糖葫芦 梅花酥 小油条 馓子球 烧饼夹",
    ),
    (
        "甜甜 蜜蜜 暖暖 香香",
        "红豆粥 南瓜粥 银耳羹 雪梨汤 八宝粥 桂圆粥 芝麻糊 核桃糊 红薯粥 百合粥 醪糟蛋 小米粥 杏仁茶 藕粉羹 \
         玉米羹 紫米粥 莲子羹 姜撞奶 红枣茶 豆沙粥 燕麦粥 山药羹",
    ),
    (
        "冰冰 凉凉 甜甜",
        "西瓜冻 绿豆汤 桂花冻 仙草冻 龟苓膏 椰奶冻 西米露 杨枝露 酸梅汤 水果捞 冰粉碗 凉粉块 奶冰砖 果冻杯 \
         石花膏 冻酸奶 刨冰碗 柠檬冻 荔枝冰 芋圆冰",
    ),
    (
        "香香 暖暖 热热",
        "小馄饨 牛肉面 鸡汤面 萝卜汤 烤红薯 阳春面 鲜肉包 茶叶蛋 蛋炒饭 蒸水蛋 菌菇汤 豆腐脑 胡辣汤 鱼丸汤 \
         热干面 煎饺子 腊肠饭 疙瘩汤 臊子面 煲仔饭",
    ),
    (
        "弹弹 圆圆 泡泡",
        "鱼豆腐 牛肉丸 虾滑球 鱼丸串 蟹籽包 小芋圆 魔芋丝 果冻球 奶布丁 寒天冻 糯米丸 椰果粒 鱼籽包 年糕条",
    ),
    (
        "桃桃 莓莓 椰椰 芋芋 栗栗 橙橙 柚柚",
        "奶冻杯 麻薯包 糯米团 冰汤圆 酸奶碗 千层糕 奶油卷 雪花酥 大福团 小圆子 牛乳冻 布丁碗 慕斯杯 冰沙杯 \
         奶盖茶 夹心糕",
    ),
];

/// 口味、能跟在后面的做法
const FLAVORED: [(&str, &str); 5] = [
    (
        "草莓 蓝莓 芒果 蜜桃 荔枝 青提 凤梨 柠檬 香橙 西柚 樱桃 椰子 杨梅 雪梨 山楂 青柠 桑葚 百香 黄桃 树莓",
        "奶冻杯 大福团 千层糕 雪媚娘 麻薯团 冰沙杯 布丁碗 果冻杯 酸奶碗 慕斯杯 蛋糕卷 奶油包 西米露 糯米糍 \
         冰汤圆 双皮奶 冰粉碗 夹心糖 牛乳冻 软糖粒",
    ),
    (
        "红豆 绿豆 紫薯 芋泥 栗子 南瓜 芝麻 花生 红薯 黑米 抹茶 豆乳 桂花 红糖 玫瑰 核桃 杏仁 奶香 焦糖 可可",
        "糯米团 麻薯包 小圆子 千层糕 奶油卷 蛋糕卷 牛乳碗 吐司卷 米糕片 曲奇饼 雪花酥 小酥饼 冰皮糕 面包卷 \
         双皮奶 布丁碗 发糕块",
    ),
    ("葱油 麻酱 红油 酸汤 番茄 鸡丝 香菇 牛腩", "小拌面 米线碗 刀削面 手擀面 小馄饨 凉拌面 米粉汤 烩面片"),
    (
        "芝士 海苔 椒盐 香辣 蜜汁 孜然 黑椒 照烧",
        "土豆泥 鸡米花 小酥肉 年糕条 烤肠串 薯角块 烤玉米 鸡翅尖 豆腐块 魔芋丝",
    ),
    ("鲜虾 鲜肉 玉米 荠菜 蟹黄 韭菜 香菇 白菜", "小笼包 煎饺子 生煎包 小馄饨 烧麦皇 蒸饺笼 水煎包 春卷条"),
];

/// 不照抄用户给的样板
const SAMPLES: &str =
    "桃桃芋泥碗 芒果奶冻卷 香香葱油面 蓝莓山药泥 甜甜薏米粥 泡泡油墩子 糯糯珍珠丸 香香花生糊 软软果脯干 麻酱凉糕片";

fn list(words: &'static str) -> Vec<&'static str> {
    words.split_whitespace().collect()
}

/// 各组按能拼出多少个来挑,免得小组的老是出现。
fn pair(maker: &mut Maker, groups: &[(&'static str, &'static str)]) -> String {
    let sizes: Vec<usize> = groups.iter().map(|(first, last)| list(first).len() * list(last).len()).collect();
    let mut at = maker.dice.below(sizes.iter().sum());
    for ((first, last), size) in groups.iter().zip(sizes) {
        if at < size {
            let (first, last) = (list(first), list(last));
            return first[at / last.len()].to_owned() + last[at % last.len()];
        }
        at -= size;
    }
    unreachable!("前面的数加起来就是总数")
}

pub(super) fn name(maker: &mut Maker) -> String {
    loop {
        let name = if maker.chance(50) { pair(maker, &DOUBLED) } else { pair(maker, &FLAVORED) };
        // 两半不能有同一个字:红豆红豆糕、香香香肠
        let (first, last): (Vec<char>, Vec<char>) = (name.chars().take(2).collect(), name.chars().skip(2).collect());
        if !last.iter().any(|letter| first.contains(letter)) && !list(SAMPLES).contains(&&*name) {
            return name;
        }
    }
}

const LIKES: &str = "猫 狗 奶茶 火锅 烧烤 听歌 看电影 睡觉 爬山 跑步 骑车 钓鱼 做饭 画画 拍照 看书 篮球 足球 羽毛球 桌游 模型 \
    动漫 老游戏 独立游戏 恐怖游戏 单机 键盘 咖啡 可乐 旅行 发呆";
const STATES: &str =
    "不会丢烟 不会压枪 记不住地图 第一个倒 在垫底 在白给 打不过人机 分不清左右 听不出脚步 买错枪 没开过好箱子 很快乐";

pub(super) fn summary(maker: &mut Maker) -> String {
    let bundled: Vec<&'static str> = include_str!("../../data/bios-zh.txt").lines().collect();
    let likes = list(LIKES);
    match maker.dice.below(10) {
        0..=5 => maker.pick(&bundled).to_owned(),
        6..=8 => {
            let (first, second) = (maker.pick(&likes), maker.pick(&likes));
            if first == second {
                return format!("喜欢{first}");
            }
            match maker.dice.below(4) {
                0 => format!("喜欢{first}和{second}"),
                1 => format!("{first}、{second}、打游戏"),
                2 => format!("除了游戏就是{first}和{second}"),
                _ => format!("{first}第一，{second}第二"),
            }
        }
        _ => format!("玩了{}小时，还是{}", (2 + maker.dice.below(48)) * 100, maker.pick(&list(STATES))),
    }
}
