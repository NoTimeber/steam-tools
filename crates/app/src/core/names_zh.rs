//! 随机取中文名称和简介。名称照国内玩家平时的取法:短词、口语短句、叠字、谐音、
//! 混一点字母和数字,诗意的只占一小部分。

use super::names::Maker;

/// 单独就能当名字的词
const WORDS: &str = "晚风 摸鱼 发呆 犯困 路过 晴天 阴天 小雨 起雾 海盐 薄荷 荔枝 橘子 柠檬 西柚 山楂 毛豆 土豆 地瓜 \
    芋头 南瓜 冬瓜 花生 板栗 核桃 年糕 汤圆 馄饨 包子 烧饼 油条 豆浆 豆腐 咸鱼 锅巴 薯条 泡面 米饭 酸奶 汽水 冰棍 \
    布丁 麻薯 饼干 吐司 芝士 拿铁 乌龙 普洱 茉莉 桂花 芦荟 仙人掌 蒲公英 青苔 落叶 树懒 水獭 刺猬 松鼠 企鹅 海豹 \
    河马 鸽子 麻雀 乌鸦 青蛙 蜗牛 章鱼 河豚 鲸鱼 柴犬 橘猫 狸花 三花 奶牛猫 仓鼠 羊驼 考拉 浣熊 月亮 星期八 半夜 \
    凌晨 黄昏 夏至 立冬 白露 小满 惊蛰 海边 山里 南方 北街 楼下 顶楼 隔壁 街角 天台 旧书 台灯 雨伞 拖鞋 枕头 棉被 \
    沙发 抽屉 口袋 纽扣 风筝 纸箱 铅笔 橡皮 木头 石头 沙子 迷路 早退 旷课 挂机 掉线 补觉 失眠 赖床 熬夜 健忘 迟到 \
    随便 无聊 还行 没谱 躺平 慢热 嘴硬 路痴 手残 脸黑 贪吃 怕冷 怕热 怕黑 微醺 清醒 糊涂 迷糊 安静 沉默 云朵 雪糕";
const PHRASES: &str = "别打我脸 今天不上分 再玩亿把 打完这把就睡 最后一把 菜就多练 我真不会玩 队友别骂了 别骂了在练了 \
    在下输了 对面有点强 我先苟着 你先上 你们先走 等等我 等我换弹 没子弹了 又没子弹了 走错路了 这图我不熟 我是来送的 \
    我来躺的 躺赢专业户 麦坏了 听不见 网又卡了 卡了一下 不是我不是我 别看我 看我干嘛 你看什么看 你猜我是谁 你说得对 \
    有道理 不知道叫啥 名字想不出来 随便取的 起名好难 这名字没人用吧 没想好叫什么 暂时叫这个 昵称已存在 无名氏 路人甲 \
    路人丙 隔壁老王 楼下保安 小区门卫 村口大爷 网吧前台 网管来了 食堂阿姨 外卖到了 外卖放门口 快递放驿站 \
    今天吃什么 中午吃啥 不吃香菜 多放辣椒 不要葱花 少冰三分糖 再来一碗 吃饱了撑的 我还没吃饭 饿了 好困 困死了 \
    不想上班 不想上学 不想早起 不想动 明天再说 下次一定 下班了吗 还没下班 准时下班 又加班 周一请假 周五快乐 \
    作业没写 考试没过 补考战士 论文写不完 代码跑不通 又胖了 减肥失败 明天减肥 没钱了 发工资了吗 月底吃土 存不下钱 \
    妈喊我吃饭 我妈不让玩 我爸在后面 偷偷上线 假装在线 人不在 有事留言 已读不回 已退游 退游失败 又回来了 我又来了 \
    谁在说话 谁动了我的鼠标 键盘进水了 鼠标没电 耳机漏音 电脑冒烟了 显卡着了 猫在键盘上 猫踩的 狗都不玩 \
    随缘枪法 人体描边 描边大师 马枪王 白给选手 专业白给 一枪不中 空枪大师 闪到自己了 烟丢歪了 刀都切不出来 \
    运气用光了 脸太黑了 非酋本人 欧皇路过 什么都没出 又歪了 算了吧 都行 可以的 没事了 问题不大 不至于 还能忍 \
    谢谢你 对不起 你好呀 晚安 早 在吗 不在 来了来了 马上到 五分钟就到 刚睡醒 没睡醒 梦里啥都有 醒了又睡 \
    风有点大 雨停了 天亮了 天黑别出门 下雪了没 出太阳了 夏天太热 冬天太冷";
