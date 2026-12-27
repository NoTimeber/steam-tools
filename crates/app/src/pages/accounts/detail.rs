//! 账户详情:「概览」一列卡片,「日志」是这次运行里这个账号的日志。不显示密码、令牌和 cookie 本身。

use std::collections::HashMap;
use std::fmt::Display;
use std::time::Duration;

use chrono::{DateTime, Datelike, Local, NaiveDate};
use cpui::{IconName, Ui};
use steam::gc::Game;

use super::{Act, status_badge};
use crate::core::{Detail, Gc, Row, Status, guard_code};
use crate::log::Level;
use crate::pages::{Cx, code_bar, pressable, proxy_view};
use crate::{money, shell};

#[derive(Default)]
pub struct DetailView {
    log: bool,
    /// 读好的账号键和资料;`None` 要重新读
    loaded: Option<(String, Detail)>,
    /// 读过库存的账号有几件
    pub inventory: HashMap<String, usize>,
}

/// 「3 小时前」「5 天后」。
fn from_now(at: DateTime<Local>, now: DateTime<Local>) -> String {
    let seconds = (at - now).num_seconds();
    let (amount, later) = (seconds.abs(), seconds > 0);
    let text = match amount {
        ..60 => return if later { "马上" } else { "刚刚" }.to_owned(),
        60..3600 => format!("{} 分钟", amount / 60),
        3600..86400 => format!("{} 小时", amount / 3600),
        86400..2_592_000 => format!("{} 天", amount / 86400),
        2_592_000..31_536_000 => format!("{} 个月", amount / 2_592_000),
        _ => format!("{} 年", amount / 31_536_000),
    };
    format!("{text}{}", if later { "后" } else { "前" })
}

fn day_label(day: NaiveDate, today: NaiveDate) -> String {
    match (today - day).num_days() {
        0 => "今天".to_owned(),
        1 => "昨天".to_owned(),
        _ if day.year() == today.year() => format!("{} 月 {} 日", day.month(), day.day()),
        _ => format!("{} 年 {} 月 {} 日", day.year(), day.month(), day.day()),
    }
}

/// 一项资料:上面是名字,下面是内容。
fn field(ui: &mut Ui<'_>, label: &str, value: impl FnOnce(&mut Ui<'_>)) {
    ui.column().w_fill().gap(3).children(|ui| {
        ui.text(label).text_sm().muted();
        value(ui);
    });
}

fn text_field(ui: &mut Ui<'_>, label: &str, value: impl Display) {
    let value = value.to_string();
    let value = if value.is_empty() { "—" } else { &value };
    field(ui, label, |ui| drop(ui.text(value).w_fill()));
}

/// 相对时间,放上去看具体时间。
fn time_field(ui: &mut Ui<'_>, label: &str, at: Option<DateTime<Local>>) {
    let Some(at) = at else { return text_field(ui, label, "") };
    field(ui, label, |ui| drop(ui.text(from_now(at, Local::now())).tooltip(at.format("%Y-%m-%d %H:%M:%S"))));
}

fn badge_field(ui: &mut Ui<'_>, label: &str, on: bool, [yes, no]: [&str; 2]) {
    field(ui, label, |ui| {
        let badge = ui.badge(if on { yes } else { no });
        drop(if on { badge.success() } else { badge });
    });
}

fn card(ui: &mut Ui<'_>, icon: IconName, title: &str, fields: impl FnOnce(&mut Ui<'_>)) {
    ui.column().w_fill().p(16).gap(12).bg_surface().bordered().rounded_lg().children(|ui| {
        ui.row().gap(8).items_center().children(|ui| {
            let color = ui.theme().accent;
            ui.icon(icon).text_color(color);
            ui.text(title).font_semibold();
        });
        ui.grid(200.0).gap(14).children(fields);
    });
}

impl DetailView {
    pub fn changed(&mut self) {
        self.loaded = None;
    }

    /// 点进另一个账号:从概览开始。
    pub fn reopened(&mut self) -> Self {
        Self { inventory: std::mem::take(&mut self.inventory), ..Self::default() }
    }

