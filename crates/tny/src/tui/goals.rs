use super::{App, Update};
use crate::goals::{self, runner};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, time::Duration};
use tny_kernel::goals::Command;
use tny_kernel::store;
use tokio::sync::{oneshot, watch};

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
                let (stop, rx) = watch::channel(false);
                self.supervisor = Some(stop);
                let tx = self.tx.clone();
                let epoch = self.file_epoch;
                tokio::spawn(async move {
                    let result = async {
                        let owner =
                            tokio::task::spawn_blocking(move || ledger.supervise()).await??;
                        let _ = tx.send(Update::GoalNotice(
                            epoch,
                            "Supervising workspace goals until /goals stop or exit".into(),
                        ));
                        runner::drive(owner, cfg, None, rx, true, |_| {}).await
                    }
                    .await;
                    let _ = tx.send(Update::GoalsStopped(result));
                });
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
                let previous = self.goal_requests.take();
                let tx = self.tx.clone();
                let epoch = self.file_epoch;
                // Preserve input order without taking disk locks on the input loop.
                self.goal_requests = Some(tokio::spawn(async move {
                    if let Some(task) = previous {
                        let _ = task.await;
                    }
                    let result = tokio::task::spawn_blocking(move || {
                        let detail = matches!(command, Command::Show { .. });
                        let value = ledger.request(command)?;
                        Ok((
                            goals::display(&cfg, &ledger, &value, detail)?,
                            value["phase"] == "queued",
                        ))
                    })
                    .await
                    .unwrap_or_else(|e| Err(e.into()));
                    let _ = tx.send(Update::GoalReply(epoch, result));
                }));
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
        let seen = crate::control::workspace_dir(self.cfg()).join("goal-notices.json");
        let epoch = self.file_epoch;
        let tx = self.tx.clone();
        let cfg = self.cfg().clone();
        self.monitor = Some(tokio::spawn(async move {
            let mut stamp = None;
            // Terminal-local cursor. Questions stay visible on every relaunch.
            let mut previous: BTreeMap<String, u64> = store::read(&seen)
                .ok()
                .flatten()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default();
            let mut paused = None;
            let mut blocked = BTreeMap::new();
            while !tx.is_closed() {
                let current = ledger.stamp();
                if current != stamp
                    && let Ok(board) = ledger.request(Command::List)
                {
                    stamp = current;
                    let interrupted = board["reconcile"].as_str().map(str::to_owned);
                    if interrupted != paused {
                        if let Some(id) = &interrupted {
                            let notice = goals::recovery_notice(&cfg, &ledger, id);
                            let _ = tx.send(Update::GoalNotice(epoch, notice));
                        }
                        paused = interrupted;
                    }
                    let mut changed = false;
                    for goal in board["goals"].as_array().into_iter().flatten() {
                        let id = goal["id"].as_str().unwrap_or_default();
                        let phase = goal["phase"].as_str().unwrap_or_default();
                        let cycle = goal["cycle"].as_u64().unwrap_or_default();
                        if phase == "blocked" && blocked.insert(id.to_owned(), cycle) != Some(cycle)
                        {
                            let _ = tx.send(Update::GoalNotice(epoch, goals::summary(goal)));
                        }
                        let complete = matches!(phase, "done" | "sleeping");
                        let passed = if complete {
                            cycle
                        } else if let Some(passed) = goal["last_pass"]["cycle"].as_u64() {
                            passed
                        } else {
                            continue;
                        };
                        if previous.get(id).is_some_and(|seen| *seen >= passed) {
                            continue;
                        }
                        let notice = if complete {
                            goals::summary(goal)
                        } else {
                            let mut last = goal["last_pass"].clone();
                            last["id"] = goal["id"].clone();
                            last["text"] = goal["text"].clone();
                            last["phase"] = "done".into();
                            format!("Previous cycle {passed} · {}", goals::summary(&last))
                        };
                        let (shown, ack) = oneshot::channel();
                        let _ = tx.send(Update::GoalCompletion(epoch, notice, shown));
                        if ack.await.is_err() {
                            return;
                        }
                        previous.insert(id.to_owned(), passed);
                        changed = true;
                    }
                    if changed && let Ok(data) = serde_json::to_vec(&previous) {
                        let _ = store::publish(&seen, data);
                    }
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }));
    }
}
