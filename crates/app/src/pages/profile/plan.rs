//! 按填写的方式给每个账号分配新资料。只算,不碰界面和网络。

use std::path::PathBuf;

use steam::profile::NAME_MAX;
use store::ProfileLibrary;

use crate::core::profile::Want;

pub const NAME: usize = 0;
pub const AVATAR: usize = 1;
pub const SUMMARY: usize = 2;
pub const COUNTRY: usize = 3;
pub const LABELS: [&str; 4] = ["名称", "头像", "简介", "国家/地区"];

/// 一项怎么填。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Fill {
    /// 要改这一项
    pub on: bool,
    /// 从资料库分配,否则统一填写
    pub library: bool,
    pub random: bool,
    /// 按顺序时从第几个开始(从 1 数)
    pub start: u32,
}

/// 统一填写的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Same {
    pub name: String,
    pub numbered: bool,
    pub first: u32,
    pub avatar: Option<PathBuf>,
    pub summary: String,
    /// `None` 是还没选
    pub country: Option<String>,
}

impl Default for Same {
    fn default() -> Self {
        let empty = String::new;
        Self { name: empty(), numbered: true, first: 1, avatar: None, summary: empty(), country: None }
    }
}

pub fn stock(library: &ProfileLibrary) -> [usize; 4] {
    [library.names.len(), library.avatars.len(), library.summaries.len(), library.countries.len()]
}

fn random(below: usize) -> usize {
    let mut bytes = [0; 8];
    // 取不到随机数时按顺序也能用
    let _ = getrandom::fill(&mut bytes);
    (u64::from_le_bytes(bytes) % below.max(1) as u64) as usize
}

/// 给 `count` 个账号各挑一个(下标)。用完一遍才会重复。
fn deal(count: usize, stock: usize, fill: &Fill) -> Vec<usize> {
    if stock == 0 {
        return Vec::new();
    }
    if !fill.random {
        let start = fill.start.max(1) as usize - 1;
        return (0..count).map(|at| (start + at) % stock).collect();
    }
    let mut dealt = Vec::with_capacity(count);
    while dealt.len() < count {
        let mut pass: Vec<usize> = (0..stock).collect();
        for at in (1..stock).rev() {
            pass.swap(at, random(at + 1));
        }
        dealt.extend(pass);
    }
    dealt.truncate(count);
    dealt
}

/// 每个账号的新资料,和按顺序分配后下次该从哪开始;填得不对返回要给用户看的话。
pub fn assign(
    count: usize,
    fills: &[Fill; 4],
    same: &Same,
    library: &ProfileLibrary,
) -> Result<(Vec<Want>, [usize; 4]), String> {
    if !fills.iter().any(|fill| fill.on) {
        return Err("先勾选要改的项目".to_owned());
    }
    let stock = stock(library);
    let mut next = library.next;
    let mut wants = vec![Want::default(); count];
    for (field, fill) in fills.iter().enumerate().filter(|(_, fill)| fill.on) {
        if fill.library {
            if stock[field] == 0 {
                return Err(format!("资料库里还没有{}，先导入", LABELS[field]));
            }
            for (want, at) in wants.iter_mut().zip(deal(count, stock[field], fill)) {
                match field {
                    NAME => want.name = Some(library.names[at].clone()),
                    AVATAR => want.avatar = Some(library.avatars[at].clone()),
                    SUMMARY => want.summary = Some(library.summaries[at].clone()),
                    _ => want.country = Some(library.countries[at].clone()),
                }
            }
            if !fill.random {
                next[field] = (fill.start.max(1) as usize - 1 + count) % stock[field];
            }
            continue;
        }
        match field {
            NAME => {
                let base = same.name.trim();
                if base.is_empty() {
                    return Err("请填写名称".to_owned());
                }
                // 序号补成一样长:01、02 … 10
                let last = u64::from(same.first) + count as u64 - 1;
                let width = last.to_string().len().max(2);
                for (at, want) in (u64::from(same.first)..).zip(&mut wants) {
                    let name = if same.numbered { format!("{base}{at:0width$}") } else { base.to_owned() };
                    check_name(&name)?;
                    want.name = Some(name);
                }
            }
            AVATAR => {
                let path = same.avatar.as_ref().ok_or("请选择头像图片")?;
                wants.iter_mut().for_each(|want| want.avatar = Some(path.clone()));
            }
            SUMMARY => wants.iter_mut().for_each(|want| want.summary = Some(same.summary.trim().to_owned())),
            _ => {
                let country = same.country.as_ref().ok_or("请选择国家/地区")?;
                wants.iter_mut().for_each(|want| want.country = Some(country.clone()));
            }
        }
    }
    Ok((wants, next))
}

pub fn check_name(name: &str) -> Result<(), String> {
    match name.trim().chars().count() {
        0 => Err("名称不能为空".to_owned()),
        length if length > NAME_MAX => Err(format!("名称最多 {NAME_MAX} 个字，「{name}」有 {length} 个字")),
        _ => Ok(()),
    }
}

