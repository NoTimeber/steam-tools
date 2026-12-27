//! 消费记录:从新到旧一页页读,可按日期、类型、关键字筛,花钱的能导出 CSV。结果只在内存里。

use std::collections::HashMap;

use chrono::{DateTime, Local};
use cpui::{Align, Date, FileDialog, IconName, Side, TableColumn, Ui};
use steam::history::{Entry, Kind, Money};
use store::{account_key, text_cell};

use crate::log::Level;
use crate::pages::Cx;

const SHEET: &str = "history";
const EXPORT: &str = "history-csv";

type Range = Option<(String, String)>;

/// 一个账号读到的记录。
#[derive(Default)]
struct Reading {
    entries: Vec<Entry>,
    pages: usize,
    loading: bool,
    /// 太多了没读全
    truncated: bool,
    error: String,
    finished_at: Option<DateTime<Local>>,
}

#[derive(Default)]
pub struct HistoryPanel {
    name: String,
    /// 按账号键
    readings: HashMap<String, Reading>,
    range: Option<(Date, Date)>,
    kind: Option<Kind>,
    keyword: String,
    /// 等着选好位置写进去的 CSV 和条数
    export: (String, usize),
}

/// 日期范围含两头;设了范围时,看不懂日期的不算。
fn in_range(entry: &Entry, range: &Range) -> bool {
    range.as_ref().is_none_or(|(from, to)| !entry.date.is_empty() && entry.date >= *from && entry.date <= *to)
}

fn has_word(entry: &Entry, word: &str) -> bool {
    let more = [&entry.kind_text, &entry.date, &entry.date_text];
    word.is_empty()
        || entry.items.iter().chain(&entry.payment).chain(more).any(|text| text.to_lowercase().contains(word))
}

/// 一行花了多少:先看总额,没有就看钱包变动。
fn spent(entry: &Entry) -> Option<(&str, f64)> {
    [&entry.total, &entry.wallet_change]
        .into_iter()
        .flatten()
        .find_map(|money| Some((money.currency.as_str(), money.amount?.abs())))
}

/// 花钱的记录和合计。金额写数值,看不懂的写原文、不进合计;有几种币种时多一列币种,各合计一行。
/// 带 BOM,Excel 打开中文不乱码。
fn to_csv(entries: &[&Entry]) -> String {
    let mut totals: Vec<(&str, f64)> = Vec::new();
    for (currency, amount) in entries.iter().filter_map(|entry| spent(entry)) {
        match totals.iter_mut().find(|(known, _)| *known == currency) {
            Some((_, total)) => *total += amount,
            None => totals.push((currency, amount)),
        }
    }
    let mixed = totals.len() > 1;
    let mut lines = vec![match &totals[..] {
        [(currency, _)] if !currency.is_empty() => format!("日期,商品,{}", text_cell(&format!("金额({currency})"))),
        [_, _, ..] => "日期,商品,金额,币种".to_owned(),
        _ => "日期,商品,金额".to_owned(),
    }];
    let mut push = |date: &str, items: &str, amount: String, currency: &str| {
        let mut line = format!("{},{},{amount}", text_cell(date), text_cell(items));
        if mixed {
            line.push_str(&format!(",{}", text_cell(currency)));
        }
        lines.push(line);
    };
    for entry in entries {
        let money = spent(entry);
        let original = || text_cell(entry.total.as_ref().map_or("", |money| &money.text));
        let amount = money.map_or_else(original, |(_, amount)| format!("{amount:.2}"));
        let date = if entry.date.is_empty() { &entry.date_text } else { &entry.date };
        push(date, &entry.items.join(" / "), amount, money.map_or("", |(currency, _)| currency));
    }
    if totals.is_empty() {
        push("合计", "", "0.00".to_owned(), "");
    }
    for (currency, total) in &totals {
        push("合计", "", format!("{total:.2}"), currency);
    }
    format!("\u{feff}{}\r\n", lines.join("\r\n"))
}

fn file_name(name: &str, range: &Range) -> String {
    let bad = |c: char| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_whitespace();
    let name = name.replace(bad, "_");
    let span = range.as_ref().map_or("全部".to_owned(), |(from, to)| format!("{from}至{to}"));
    format!("{name}-消费记录-{span}.csv")
}

