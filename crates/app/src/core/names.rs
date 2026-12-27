//! 随机取英文名称和简介。名称照玩家平时的取法:短词、自造词、带数字、改几个字母,
//! 两个词拼起来的只占一小部分。

use std::collections::HashSet;

use super::art::Dice;
use super::names_zh;

const WORDS: &str = "drift haze mute vex lurk numb void moth fern echo dusk silk ash rust mint lime onyx husk wisp fade \
    glint murk slate sage cinder ember frost hollow marsh quill raven sable thorn umber viper wren yarn zinc bleak \
    crisp dim faint grit hush jolt knack lull mellow nimble odd pale quiet rogue sour tame vague weary zest anvil \
    bison crow dingo eel finch gecko heron ibis jackal koala lynx mink newt otter puffin quail rook stoat toad \
    urchin vole weasel yak basil clove cocoa donut fig ginger honey jam kiwi latte mango noodle olive peach pickle \
    ramen salsa taffy toast waffle biscuit bagel nacho pretzel crumb gravy syrup orbit comet lunar nova pixel \
    static signal vapor neon prism vector cipher glitch lag ping reload respawn clutch spray recoil smoke molly \
    decoy eco camper bait whiff casual sleepy lazy grumpy clumsy salty tired bored lost late broke sober dizzy \
    hungry silent feral cursed cozy rainy foggy winter autumn midnight sunday monday";
const NAMES: &str = "jake tom luke max sam ben leo finn owen cole ryan kyle sean noah adam alex nick matt josh dan \
    chris mike jack will ollie theo oscar hugo felix lars sven nils jonas emil anton igor pavel marek tomas filip \
    mateo diego rafa bruno luca marco enzo pierre remy louis hans otto karl kai ken yuki ren mia zoe ella ivy nora \
    lena anna kate lucy maya eva";
const TAILS: &str = "x z h xd zz";
/// 去掉元音还认得出来的词
const SQUEEZED: &str = "drft hze shdw vpr ghst nght slnt crsd lrk mth wrn brkn sgnl vctr lnr mdnght frst smke hllw \
    dsk fde rvn cldr wntr rst slpy brd lst nmb glss strm blnk qt hng wlf pxl rld clmb trd snc mrk";
/// 整句当名字的,玩家很常用
const PHRASES: &str = "idk man|why me|pls no|not today|gone fishing|who asked|my bad|oh well|send help|be right back|\
    left handed|no scope no hope|bad aim|one tap wonder|low fps|wifi died|need sleep|2 hours of sleep|mom said no|\
    its fine|im washed|kinda bad|just vibing|out of ammo|wrong server|cat on keyboard|ignore me|sorry team|\
    where am i|half awake|too old for this|no mic|toaster pc|afk forever|smurf (not)|i miss 2016|dont peek|\
    b or not b|lost my keys|3am again|hi mom|yes officer|free kill|eating rn|nvm|say less|touch grass|bot 7|\
    hold on|last one i swear|not a morning guy|ok buddy|trust me bro|certified bot|professional dier|zero clue";
const STARTS: &str = "b br c d dr f fl g gr h j k kr l m n p r s sk sl st t tr v z";
const INNER: &str = "b d g k l m n r s t v x z";
const MIDDLES: &str = "a a e e i i o o u";
const ENDS: &str = "k n r x s l n r x sh";

/// 选手、战队、主播、公司的名字。去掉数字和符号、数字换回字母后,一样的不要。
const TAKEN: &str = "simple device niko zywoo ropz donk monesy twistzz stewie shroud ninja faker coldzera fallen scream \
    kennys getright forest olof olofmeister dupreeh xypx glaive magisk elige naf nitro broky rain karrigan frozen \
    blamef jks jame hobbit shiro axile electronic perfecto bit boombl flamie edward zeus guardian tarik skadoodle \
    autimatic rush brehze ethan cerq tabsen spinx flamez mezii apex hunter nexa jl aleksib wonderful makazze \
    kyousuke molodoy yekindar kscerato yuurih fer taco art teses stavn cadian jabbi snappi maden torzsi siuhy \
    xertion jimpphat brollan senzu techno mzinho blitz kyxsan heavygod magixx chopper zontix swisher grim ultimate \
    nertz latto dumau biguzera snow nqz tenz aspas yay asuna boaster derke chronicle cned nats scream miracle \
    puppey dendi topson ana notail ame caps chovy keria gumayusi oner zeus deft showmaker uzi rekkles bjergsen \
    doublelift sneaky hiko freakazoid swag dazed steel nothing friberg heaton pasha snax neo byali krimz jw flusha \
    navi faze astralis vitality mouz spirit liquid heroic ence big fnatic cloud complexity furia mibr pain falcons \
    aurora nip gambit virtus tyloo mongolz optic sentinels loud drx pokimane xqc tfue myth summit lirik soda \
    sodapoppin ludwig asmongold moist dream valorant fortnite minecraft roblox twitch discord youtube google apple \
    nvidia intel razer logitech corsair nike adidas pepsi cocacola redbull monster nox joker batman naruto goku";