/// 一行一个;去掉空行和重复的。
fn lines(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|line| !line.is_empty()) {
        if seen.insert(line) {
            found.push(line.to_owned());
        }
    }
    found
}

/// 名称列表,和因为太长没收的个数。
pub fn parse_names(text: &str) -> (Vec<String>, usize) {
    let all = lines(text);
    let total = all.len();
    let good: Vec<String> = all.into_iter().filter(|name| check_name(name).is_ok()).collect();
    let skipped = total - good.len();
    (good, skipped)
}

/// 简介一行一条,`\n` 当换行。
pub fn parse_summaries(text: &str) -> Vec<String> {
    lines(text).into_iter().map(|line| line.replace("\\n", "\n")).collect()
}

pub fn summaries_text(summaries: &[String]) -> String {
    summaries.iter().map(|text| text.replace("\r\n", "\n").replace('\n', "\\n")).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> ProfileLibrary {
        ProfileLibrary {
            names: ["甲", "乙", "丙"].map(str::to_owned).into(),
            avatars: vec!["a.png".into(), "b.png".into()],
            ..ProfileLibrary::default()
        }
    }

    fn on(library: bool, random: bool, start: u32) -> Fill {
        Fill { on: true, library, random, start }
    }

    #[test]
    fn library_is_dealt_in_order_and_remembers_where_it_stopped() {
        let fills = [on(true, false, 2), on(true, false, 1), Fill::default(), Fill::default()];
        let (wants, next) = assign(4, &fills, &Same::default(), &library()).unwrap();
        let names: Vec<&str> = wants.iter().filter_map(|want| want.name.as_deref()).collect();
        assert_eq!(names, ["乙", "丙", "甲", "乙"]);
        assert_eq!(wants[1].avatar, Some("b.png".into()));
        assert!(wants.iter().all(|want| want.summary.is_none() && want.country.is_none()), "没勾的不动");
        assert_eq!(next, [2, 0, 0, 0]);
    }

    /// 随软件给的两份 TXT 能整份导入,没有重复和太长的。
    #[test]
    fn bundled_lists_import_whole() {
        let names = parse_names(include_str!("../../../../../资料库素材/英文名称500.txt"));
        assert_eq!((names.0.len(), names.1), (500, 0));
        assert_eq!(parse_summaries(include_str!("../../../../../资料库素材/英文简介200.txt")).len(), 200);
    }

    #[test]
    fn random_repeats_only_after_everything_is_used() {
        for _ in 0..50 {
            let dealt = deal(7, 3, &on(true, true, 1));
            assert_eq!(dealt.len(), 7);
            for pass in dealt.as_chunks::<3>().0 {
                let mut pass = pass.to_vec();
                pass.sort_unstable();
                assert_eq!(pass, [0, 1, 2]);
            }
        }
    }

    #[test]
    fn numbers_are_added_with_the_same_width() {
        let fills = [on(false, false, 1), Fill::default(), Fill::default(), on(false, false, 1)];
        let same = Same { name: " Lucky ".into(), first: 9, country: Some("US".into()), ..Same::default() };
        let (wants, next) = assign(2, &fills, &same, &library()).unwrap();
        assert_eq!(wants[0].name.as_deref(), Some("Lucky09"));
        assert_eq!(wants[1].name.as_deref(), Some("Lucky10"));
        assert_eq!((wants[1].country.as_deref(), next), (Some("US"), [0; 4]));
        let long = Same { name: "字".repeat(31), ..Same::default() };
        assert!(assign(1, &fills, &long, &library()).unwrap_err().contains("最多 32"));
    }

    #[test]
    fn missing_input_is_explained() {
        let none = [Fill::default(); 4];
        assert!(assign(1, &none, &Same::default(), &library()).unwrap_err().contains("勾选"));
        for (field, word) in [(NAME, "名称"), (AVATAR, "头像"), (COUNTRY, "国家")] {
            let mut fills = none;
            fills[field] = on(false, false, 1);
            assert!(assign(1, &fills, &Same::default(), &library()).unwrap_err().contains(word));
        }
        let mut fills = none;
        fills[SUMMARY] = on(true, false, 1);
        assert!(assign(1, &fills, &Same::default(), &library()).unwrap_err().contains("资料库"));
    }

    #[test]
    fn pasted_lists_are_cleaned() {
        let text = format!("\u{feff}甲\r\n\r\n 乙 \n甲\n{}", "长".repeat(33));
        assert_eq!(parse_names(&text), (vec!["甲".to_owned(), "乙".to_owned()], 1));
        let summaries = parse_summaries("第一行\\n第二行\n你好");
        assert_eq!(summaries, ["第一行\n第二行", "你好"]);
        assert_eq!(parse_summaries(&summaries_text(&summaries)), summaries);
    }
}
