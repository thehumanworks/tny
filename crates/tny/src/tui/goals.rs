use super::{App, Update};
use crate::goals::{self, runner};
use anyhow::{Context, Result, ensure};
use std::{collections::HashMap, time::Duration};
use tny_kernel::goals::Command;
use tny_ui::{CLEAR, SKY, SOFT};
use tokio::sync::watch;

impl App {
    pub(super) fn goals(&mut self, cmd: &str, args: &str) -> Result<()> {
        let cfg = self.cfg().clone();
        let ledger = goals::ledger(&cfg)?;
        let words = if cmd == "/goal" {
            vec!["add", args]
        } else {
            args.split_whitespace().collect()
        };
        match words.as_slice() {
            ["start"] => {
                goals::require_auto(&cfg)?;
                ensure!(
                    self.supervisor.is_none(),
                    "already supervising this workspace"
                );
                let owner = ledger.supervise()?;
                let (stop, rx) = watch::channel(false);
                self.supervisor = Some(stop);
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let result = runner::drive(owner, cfg, None, rx, true, |_| {}).await;
                    let _ = tx.send(Update::GoalsStopped(result));
                });
                self.screen
                    .print(" Supervising workspace goals until /goals stop or exit");
            }
            ["stop"] => {
                let stop = self
                    .supervisor
                    .as_ref()
                    .context("this window is not supervising goals")?;
                let _ = stop.send(true);
            }
            _ => {
                let command = goals::command(&cfg, &words)?;
                let detail = matches!(command, Command::Show { .. });
                let result = ledger.request(command)?;
                self.screen.print(format!(
                    " {SKY}Goals{CLEAR}\n{}",
                    goals::display(&result, detail)?
                ));
                if result["phase"] == "queued" && self.supervisor.is_none() {
                    self.screen
                        .print(format!(" {SOFT}If no service is running, use /goals start"));
                }
            }
        }
        Ok(())
    }

    pub(super) fn monitor_goals(&mut self) {
        if let Some(handle) = self.monitor.take() {
            handle.abort();
        }
        let Ok(ledger) = goals::ledger(self.cfg()) else {
            return;
        };
        let epoch = self.file_epoch;
        let tx = self.tx.clone();
        self.monitor = Some(tokio::spawn(async move {
            let mut stamp = None;
            let mut previous = HashMap::new();
            let mut initial = true;
            while !tx.is_closed() {
                let current = ledger.stamp();
                if current != stamp
                    && let Ok(board) = ledger.request(Command::List)
                {
                    stamp = current;
                    for goal in board["goals"].as_array().into_iter().flatten() {
                        let id = goal["id"].as_str().unwrap_or_default();
                        let phase = goal["phase"].as_str().unwrap_or_default();
                        let state = (goal["cycle"].as_u64(), phase.to_owned());
                        let changed = previous.get(id) != Some(&state);
                        previous.insert(id.to_owned(), state);
                        if !initial && changed && matches!(phase, "blocked" | "done" | "sleeping") {
                            let _ = tx.send(Update::GoalNotice(epoch, goals::summary(goal)));
                        }
                    }
                }
                initial = false;
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }));
    }
}
