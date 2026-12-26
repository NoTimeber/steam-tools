//! 运行日志:只在内存里留最近的若干条。

use std::collections::VecDeque;

const CAPACITY: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Error,
}

pub struct Line {
    /// 启动后多少秒
    pub at: u64,
    pub level: Level,
    pub text: String,
}

#[derive(Default)]
pub struct Log {
    lines: VecDeque<Line>,
}

impl Log {
    pub fn push(&mut self, at: u64, level: Level, text: impl Into<String>) {
        if self.lines.len() == CAPACITY {
            self.lines.pop_front();
        }
        self.lines.push_back(Line { at, level, text: text.into() });
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn get(&self, index: usize) -> Option<&Line> {
        self.lines.get(index)
    }

    pub fn clear(&mut self) {
        self.lines.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_recent_lines() {
        let mut log = Log::default();
        for i in 0..CAPACITY as u64 + 3 {
            log.push(i, Level::Info, "x");
        }
        assert_eq!(log.len(), CAPACITY);
        assert_eq!(log.get(0).unwrap().at, 3);
    }
}
