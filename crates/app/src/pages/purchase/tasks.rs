//! 最近的内购任务,只在内存里;展开看每个账号的结果。

use cpui::Ui;
use steam::gc::Game;

use super::{arrow, head, line};
use crate::core::purchase::{Stage, Task, TaskAccount, cost, units};
use crate::money;

const KEPT: usize = 60;

#[derive(Default)]
pub struct TaskList {
    /// 新的在前
    tasks: Vec<Task>,
    expanded: Vec<u64>,
}

fn badge(ui: &mut Ui<'_>, stage: Stage) {
    let badge = ui.badge(stage.label());
    match stage {
        Stage::Queued => badge,
        Stage::Running | Stage::Partial => badge.warning(),
        Stage::Completed => badge.success(),
        Stage::Failed => badge.danger(),
    };
}

fn bought(account: &TaskAccount) -> String {
    let goods = account.cart.goods.iter().map(|one| format!("{} ×{}", one.name, one.quantity));
    goods.collect::<Vec<_>>().join("、")
}

/// 跑完的是真的花掉的,没跑完的是预计的。
fn spending(account: &TaskAccount) -> String {
    let currency = &account.cart.currency;
    match account.stage {
        Stage::Failed if account.spent == 0 => "—".to_owned(),
        Stage::Completed | Stage::Failed => money::cents(account.spent, currency),
        _ => format!("约 {}", money::cents(cost(&account.cart.goods), currency)),
    }
}

impl TaskList {
    pub fn put(&mut self, task: Task) {
        match self.tasks.iter_mut().find(|one| one.id == task.id) {
            Some(one) => *one = task,
            None => {
                self.tasks.insert(0, task);
                self.tasks.truncate(KEPT);
            }
        }
    }

    #[cfg(test)]
    pub fn newest_error(&self) -> &str {
        &self.tasks[0].accounts[0].error
    }

    pub fn count(&self, game: Game) -> usize {
        self.tasks.iter().filter(|task| task.game == game).count()
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, game: Game) {
        let mut rows: Vec<(&Task, Option<&TaskAccount>)> = Vec::new();
        for task in self.tasks.iter().filter(|task| task.game == game) {
            rows.push((task, None));
            if self.expanded.contains(&task.id) {
                rows.extend(task.accounts.iter().map(|account| (task, Some(account))));
            }
        }
        if rows.is_empty() {
            ui.text("还没有任务").muted();
            return;
        }
        head(ui, &[("创建时间", 0.0), ("状态", 70.0), ("账号", 40.0), ("件数", 44.0), ("成功/失败", 64.0)]);
        let mut toggled = None;
        let danger = ui.theme().danger;
        ui.scroll().w_fill().max_h(360).children(|ui| {
            for (at, row) in rows.iter().enumerate() {
                ui.key(at, |ui| match *row {
                    (task, None) => {
                        let (_, row) = line(ui).children_with_response(|ui| {
                            ui.row().w_fill().gap(6).items_center().children(|ui| {
                                arrow(ui, self.expanded.contains(&task.id));
                                ui.text(task.created_at.format("%Y-%m-%d %H:%M:%S")).truncate();
                            });
                            ui.row().w(70).children(|ui| badge(ui, task.stage));
                            ui.text(task.accounts.len()).w(40);
                            ui.text(task.units()).w(44);
                            ui.text(format_args!("{} / {}", task.count(Stage::Completed), task.count(Stage::Failed)))
                                .w(64);
                        });
                        if row.clicked() {
                            toggled = Some(task.id);
                        }
                    }
                    (_, Some(account)) => {
                        line(ui).pl(30).children(|ui| {
                            ui.text(&account.cart.name).text_sm().w(96).truncate();
                            ui.row().w(56).children(|ui| badge(ui, account.stage));
                            ui.text(spending(account)).text_sm().w(76).truncate();
                            ui.text(format_args!("{} 件", units(&account.cart.goods))).text_sm().w(44);
                            // 失败的原因可能是「也许已经扣款」,要完整地另起一行
                            if account.error.is_empty() {
                                let goods = bought(account);
                                ui.text(&goods).text_sm().muted().truncate().w_fill().tooltip(&goods);
                            }
                        });
                        if !account.error.is_empty() {
                            ui.row().w_fill().pl(30).pr(8).pb(8).children(|ui| {
                                ui.text(&account.error).text_sm().text_color(danger).w_fill();
                            });
                        }
                    }
                })
            }
        });
        if let Some(id) = toggled {
            match self.expanded.iter().position(|one| *one == id) {
                Some(at) => drop(self.expanded.remove(at)),
                None => self.expanded.push(id),
            }
        }
    }
}