/// 出现在哪里都不要:冒充官方的、骂人的
const NEVER: &str = "steam valve gaben admin moderator support official nazi hitler fuck shit cunt fag nig rape cock \
    dick cum slut whore bitch penis anal anus porn sex tit kkk coon spic kike twat wank piss jew";

fn list(words: &'static str) -> Vec<&'static str> {
    words.split_whitespace().collect()
}

/// 只留字母,常见的数字写法换回字母。
fn letters(name: &str) -> String {
    let back = |letter: char| match letter {
        '0' => 'o',
        '1' => 'i',
        '3' => 'e',
        '4' => 'a',
        '5' => 's',
        '7' => 't',
        other => other.to_ascii_lowercase(),
    };
    name.chars().map(back).filter(char::is_ascii_alphabetic).collect()
}

fn allowed(name: &str) -> bool {
    let plain: String =
        name.chars().filter(char::is_ascii_alphabetic).map(|letter| letter.to_ascii_lowercase()).collect();
    let decoded = letters(name);
    let taken = |word: &str| word == plain || word == decoded;
    !TAKEN.split_whitespace().any(taken)
        && !NEVER.split_whitespace().any(|word| plain.contains(word) || decoded.contains(word))
}

fn capital(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map(|first| first.to_ascii_uppercase().to_string() + letters.as_str()).unwrap_or_default()
}

pub(super) struct Maker {
    pub(super) dice: Dice,
    words: Vec<&'static str>,
    names: Vec<&'static str>,
}

impl Maker {
    pub(super) fn pick(&mut self, from: &[&'static str]) -> &'static str {
        from[self.dice.below(from.len())]
    }

    fn word(&mut self) -> &'static str {
        self.words[self.dice.below(self.words.len())]
    }

    pub(super) fn chance(&mut self, percent: usize) -> bool {
        self.dice.below(100) < percent
    }

    /// 念得出来的自造词。
    fn coined(&mut self) -> String {
        let (starts, inner, middles, ends) = (list(STARTS), list(INNER), list(MIDDLES), list(ENDS));
        let mut word = self.pick(&starts).to_owned() + self.pick(&middles);
        let two = self.chance(65);
        if two {
            word += self.pick(&inner);
            word += self.pick(&middles);
        }
        if !two || self.chance(55) {
            word += self.pick(&ends);
        }
        word
    }

    fn base(&mut self) -> String {
        match self.dice.below(10) {
            0..=4 => self.word().to_owned(),
            5..=7 => self.coined(),
            _ => self.pick(&self.names.clone()).to_owned(),
        }
    }

    /// 出生年份、随手两三位数。88 有别的意思,不用。
    pub(super) fn number(&mut self) -> String {
        let number = match self.dice.below(10) {
            0..=2 => format!("{:02}", self.dice.below(13)),
            3 | 4 => (1994 + self.dice.below(16)).to_string(),
            5..=7 => (10 + self.dice.below(90)).to_string(),
            8 => (100 + self.dice.below(900)).to_string(),
            _ => self.dice.below(10).to_string(),
        };
        if number.contains("88") || number.ends_with("69") { "7".to_owned() } else { number }
    }

    /// 一两个字母换成数字。
    fn leet(&mut self, word: &str) -> String {
        let swap = |letter: char| match letter {
            'o' => Some('0'),
            'i' => Some('1'),
            'e' => Some('3'),
            'a' => Some('4'),
            _ => None,
        };
        let spots: Vec<usize> =
            word.char_indices().filter(|(_, letter)| swap(*letter).is_some()).map(|(at, _)| at).collect();
        let Some(&spot) = spots.get(self.dice.below(spots.len())) else { return word.to_owned() };
        word.char_indices()
            .map(|(at, letter)| if at == spot { swap(letter).unwrap_or(letter) } else { letter })
            .collect()
    }

    fn name(&mut self) -> String {
        let name = match self.dice.below(100) {
            0..=13 => self.word().to_owned(),
            14..=29 => self.coined(),
            30..=43 => {
                let base = self.base();
                let gap = ["", "", "", "_"][self.dice.below(4)];
                base + gap + &self.number()
            }
            44..=50 => {
                let base = self.base();
                self.leet(&base)
            }
            51..=55 => self.pick(&list(SQUEEZED)).to_owned(),
            56..=62 => {
                // 最后一个字母多打一个;元音结尾的打两个不好看,加个 z
                let base = self.base();
                let last = base.chars().last().filter(|last| !"aeiou".contains(*last)).unwrap_or('z');
                format!("{base}{last}")
            }
            63..=70 => {
                let base = self.base();
                match self.dice.below(5) {
                    0 => format!("_{base}"),
                    1 => format!("{base}_"),
                    2 => format!("{base}."),
                    3 => format!("-{base}-"),
                    _ => format!("{}.{}", &base[..1], &base[1..]),
                }
            }
            71..=78 => {
                let name = self.pick(&self.names.clone());
                let word = self.word();
                match self.dice.below(4) {
                    0 => format!("{name}{}", &word[..1]),
                    1 => format!("{name}.{}", &word[..1]),
                    2 => format!("{name}_{word}"),
                    _ => name.to_owned() + self.pick(&list(TAILS)),
                }
            }
            79..=85 => {
                let start = self.pick(&["its", "im", "not", "lil", "mr", "old", "just", "the", "ur", "no"]);
                let gap = ["", "", " ", "_"][self.dice.below(4)];
                format!("{start}{gap}{}", self.word())
            }
            86..=91 => {
                let phrases: Vec<&str> = PHRASES.split('|').collect();
                self.pick(&phrases).to_owned()
            }
            92..=93 => {
                let base = self.base();
                if self.chance(50) { format!("xX{base}Xx") } else { format!("{base}ttv") }
            }
            _ => {
                let (first, second) = (self.word(), self.word());
                let gap = ["", "", " ", "_"][self.dice.below(4)];
                format!("{first}{gap}{second}")
            }
        };
        match self.dice.below(20) {
            0..=2 => capital(&name),
            3 if name.len() < 7 => name.to_ascii_uppercase(),
            _ => name,
        }
    }

    fn summary(&mut self) -> String {
        const LIKES: &str = "coffee|cats|dogs|rain|bad movies|old games|ramen|lofi|metal|synths|hiking|naps|chess|\
            cooking|photography|vinyl|sci-fi|anime|football|basketball|cycling|gym|drawing|memes|spicy food|tea|road trips|\
            horror games|puzzles|keyboards|plants|skating|fishing|night walks";
        const STATES: &str = "washed|bad at this|learning smokes|silver|dying first|missing sprays|lost on every map|\
            blaming the lag|bottom fragging|scared of ladders|having fun|not good|buying the wrong gun";
        const DOING: &str = "work|school|studying|night shifts|sleeping|cooking|being tired|walking the dog|uni";
        let bundled: Vec<&'static str> = include_str!("../../data/bios.txt").lines().collect();
        let likes: Vec<&'static str> = LIKES.split('|').collect();
        let (doing, states): (Vec<_>, Vec<_>) = (DOING.split('|').collect(), STATES.split('|').collect());
        let text = match self.dice.below(10) {
            0..=4 => self.pick(&bundled).to_owned(),
            5 | 6 => {
                let (first, second) = (self.pick(&likes), self.pick(&likes));
                if first == second {
                    return format!("mostly {first}");
                }
                match self.dice.below(4) {
                    0 => format!("{first} and {second}"),
                    1 => format!("{first} / {second} / games"),
                    2 => format!("into {first}, {second} and cs"),
                    _ => format!("{first} > {second}"),
                }
            }
            7 => format!("{} hours and still {}", (2 + self.dice.below(48)) * 100, self.pick(&states)),
            8 => format!("usually {}, sometimes gaming", self.pick(&doing)),
            _ => format!("on after {}pm, {} before that", 5 + self.dice.below(6), self.pick(&doing)),
        };
        // 很多人懒得打大写和句号
        if self.chance(45) { text.trim_end_matches('.').to_lowercase() } else { text }
    }
}

/// 取 `count` 个,彼此不重复,也不和 `known` 重复(不分大小写)。取不够时有几个给几个。
fn gather(maker: &mut Maker, count: usize, known: &[String], make: impl Fn(&mut Maker) -> String) -> Vec<String> {
    let mut seen: HashSet<String> = known.iter().map(|item| item.to_lowercase()).collect();
    let mut found = Vec::with_capacity(count);
    for _ in 0..count * 200 {
        if found.len() == count {
            break;
        }
        let item = make(maker);
        if seen.insert(item.to_lowercase()) {
            found.push(item);
        }
    }
    found
}

fn maker(dice: Dice) -> Maker {
    Maker { dice, words: list(WORDS), names: list(NAMES) }
}

fn names_from(dice: Dice, count: usize, known: &[String], english: bool) -> Vec<String> {
    gather(&mut maker(dice), count, known, |maker| {
        loop {
            let name = if english { maker.name() } else { names_zh::name(maker) };
            let fits = !english || (3..=20).contains(&name.len());
            if fits && allowed(&name) && names_zh::allowed(&name) {
                return name;
            }
        }
    })
}

/// 默认取中文的,`english` 是英文的。
pub fn names(count: usize, known: &[String], english: bool) -> Result<Vec<String>, String> {
    Ok(names_from(Dice::new()?, count, known, english))
}

pub fn summaries(count: usize, known: &[String], english: bool) -> Result<Vec<String>, String> {
    let make = if english { Maker::summary } else { names_zh::summary };
    Ok(gather(&mut maker(Dice::new()?), count, known, make))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_mixed_and_never_repeat() {
        let first = names_from(Dice(7), 500, &[], true);

        let more = names_from(Dice(7), 500, &first, true);
        let all: HashSet<String> = first.iter().chain(&more).map(|name| name.to_lowercase()).collect();
        assert_eq!(all.len(), 1000);
        let share = |test: fn(&&String) -> bool| first.iter().filter(test).count() / 5;
        assert!(share(|name| name.bytes().any(|byte| byte.is_ascii_digit())) > 12);
        assert!(share(|name| name.len() <= 6) > 35);
        assert!(share(|name| **name == name.to_lowercase()) > 60);
    }

    #[test]
    fn known_people_and_bad_words_are_refused() {
        for name in ["s1mple", "NiKo_", "m0nesy", "donk07", "xX_steam_Xx", "FaZe", "valve admin", "f4ggy"] {
            assert!(!allowed(name), "{name}");
        }
        assert!(allowed("drift") && allowed("jake_04"));
    }

    #[test]
    fn chinese_names_are_mixed_and_never_repeat() {
        let first = names_from(Dice(11), 500, &[], false);
        let more = names_from(Dice(11), 500, &first, false);
        let all: HashSet<String> = first.iter().chain(&more).map(|name| name.to_lowercase()).collect();
        assert_eq!(all.len(), 1000);
        assert!(all.iter().all(|name| (1..=12).contains(&name.chars().count())), "{all:?}");
        let short = first.iter().filter(|name| name.chars().count() <= 3).count();
        assert!((100..350).contains(&short), "长短要有不同:{short}");
        for name in ["茄子", "小米_", "steam客服", "陈泽07"] {
            assert!(!(allowed(name) && names_zh::allowed(name)), "{name}");
        }
    }

    #[test]
    fn summaries_do_not_repeat() {
        for make in [Maker::summary, names_zh::summary] {
            let made = gather(&mut maker(Dice(3)), 500, &[], make);
            assert_eq!(made.len(), 500);
            assert!(made.iter().all(|text| text.len() < 100), "{made:?}");
        }
    }
}