impl HistoryPanel {
    #[cfg(test)]
    pub fn look_at(&mut self, name: &str) {
        name.clone_into(&mut self.name);
        self.readings.insert(account_key(name), Reading { loading: true, ..Reading::default() });
    }

    /// 读过的直接显示,没读过或上次中断了就开始读。
    pub fn open(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, name: &str) {
        ui.open_dialog(SHEET);
        if self.name != name {
            name.clone_into(&mut self.name);
            (self.range, self.kind) = (None, None);
            self.keyword.clear();
        }
        let key = account_key(name);
        // 别的账号读完的不留着占内存
        self.readings.retain(|known, reading| *known == key || reading.loading);
        if self.readings.get(&key).is_none_or(|reading| !reading.error.is_empty()) {
            self.start(cx);
        }
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        let reading = self.readings.entry(account_key(&self.name)).or_default();
        if !reading.loading {
            *reading = Reading { loading: true, ..Reading::default() };
            cx.core.load_history(self.name.clone());
        }
    }

    pub fn page(&mut self, key: String, entries: Vec<Entry>) {
        let reading = self.readings.entry(key).or_default();
        reading.pages += 1;
        reading.entries.extend(entries);
    }

    pub fn done(&mut self, key: &str, result: Result<bool, String>, cx: &mut Cx<'_>) {
        let reading = self.readings.entry(key.to_owned()).or_default();
        reading.loading = false;
        reading.finished_at = Some(Local::now());
        let name = cx.data.rows.iter().find(|row| row.key == key).map_or(key, |row| &row.name);
        match result {
            Ok(truncated) => {
                reading.truncated = truncated;
                cx.log.push(Level::Success, format!("{name}：消费记录读完了，共 {} 条", reading.entries.len()));
            }
            Err(error) => {
                cx.log.push(Level::Error, format!("{name}：消费记录没读完：{error}"));
                reading.error = error;
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        if let Some([path]) = ui.file_dialog_result(EXPORT).map(<[_]>::to_vec).as_deref() {
            let (text, count) = std::mem::take(&mut self.export);
            match std::fs::write(path, text) {
                Ok(()) => cx.done(ui, format!("已导出 {count} 条消费记录")),
                Err(error) => cx.failed(ui, format!("导出失败：{error}")),
            }
        }
        if !ui.is_dialog_open(SHEET) {
            return;
        }
        let width = 1080.0_f32.min(ui.window_size().0 - 60.0);
        let mut again = false;
        ui.sheet(SHEET).title(format_args!("{} 消费记录", self.name)).side(Side::Right).size(width).children(|ui| {
            let empty = Reading::default();
            let reading = self.readings.get(&account_key(&self.name)).unwrap_or(&empty);
            status(ui, reading);
            if reading.entries.is_empty() {
                if reading.finished_at.is_some() && reading.error.is_empty() {
                    ui.empty("这个账号没有消费记录").icon(IconName::Receipt).children(|_| {});
                }
                ui.spacer();
            } else {
                let texts = |(from, to): (Date, Date)| {
                    let text = |day: Date| format!("{}-{:02}-{:02}", day.year(), day.month(), day.day());
                    (text(from), text(to))
                };
                let range = self.range.map(texts);
                let ranged: Vec<&Entry> = reading.entries.iter().filter(|entry| in_range(entry, &range)).collect();
                let mut kinds = vec![(None, "全部类型".to_owned())];
                for kind in Kind::ALL {
                    let count = ranged.iter().filter(|entry| entry.kind == kind).count();
                    if count > 0 || self.kind == Some(kind) {
                        kinds.push((Some(kind), format!("{}（{count}）", kind.label())));
                    }
                }
                let word = self.keyword.trim().to_lowercase();
                let wanted = |entry: &&&Entry| self.kind.is_none_or(|kind| entry.kind == kind) && has_word(entry, &word);
                let shown: Vec<&Entry> = ranged.iter().filter(wanted).copied().collect();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    let picker = ui.date_range_picker(&mut self.range).placeholder("全部日期");
                    picker.max(Date::today()).w(230);
                    if self.range.is_some() && ui.button("清除日期").small().ghost().clicked() {
                        self.range = None;
                    }
                    ui.select(&mut self.kind, &kinds).w(150);
                    let input = ui.text_input(&mut self.keyword).placeholder("搜索商品、类型、付款方式、日期");
                    input.clearable().w(220);
                    ui.text(format_args!("显示 {} / {} 条", shown.len(), reading.entries.len())).text_sm().muted();
                    ui.spacer();
                    let spending: Vec<&Entry> = shown.iter().filter(|entry| entry.kind.is_spending()).copied().collect();
                    let export = ui.button(format_args!("导出 CSV（{} 条）", spending.len())).outline();
                    let tip = "导出当前列表里花钱的记录（商店购买、礼物购买、游戏内购买、市场买入）：日期、商品、金额，最后一行合计";
                    if export.tooltip(tip).disabled(spending.is_empty()).clicked() {
                        self.export = (to_csv(&spending), spending.len());
                        let dialog = FileDialog::save_file().file_name(file_name(&self.name, &range));
                        ui.show_file_dialog(EXPORT, dialog.filter("CSV", &["csv"]));
                    }
                });
                if shown.is_empty() {
                    ui.empty("没有符合条件的记录").icon(IconName::Search).children(|_| {});
                    ui.spacer();
                } else {
                    table(ui, &shown);
                }
            }
            // 右下角留给运行日志的按钮
            ui.row().w_fill().pr(48).gap(8).items_center().children(|ui| {
                let note = "数据来自 Steam 网页「购买记录」。市场交易只有合并后的金额，看不到具体是哪件饰品。";
                ui.text(note).text_sm().muted();
                ui.spacer();
                again = ui.button("重新读取").outline().disabled(reading.loading).clicked();
                if ui.button("关闭").outline().clicked() {
                    ui.close_dialog(SHEET);
                }
            });
        });
        if again {
            self.start(cx);
        }
    }
}