    #[cfg(test)]
    pub fn show_log(&mut self, log: bool) {
        self.log = log;
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>, key: &str, act: &mut Option<Act>) {
        let Some(row) = cx.data.rows.iter().find(|row| row.key == key) else { return };
        let count = cx.log.about(&row.name).count();
        let log = if count == 0 { "日志".to_owned() } else { format!("日志 {count}") };
        ui.tabs(&mut self.log, &[(false, "概览".to_owned()), (true, log)]).line();
        if self.log {
            return logs(ui, cx, &row.name);
        }
        if self.loaded.as_ref().is_none_or(|(loaded, _)| loaded != key) {
            match cx.core.detail(key) {
                Ok(detail) => self.loaded = Some((key.to_owned(), detail.unwrap_or_default())),
                Err(error) => {
                    ui.alert(format_args!("读取账户详情失败：{error}")).danger();
                    return;
                }
            }
        }
        let Some((_, detail)) = &self.loaded else { return };
        let inventory = self.inventory.get(key).copied();
        ui.scroll().fill().gap(12).children(|ui| {
            profile(ui, cx, row, detail);
            card(ui, IconName::Wallet, "钱包", |ui| {
                let balance = row.balance.map(|balance| money::format(balance, row.currency));
                text_field(ui, "余额", balance.as_deref().unwrap_or("没有钱包"));
                text_field(ui, "货币", row.currency.map_or("", money::iso));
            });
            session(ui, cx, row, detail);
            guard(ui, row, act);
            card(ui, IconName::Play, "游戏协调器", |ui| {
                let on = |game| cx.gc(key) == Gc::On(game);
                badge_field(ui, "CS2 GC", on(Game::Cs2), ["已连接", "未连接"]);
                badge_field(ui, "TF2 GC", on(Game::Tf2), ["已连接", "未连接"]);
                text_field(ui, "库存", inventory.map(|count| format!("{count} 件")).unwrap_or_default());
            });
            // 最后一张卡片别被运行日志的按钮盖住
            ui.row().h(40).children(|_| {});
        });
        // 相对时间会走
        ui.request_repaint_after(Duration::from_secs(30));
    }
}

fn profile(ui: &mut Ui<'_>, cx: &Cx<'_>, row: &Row, detail: &Detail) {
    card(ui, IconName::User, "个人资料", |ui| {
        text_field(ui, "昵称", &detail.persona);
        field(ui, "Steam64 ID", |ui| {
            if row.steam_id.is_empty() {
                ui.text("—");
            } else if ui.button(&row.steam_id).link().tooltip("在浏览器里打开 Steam 个人资料").clicked() {
                shell::open_url(&format!("https://steamcommunity.com/profiles/{}", row.steam_id));
            }
        });
        text_field(ui, "商店国家/地区", &row.country);
        text_field(ui, "登录国家/地区", &detail.login_country);
        let group = cx.group_name(&row.group_id);
        text_field(ui, "分组", if group.is_empty() { "未分组" } else { group });
        text_field(ui, "记住登录", if detail.remember { "是" } else { "否" });
        text_field(ui, "账号密码", if detail.has_password { "已保存" } else { "没有" });
    });
}

fn session(ui: &mut Ui<'_>, cx: &Cx<'_>, row: &Row, detail: &Detail) {
    let status = cx.status(&row.key);
    let online = *status == Status::Online;
    card(ui, IconName::Wifi, "会话", |ui| {
        field(ui, "实时状态", |ui| status_badge(ui, status));
        badge_field(ui, "refreshToken", detail.has_refresh_token, ["已保存", "没有"]);
        time_field(ui, "令牌过期时间", detail.token_expires);
        time_field(ui, "会话保存于", detail.saved_at);
        let web = detail.web.filter(|_| online);
        field(ui, "网页 cookie", |ui| match web {
            Some((at, _)) => {
                let text = format!("{} 个，{}获取", detail.cookies, from_now(at, Local::now()));
                ui.text(text).tooltip(at.format("%Y-%m-%d %H:%M:%S"));
            }
            None => drop(ui.text(if online { "—" } else { "不在线" })),
        });
        time_field(ui, "下次自动刷新 cookie", web.map(|(_, next)| next));
        text_field(ui, "Steam 看到的 IP", if online { &detail.public_ip } else { "" });
        text_field(ui, "机器名称", steam::session::DEVICE_NAME);
        let proxy = proxy_view(cx, row);
        field(ui, "代理", |ui| drop(ui.text(&proxy.label).tooltip(&proxy.tip)));
        text_field(ui, "User-Agent", steam::web::USER_AGENT);
    });
}