/// 谐音
const PUNS: &str = "鸭力山大 蕉绿 莓烦恼 柿柿如意 橙心橙意 布吉岛 蓝瘦香菇 尊嘟假嘟 泰裤辣 芭比Q了 栓Q 夜猫纸 开薰 酱紫 \
    一桶浆糊 有鱼没鱼 鹅已经饿了 芋见你 李姐万岁 桃个好运 枣点睡 薯你最菜 瓜分天下 菇独一人 葱明绝顶 蒜了吧 梨我远点 \
    栗害了 藕尔在线 椰不错 杏好有你 莓办法 虾说什么 蟹蟹你 猪事顺利 羊了个羊驼 狗到最后 喵不可言 鸽了又鸽 菜得抠脚 \
    码到成功 码上睡 肝不动了 肝帝本肝 炒鸡困 泥嚎 木有钱 粗去玩 肿么办 灰常菜 神马都行";
const DOUBLES: &str = "圆圆 糯糯 团团 豆豆 泡泡 果果 点点 卷卷 毛毛 皮皮 嘟嘟 噜噜 咕咕 呱呱 叽叽 呆呆 慢慢 懒懒 困困 饱饱 \
    冰冰凉 软乎乎 胖乎乎 傻乎乎 慢吞吞 懒洋洋 圆滚滚 毛茸茸 亮晶晶 冷冰冰 静悄悄 晕乎乎 迷糊糊 香喷喷 嘎嘎 哒哒 汪汪";
/// 诗意一点的,少量
const SOFT: &str =
    "山月 听雨 归途 远山 旧梦 南风 北岸 青灯 拾光 知秋 向晚 见山 长夜 微光 云深 松间 晚舟 渡口 初雪 星野";
const SURNAMES: &str = "陈 林 黄 周 吴 徐 孙 朱 高 何 郭 罗 宋 谢 韩 唐 冯 董 程 曹 袁 邓 许 傅 沈 曾 彭 吕 苏 卢 蒋 蔡 丁 魏 薛 叶 余 潘 杜 夏 钟 田 姜 范 方 石 廖 邹 熊 陆 孔 白 江 阎 龚 邵 钱 汤 尹 黎";
const GIVEN: &str = "泽 浩 宇 轩 凯 杰 鑫 磊 洋 涛 鹏 辉 晨 阳 航 宁 安 乐 文 武 南 北 东 川 林 森 舟 言 宝 福 贵 财 旺 强 勇 亮 明 星 月 雪 雨 云 溪 桃 梨 橙 柚 糖 盐 茶 酒 瓜 豆 米 鱼 猫 鹿 虎 熊";
const FOODS: &str = "西瓜 草莓 芒果 榴莲 葡萄 橘子 薯条 火锅 烧烤 泡面 螺蛳粉 小龙虾 炸鸡 烤肠 辣条 冰淇淋 蛋挞 煎饼 米线 饺子 \
    豆腐 土豆 香菜 玉米 糖葫芦 酸菜鱼 臭豆腐 麻辣烫 鸡腿 包子";
const ANIMALS: &str =
    "猫 狗 鱼 熊 猪 鸭 鹅 鸽子 兔子 企鹅 水獭 仓鼠 狐狸 松鼠 青蛙 蜗牛 树懒 河马 羊驼 刺猬 乌龟 海豹 螃蟹 考拉";
const DOINGS: &str =
    "睡觉 上班 上学 早起 写作业 加班 运动 洗碗 出门 说话 开会 做饭 减肥 排队 跑步 搬砖 练枪 上分 下楼 拖地";
/// 跟在后面的字母、颜文字
const TAILS: &str = "ovo qwq awa QAQ OvO orz emo zzz www QvQ";
const LATIN: &str = "Mr. Dr. DJ Miss";

const LIKES: &str = "猫 狗 奶茶 火锅 烧烤 听歌 看电影 睡觉 爬山 跑步 骑车 钓鱼 做饭 画画 拍照 看书 篮球 足球 羽毛球 桌游 模型 \
    动漫 老游戏 独立游戏 恐怖游戏 单机 键盘 咖啡 可乐 旅行 发呆";
const STATES: &str =
    "不会丢烟 不会压枪 记不住地图 第一个倒 在垫底 在白给 打不过人机 分不清左右 听不出脚步 买错枪 没开过好箱子 很快乐";