fn status(ui: &mut Ui<'_>, reading: &Reading) {
    let (count, pages) = (reading.entries.len(), reading.pages);
    if reading.loading {
        ui.row().gap(8).items_center().children(|ui| {
            ui.spinner();
            ui.text(format_args!("正在从 Steam 读取：已读 {pages} 页、{count} 条（一页页翻，记录多的账号要等一会）"));
        });
    } else if let Some(at) = reading.finished_at.filter(|_| reading.error.is_empty()) {
        ui.text(format_args!("共 {count} 条、{pages} 页，读取于 {}", at.format("%Y-%m-%d %H:%M:%S"))).muted();
    }
    if !reading.error.is_empty() {
        let more = if count > 0 {
            format!("。下面是已读到的 {count} 条，可以点「重新读取」再试。")
        } else {
            String::new()
        };
        ui.alert(format_args!("{}{more}", reading.error)).title("读取中断").danger();
    }
    if reading.truncated {
        ui.alert(format_args!("读到 {pages} 页就停了，更早的记录没有读。")).warning();
    }
}

fn table(ui: &mut Ui<'_>, entries: &[&Entry]) {
    let columns = [
        TableColumn::new("日期").w(92),
        TableColumn::new("商品").w_fill(),
        TableColumn::new("类型").w(150),
        TableColumn::new("付款方式").w(150),
        TableColumn::new("总额").w(100).align(Align::End),
        TableColumn::new("钱包变动").w(100).align(Align::End),
        TableColumn::new("钱包余额").w(100).align(Align::End),
    ];
    ui.table(&columns, entries.len()).row_height(36).h_fill().selected(&mut None).show(|line, index| {
        let entry = entries[index];
        line.text(if entry.date.is_empty() { &entry.date_text } else { &entry.date });
        line.cell(|ui| lines(ui, &entry.items));
        line.cell(|ui| {
            ui.row().gap(4).items_center().children(|ui| {
                let badge = ui.badge(entry.kind.label()).tooltip(&entry.kind_text);
                match entry.kind {
                    Kind::Purchase | Kind::Gift | Kind::InGame => drop(badge.primary()),
                    Kind::MarketSell | Kind::Wallet => drop(badge.success()),
                    Kind::Refund => drop(badge.warning()),
                    Kind::MarketBuy | Kind::Conversion | Kind::Other => drop(badge),
                }
                if entry.market_count > 1 {
                    ui.text(format_args!("{} 笔", entry.market_count)).text_sm().muted();
                }
                if entry.refunded && entry.kind != Kind::Refund {
                    ui.badge("含退款").warning();
                }
            });
        });
        line.cell(|ui| lines(ui, &entry.payment));
        line.cell(|ui| amount(ui, entry.total.as_ref(), false));
        line.cell(|ui| amount(ui, entry.wallet_change.as_ref(), true));
        line.cell(|ui| amount(ui, entry.wallet_balance.as_ref(), false));
    });
}