fn guard(ui: &mut Ui<'_>, row: &Row, act: &mut Option<Act>) {
    card(ui, IconName::ShieldCheck, "Steam Guard", |ui| {
        let guard = if row.has_mafile {
            "手机令牌（有 maFile）"
        } else if row.shared_secret.is_empty() {
            "没有"
        } else {
            "手机令牌（只有 shared_secret）"
        };
        text_field(ui, "令牌", guard);
        let confirm =
            if row.can_confirm { "可以（有 identity_secret）" } else { "不行（没有 identity_secret）" };
        text_field(ui, "自动确认交易", confirm);
        let Some((code, left)) = guard_code(&row.shared_secret) else { return };
        field(ui, "验证码", |ui| {
            let copy = pressable(ui, "点击复制", |ui| {
                ui.column().gap(5).children(|ui| {
                    ui.text(&code).mono().text_size(26).font_bold();
                    ui.row().gap(8).items_center().children(|ui| {
                        code_bar(ui, 90.0, left);
                        ui.text(format_args!("{left}s")).text_sm().muted();
                    });
                });
            });
            if copy.clicked() {
                let done = format!("已复制验证码 {code}");
                *act = Some(Act::Copy(code, done));
            }
        });
        ui.request_repaint_after(Duration::from_secs(1));
    });
}

fn logs(ui: &mut Ui<'_>, cx: &Cx<'_>, name: &str) {
    let lines: Vec<_> = cx.log.about(name).collect();
    if lines.is_empty() {
        ui.empty("还没有日志").icon(IconName::Clock).description("账号登录后这里会显示。").children(|_| {});
        return;
    }
    let today = Local::now().date_naive();
    ui.scroll().fill().gap(12).children(|ui| {
        for day in lines.chunk_by(|a, b| a.0.at.date_naive() == b.0.at.date_naive()) {
            ui.column().w_fill().p(16).gap(8).bg_surface().bordered().rounded_lg().children(|ui| {
                ui.row().gap(8).items_center().children(|ui| {
                    ui.text(day_label(day[0].0.at.date_naive(), today)).font_semibold();
                    ui.text(day.len()).text_sm().muted();
                });
                for (line, text) in day {
                    ui.row().w_fill().gap(10).items_start().children(|ui| {
                        ui.text(line.at.format("%H:%M:%S")).mono().text_sm().muted();
                        ui.row().w(48).children(|ui| match line.level {
                            Level::Info => drop(ui.badge("信息")),
                            Level::Success => drop(ui.badge("成功").success()),
                            Level::Warn => drop(ui.badge("警告").warning()),
                            Level::Error => drop(ui.badge("错误").danger()),
                        });
                        ui.text(text).w_fill();
                    });
                }
            });
        }
        ui.row().h(40).children(|_| {});
    });
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::*;

    #[test]
    fn relative_times() {
        let now = Local::now();
        let text = |seconds| from_now(now + TimeDelta::seconds(seconds), now);
        assert_eq!([text(-5), text(5)], ["刚刚", "马上"]);
        assert_eq!([text(-120), text(7200)], ["2 分钟前", "2 小时后"]);
        assert_eq!([text(86400 * 29), text(-86400 * 65), text(86400 * 800)], ["29 天后", "2 个月前", "2 年后"]);
    }

    #[test]
    fn day_names() {
        let day = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        let today = day(2027, 1, 1);
        assert_eq!(day_label(today, today), "今天");
        assert_eq!(day_label(day(2026, 12, 31), today), "昨天");
        assert_eq!(day_label(day(2026, 12, 3), today), "2026 年 12 月 3 日");
        assert_eq!(day_label(day(2027, 1, 1), day(2027, 3, 1)), "1 月 1 日");
    }
}