/// 选手、主播、战队、公司的名字,一样的不要。
const TAKEN: &str = "茄子 玩机器 楚河 小孩 老番茄 大司马 孙笑川 电棍 炫神 冯提莫 旭旭宝宝 陈泽 阿怡 天禄 雷火 猎空 钢铁 明凯 厂长 \
    小明 小虎 小胖 小花 小米 小爱 小天 小鱼人 若风 微笑 草莓 香锅 阿水 阿布 阿冷 阿牛 阿福 老干妈 旺仔 苏宁 京东 淘宝 天猫 \
    拼多多 美团 百度 腾讯 网易 抖音 快手 微博 华为 完美 原神 王者 蛋仔 老周 老陈 小白 小安 小熊 小鹿";
/// 出现在哪里都不要
const NEVER: &str =
    "官方 客服 管理 警察 公安 政府 主席 国家 习 党 共产 台独 死 杀 操 逼 屌 骚 赌 毒 嫖 色情 裸 奸 尸 傻逼 妈的";

fn list(words: &'static str) -> Vec<&'static str> {
    words.split_whitespace().collect()
}

pub(super) fn allowed(name: &str) -> bool {
    let plain: String = name.chars().filter(|letter| letter.is_alphabetic() && !letter.is_ascii()).collect();
    !TAKEN.split_whitespace().any(|word| word == plain) && !NEVER.split_whitespace().any(|word| name.contains(word))
}

fn person(maker: &mut Maker) -> String {
    let (first, last) = (maker.pick(&list(SURNAMES)), maker.pick(&list(GIVEN)));
    match maker.dice.below(9) {
        0 | 1 => format!("阿{last}"),
        2 | 3 => format!("小{last}"),
        4 => format!("老{first}"),
        5 => format!("{first}同学"),
        6 => format!("{first}师傅"),
        7 => format!("{first}老板"),
        _ => format!("{last}哥"),
    }
}

fn sentence(maker: &mut Maker) -> String {
    let (food, animal, doing) = (maker.pick(&list(FOODS)), maker.pick(&list(ANIMALS)), maker.pick(&list(DOINGS)));
    match maker.dice.below(16) {
        0 => format!("爱吃{food}的{animal}"),
        1 => format!("{animal}不吃{food}"),
        2 => format!("一只{animal}"),
        3 => format!("不想{doing}"),
        4 => format!("今天{doing}了吗"),
        5 => format!("{doing}好累"),
        6 => format!("拒绝{doing}"),
        7 => format!("谁偷了我的{food}"),
        8 => format!("想吃{food}"),
        9 => format!("{food}真香"),
        10 => format!("会飞的{animal}"),
        11 => format!("{animal}本{}", animal.chars().last().unwrap_or('人')),
        12 => format!("还没{doing}"),
        13 => format!("{food}管够"),
        14 => format!("带{food}上线"),
        _ => format!("偷懒的{animal}"),
    }
}

fn mixed(maker: &mut Maker) -> String {
    let word = if maker.chance(25) { maker.pick(&list(DOUBLES)) } else { maker.pick(&list(WORDS)) };
    match maker.dice.below(9) {
        0..=3 => word.to_owned() + &maker.number(),
        4..=6 => word.to_owned() + maker.pick(&list(TAILS)),
        7 => maker.pick(&list(LATIN)).to_owned() + maker.pick(&list(SURNAMES)),
        _ => format!("{word}{}", (b'A' + maker.dice.below(26) as u8) as char),
    }
}

fn marked(maker: &mut Maker) -> String {
    let word = maker.pick(&list(WORDS));
    match maker.dice.below(6) {
        0 => format!("{word}."),
        1 => format!("{word}_"),
        2 => format!("_{word}"),
        3 => format!("{word}~"),
        4 => format!("{word}？"),
        _ => format!("-{word}-"),
    }
}

pub(super) fn name(maker: &mut Maker) -> String {
    match maker.dice.below(100) {
        0..=17 => maker.pick(&list(WORDS)).to_owned(),
        18..=41 => maker.pick(&list(PHRASES)).to_owned(),
        42..=57 => sentence(maker),
        58..=64 => maker.pick(&list(PUNS)).to_owned(),
        65..=70 => maker.pick(&list(DOUBLES)).to_owned(),
        71..=78 => person(maker),
        79..=91 => mixed(maker),
        92..=96 => marked(maker),
        _ => maker.pick(&list(SOFT)).to_owned(),
    }
}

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