/// 几行内容并成一行,放不下时放上去看全部。
fn lines(ui: &mut Ui<'_>, texts: &[String]) {
    if texts.is_empty() {
        ui.text("—").muted();
        return;
    }
    let text = texts.join(" / ");
    ui.text(&text).truncate().tooltip(&text);
}

fn amount(ui: &mut Ui<'_>, money: Option<&Money>, signed: bool) {
    let theme = ui.theme();
    let Some(money) = money else {
        ui.text("—").muted();
        return;
    };
    let text = ui.text(&money.text);
    match money.amount.filter(|_| signed) {
        Some(amount) if amount > 0.0 => drop(text.text_color(theme.success)),
        Some(amount) if amount < 0.0 => drop(text.text_color(theme.danger)),
        _ => {}
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn entry(date: &str, item: &str, kind: Kind, amount: f64, currency: &str) -> Entry {
        let money =
            |amount: f64| Some(Money { text: format!("{amount:.2}"), amount: Some(amount), currency: currency.into() });
        Entry {
            date: date.into(),
            date_text: date.into(),
            items: vec![item.into()],
            kind_text: kind.label().into(),
            kind,
            market_count: 0,
            payment: vec!["Steam 钱包".into()],
            refunded: false,
            total: money(amount),
            wallet_change: money(if kind.is_spending() { -amount } else { amount }),
            wallet_balance: None,
        }
    }

    #[test]
    fn filters_by_date_and_word() {
        let one = entry("2026-10-01", "Half-Life", Kind::Purchase, 9.9, "CNY");
        let range = |from: &str, to: &str| Some((from.to_owned(), to.to_owned()));
        assert!(in_range(&one, &None) && in_range(&one, &range("2026-10-01", "2026-10-01")));
        assert!(!in_range(&one, &range("2026-10-02", "2026-10-09")));
        assert!(!in_range(&Entry { date: String::new(), ..one.clone() }, &range("2000-01-01", "2030-01-01")));
        assert!(["", "half", "钱包", "10-01", "商店"].iter().all(|word| has_word(&one, word)));
        assert!(!has_word(&one, "dota"));
    }

    #[test]
    fn csv_adds_up_per_currency() {
        let mut one = entry("2026-10-01", "=Half, Life", Kind::Purchase, 9.9, "CNY");
        one.items.push("DLC".into());
        let two = entry("2026-10-02", "Key", Kind::InGame, 17.0, "CNY");
        let csv = to_csv(&[&one, &two]);
        assert_eq!(
            csv,
            "\u{feff}日期,商品,金额(CNY)\r\n2026-10-01,\"'=Half, Life / DLC\",9.90\r\n2026-10-02,Key,17.00\r\n合计,,26.90\r\n"
        );
        let mut odd = entry("2026-10-03", "Game", Kind::Gift, 5.0, "USD");
        let mixed = to_csv(&[&two, &odd]);
        assert!(mixed.contains("日期,商品,金额,币种") && mixed.ends_with("合计,,17.00,CNY\r\n合计,,5.00,USD\r\n"));
        (odd.total, odd.wallet_change) =
            (Some(Money { text: "待定".into(), amount: None, currency: String::new() }), None);
        assert_eq!(to_csv(&[&odd]), "\u{feff}日期,商品,金额\r\n2026-10-03,Game,待定\r\n合计,,0.00\r\n");
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_name("a/b c", &None), "a_b_c-消费记录-全部.csv");
        let range = Some(("2026-01-01".to_owned(), "2026-02-01".to_owned()));
        assert_eq!(file_name("bob", &range), "bob-消费记录-2026-01-01至2026-02-01.csv");
    }
}
