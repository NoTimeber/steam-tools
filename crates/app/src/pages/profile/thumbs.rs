//! 界面上的头像小图:画到了才读,只留最近画过的一部分,离开页面就全放掉。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use cpui::Bitmap;

/// 最多留几张,每张约 135 KB。正在画的不算超,一屏放得下多少就留多少。
const KEEP: usize = 120;

type Shown = Result<Bitmap, String>;

#[derive(Default)]
pub(super) struct Thumbs {
    /// 图片位置 → 小图和最后画到的时候;`None` 是在读,错误是打不开的原因
    kept: HashMap<PathBuf, (Option<Shown>, u64)>,
    /// 这一遍画到的
    seen: RefCell<HashSet<PathBuf>>,
    now: u64,
}

impl Thumbs {
    /// 要画这张;还没读好的是 `None`,画完这一遍由 [`Self::tidy`] 去读。
    pub fn get(&self, path: &Path) -> Option<&Shown> {
        if path.as_os_str().is_empty() {
            return None;
        }
        self.seen.borrow_mut().insert(path.to_owned());
        self.kept.get(path)?.0.as_ref()
    }

    /// 读好了一张;等的时候已经放掉的就不要了。
    pub fn put(&mut self, path: &Path, shown: Shown) {
        if let Some((kept, _)) = self.kept.get_mut(path) {
            *kept = Some(shown);
        }
    }

    /// 画完一遍后收拾:太久没画到的放掉。返回要去读的。
    pub fn tidy(&mut self) -> Vec<PathBuf> {
        self.now += 1;
        let mut wanted = Vec::new();
        for path in self.seen.get_mut().drain() {
            let kept = self.kept.entry(path).or_insert_with_key(|path| {
                wanted.push(path.clone());
                (None, 0)
            });
            kept.1 = self.now;
        }
        let extra = self.kept.len().saturating_sub(KEEP);
        if extra > 0 {
            let mut old: Vec<(u64, PathBuf)> = self.kept.iter().map(|(path, kept)| (kept.1, path.clone())).collect();
            old.retain(|(used, _)| *used < self.now);
            old.sort_unstable();
            for (_, path) in old.iter().take(extra) {
                self.kept.remove(path);
            }
        }
        wanted
    }

    pub fn clear(&mut self) {
        self.kept = HashMap::new();
        self.seen.get_mut().clear();
    }

    #[cfg(test)]
    pub fn sample(&mut self, path: PathBuf, shown: Shown) {
        self.kept.insert(path, (Some(shown), self.now));
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.kept.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(at: usize) -> PathBuf {
        PathBuf::from(format!("{at}.png"))
    }

    #[test]
    fn only_recent_pictures_are_kept() {
        let mut thumbs = Thumbs::default();
        for page in 0..10 {
            for at in page * 60..(page + 1) * 60 {
                assert!(thumbs.get(&path(at)).is_none());
            }
            let wanted = thumbs.tidy();
            assert_eq!(wanted.len(), 60);
            wanted.iter().for_each(|path| thumbs.put(path, Err("坏的".to_owned())));
            assert!(thumbs.len() <= KEEP);
        }
        assert!(thumbs.get(&path(599)).is_some() && thumbs.get(&path(480)).is_some());
        assert!(thumbs.tidy().is_empty(), "留着的不用再读");
        thumbs.put(&path(0), Err("迟到的".to_owned()));
        assert!(thumbs.get(&path(0)).is_none(), "放掉的读好了也不要");
        assert_eq!(thumbs.tidy(), [path(0)], "又画到就再读");
        thumbs.clear();
        assert_eq!(thumbs.len(), 0);
    }

    #[test]
    fn everything_on_screen_stays() {
        let mut thumbs = Thumbs::default();
        for _ in 0..3 {
            (0..KEEP * 2).for_each(|at| drop(thumbs.get(&path(at)).cloned()));
            thumbs.tidy();
            assert_eq!(thumbs.len(), KEEP * 2);
        }
    }
}
