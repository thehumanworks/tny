//! Workspace-scoped orchestration. Clients submit intent. Only a live supervisor
//! can claim a stage and publish its result, and never while holding the edit lock.
use crate::{journal, store};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::File,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

mod dispatch;
mod evaluation;
mod memory;
#[cfg(test)]
mod tests;
pub use memory::{Memory, Note};

pub const CANCELLED_DURING_EXECUTION: &str =
    "Cancelled during execution. Inspect the session for possible effects.";

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Queued,
    Planning,
    Ready,
    Working,
    Checking,
    Verifying,
    Blocked,
    Done,
    Sleeping,
    Cancelled,
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Plan,
    Planned,
    Work,
    More,
    Last,
    Verify,
    Pass,
    Repeat,
    Repair,
    Fail,
    Resume,
    Cancel,
}

impl Phase {
    pub fn next(self, action: Action) -> Result<Self> {
        use Action::*;
        use Phase::*;
        Ok(match (self, action) {
            (Queued | Sleeping, Plan) => Planning,
            (Planning, Planned) => Ready,
            (Ready, Work) => Working,
            (Working, More) => Ready,
            (Working, Last) => Checking,
            (Checking, Verify) => Verifying,
            (Verifying, Pass) => Done,
            (Verifying, Repeat) => Sleeping,
            (Verifying, Repair) => Ready,
            (Planning | Working | Verifying, Fail) => Blocked,
            (Blocked, Resume) => Queued,
            (Done | Cancelled, _) => bail!("goal already closed"),
            (_, Cancel) => Cancelled,
            _ => bail!("invalid goal transition {self:?} + {action:?}"),
        })
    }

    fn running(self) -> bool {
        matches!(self, Self::Planning | Self::Working | Self::Verifying)
    }

    fn runnable(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Ready | Self::Checking | Self::Sleeping
        )
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub task: String,
    #[serde(default)]
    pub deep: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
enum WorkResult {
    Complete { report: String },
    Blocked { question: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Pass,
    Repair,
    Blocked,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    verdict: Verdict,
    evidence: String,
    idea: Option<String>,
    memory: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Pins {
    pub model: Option<String>,
    pub effort: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
    #[serde(default)]
    pub passed: bool,
    pub session: String,
    pub stage: Phase,
    pub started: u64,
    pub finished: Option<u64>,
    pub report: String,
    pub metrics: Option<Metrics>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Metrics {
    pub model: String,
    pub effort: Option<String>,
    pub controller: String,
    pub changed: bool,
    pub elapsed_ms: u64,
    pub requests: u32,
    pub tokens: Option<u64>,
    pub cache_hit_percent: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Completion {
    cycle: u64,
    update: String,
    idea: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Goal {
    pub id: String,
    pub text: String,
    pub every: Option<u64>,
    pub pins: Pins,
    pub phase: Phase,
    pub due: u64,
    pub cycle: u64,
    pub plan: Vec<Step>,
    pub completed: usize,
    pub repairs: u8,
    pub update: String,
    pub idea: Option<String>,
    pub guidance: String,
    pub runs: Vec<Run>,
    #[serde(default)]
    last_pass: Option<Completion>,
}

fn check(text: &str, max: usize) -> Result<()> {
    ensure!(
        !text.trim().is_empty() && text.len() <= max,
        "expected 1 to {max} bytes of text"
    );
    Ok(())
}

impl Goal {
    fn claim(&mut self, now: u64) -> Result<()> {
        use Phase::*;
        let action = match self.phase {
            Queued | Sleeping => {
                if self.phase == Sleeping {
                    self.guidance.clear();
                    self.idea = None;
                }
                self.cycle += 1;
                self.plan.clear();
                self.completed = 0;
                self.repairs = 0;
                Action::Plan
            }
            Ready => Action::Work,
            Checking => Action::Verify,
            _ => bail!("goal is not runnable"),
        };
        self.phase = self.phase.next(action)?;
        self.runs.push(Run {
            passed: false,
            session: journal::id()?,
            stage: self.phase,
            started: now,
            finished: None,
            report: String::new(),
            metrics: None,
        });
        if self.runs.len() > 32 {
            self.runs.remove(0);
        }
        Ok(())
    }

    fn block(&mut self, now: u64, reason: &str) -> Result<()> {
        self.phase = self.phase.next(Action::Fail)?;
        self.update = reason[..reason.floor_char_boundary(4096)].into();
        let run = self.runs.last_mut().context("missing active run")?;
        run.finished = Some(now);
        run.report.clone_from(&self.update);
        Ok(())
    }

    fn accept(&mut self, now: u64, mut output: String, memory: &mut Memory) -> Result<()> {
        use Phase::*;
        check(&output, 32 * 1024)?;
        let action = match self.phase {
            Planning => {
                let plan: Plan = serde_json::from_str(&output).context("invalid plan")?;
                ensure!((1..=6).contains(&plan.steps.len()), "expected 1–6 steps");
                for step in &plan.steps {
                    check(&step.task, 2048)?;
                }
                self.plan = plan.steps;
                Action::Planned
            }
            Working => {
                match serde_json::from_str(&output).context("invalid worker result")? {
                    WorkResult::Complete { report } => {
                        check(&report, 32 * 1024)?;
                        output = report;
                    }
                    WorkResult::Blocked { question } => {
                        check(&question, 4096)?;
                        return self.block(now, &question);
                    }
                }
                self.completed += 1;
                if self.completed == self.plan.len() {
                    Action::Last
                } else {
                    Action::More
                }
            }
            Verifying => {
                let review: Review = serde_json::from_str(&output).context("invalid review")?;
                check(&review.evidence, 4096)?;
                if let Some(idea) = &review.idea {
                    check(idea, 1024)?;
                }
                self.update = review.evidence;
                self.idea = review.idea;
                match review.verdict {
                    Verdict::Pass => {
                        if let Some(value) = review.memory {
                            let suggestion = serde_json::from_value(value)
                                .map_err(anyhow::Error::from)
                                .and_then(|note| memory.propose(note, &self.id, now));
                            if suggestion.is_err() {
                                self.update.push_str("\nSkipped invalid memory suggestion.");
                            }
                        }
                        if let Some(interval) = self.every {
                            self.last_pass = Some(Completion {
                                cycle: self.cycle,
                                update: self.update.clone(),
                                idea: self.idea.clone(),
                            });
                            self.due = now.saturating_add(interval);
                            Action::Repeat
                        } else {
                            Action::Pass
                        }
                    }
                    Verdict::Repair if self.repairs < 2 => {
                        self.repairs += 1;
                        self.plan.push(Step {
                            task: self.update.clone(),
                            deep: true,
                        });
                        Action::Repair
                    }
                    Verdict::Blocked | Verdict::Repair => Action::Fail,
                }
            }
            _ => bail!("no claim"),
        };
        self.phase = self.phase.next(action)?;
        let run = self.runs.last_mut().context("missing active run")?;
        run.finished = Some(now);
        run.passed = matches!(self.phase, Done | Sleeping);
        run.report = if run.stage == Phase::Verifying {
            self.update.clone()
        } else {
            output
        };
        Ok(())
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Add {
        id: Option<String>,
        text: String,
        every: Option<u64>,
        #[serde(default)]
        pins: Pins,
    },
    List,
    Show {
        id: String,
    },
    Cancel {
        id: String,
    },
    Resume {
        id: String,
        guidance: String,
    },
    Memory,
    Keep {
        id: String,
    },
    Forget {
        id: String,
    },
    Eval,
}

#[derive(Default, Deserialize, Serialize)]
struct Board {
    // Survives abrupt process death, including a cancellation still in flight.
    #[serde(default)]
    executing: Option<String>,
    #[serde(default)]
    reconcile: Option<String>,
    revision: u64,
    goals: Vec<Goal>,
    memory: Memory,
    evaluation: evaluation::Evaluation,
}

impl Board {
    fn goal(&mut self, id: &str) -> Result<&mut Goal> {
        self.goals
            .iter_mut()
            .find(|g| g.id == id)
            .context("unknown goal")
    }

    fn candidate(&self, drain: Option<&HashSet<String>>) -> Option<&Goal> {
        if self.reconcile.is_some() || self.executing.is_some() {
            return None;
        }
        self.goals
            .iter()
            .filter(|g| g.phase.runnable() && drain.is_none_or(|ids| ids.contains(&g.id)))
            .min_by_key(|g| g.due)
    }

    fn claim_due(
        &mut self,
        drain: Option<&HashSet<String>>,
        now: u64,
    ) -> Result<Option<(Goal, Vec<Note>)>> {
        let Some(next) = self.candidate(drain).filter(|g| g.due <= now) else {
            return Ok(None);
        };
        let id = next.id.clone();
        let goal = self.goal(&id)?;
        goal.claim(now)?;
        let goal = goal.clone();
        self.executing = Some(id);
        let memories = self.memory.recall(&goal.text);
        Ok(Some((goal, memories)))
    }

    fn apply(&mut self, cmd: Command, now: u64) -> Result<Value> {
        use Command::*;
        match cmd {
            Add {
                id,
                text,
                every,
                pins,
            } => {
                check(&text, 16 * 1024)?;
                ensure!(
                    every.is_none_or(|n| (60..=31536000).contains(&n)),
                    "interval must be 60–31536000 seconds"
                );
                for value in [&pins.model, &pins.effort].into_iter().flatten() {
                    check(value, 256)?;
                    ensure!(!value.contains(char::is_whitespace), "invalid route");
                }
                let id = match id {
                    Some(id) => store::name(&id)?.to_owned(),
                    None => journal::id()?,
                };
                if let Ok(goal) = self.goal(&id) {
                    ensure!(
                        goal.text == text && goal.every == every && goal.pins == pins,
                        "goal id already used"
                    );
                    return Ok(json!(goal));
                }
                let goal = Goal {
                    id,
                    text,
                    every,
                    pins,
                    phase: Phase::Queued,
                    due: now,
                    cycle: 0,
                    plan: vec![],
                    completed: 0,
                    repairs: 0,
                    update: String::new(),
                    idea: None,
                    guidance: String::new(),
                    runs: vec![],
                    last_pass: None,
                };
                let result = json!(goal);
                self.goals.push(goal);
                Ok(result)
            }
            List => Ok(json!({
                "revision": self.revision,
                "reconcile": self.reconcile,
                "goals": self.goals.iter().rev().map(|g| json!({
                    "id":g.id,"text":g.text,"phase":g.phase,"due":g.due,"every":g.every,
                    "cycle":g.cycle,"completed":g.completed,"steps":g.plan.len(),
                    "update":g.update,"idea":g.idea,
                    "last_pass":g.last_pass,
                })).collect::<Vec<_>>()
            })),
            Show { id } => Ok(json!(self.goal(&id)?)),
            Cancel { id } => {
                if self.reconcile.as_ref() == Some(&id) {
                    self.reconcile = None;
                }
                let goal = self.goal(&id)?;
                if goal.phase.running() {
                    goal.block(now, CANCELLED_DURING_EXECUTION)?;
                }
                if goal.phase != Phase::Cancelled {
                    goal.phase = goal.phase.next(Action::Cancel)?;
                }
                Ok(json!(goal))
            }
            Resume { id, guidance } => {
                check(&guidance, 4096)?;
                if self.reconcile.as_ref() == Some(&id) {
                    self.reconcile = None;
                }
                let goal = self.goal(&id)?;
                goal.phase = goal.phase.next(Action::Resume)?;
                if !goal.guidance.is_empty() {
                    goal.guidance.push('\n');
                }
                goal.guidance.push_str(&guidance);
                ensure!(
                    goal.guidance.len() <= 16384,
                    "guidance full, start a new goal"
                );
                goal.due = now;
                Ok(json!(goal))
            }
            Memory => Ok(json!(self.memory)),
            Keep { id } => self.memory.keep(&id),
            Forget { id } => self.memory.forget(&id),
            Eval => Ok(json!(self.evaluation)),
        }
    }
}

#[derive(Clone)]
pub struct Ledger(PathBuf);

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

// Two atomic replacements can recycle the original inode within one clock
// tick. Pin the snapshot while a supervisor, job or terminal caches its stamp.
pub struct LedgerStamp {
    _snapshot: File,
    identity: (u64, u64, SystemTime),
}

impl PartialEq for LedgerStamp {
    fn eq(&self, other: &Self) -> bool {
        self.identity == other.identity
    }
}

impl Ledger {
    pub fn stamp(&self) -> Option<LedgerStamp> {
        use std::os::unix::fs::MetadataExt;
        let file = File::open(self.0.join("ledger.json")).ok()?;
        let meta = file.metadata().ok()?;
        Some(LedgerStamp {
            _snapshot: file,
            identity: (meta.dev(), meta.ino(), meta.modified().ok()?),
        })
    }

    /// One request per line. Keep parse and domain errors local to each request.
    pub fn exchange(&self, line: &[u8]) -> Value {
        self.exchange_with_permission(line, true)
    }

    pub fn exchange_with_permission(&self, line: &[u8], allow_execution: bool) -> Value {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Request {
            v: u8,
            command: Command,
        }
        let reply = (|| -> Result<Value> {
            ensure!(line.len() <= 65536, "request exceeds 64 KiB");
            let request: Request = serde_json::from_slice(line)?;
            ensure!(request.v == 1, "unsupported protocol version");
            ensure!(
                allow_execution
                    || !matches!(
                        request.command,
                        Command::Add { .. } | Command::Resume { .. }
                    ),
                "unattended goals require auto permission mode"
            );
            self.request(request.command)
        })();
        match reply {
            Ok(result) => json!({"v":1,"result":result}),
            Err(e) => json!({"v":1,"error":format!("{e:#}")}),
        }
    }

    pub fn new(workspace_dir: PathBuf) -> Self {
        Self(workspace_dir.join("goals-v1"))
    }

    fn read(&self) -> Result<Board> {
        let mut board: Board = match store::read(&self.0.join("ledger.json"))? {
            Some(data) => serde_json::from_str(&data)?,
            None => Board::default(),
        };
        board.memory.expire(now()?);
        Ok(board)
    }

    fn edit<T>(&self, f: impl FnOnce(&mut Board, u64) -> Result<T>) -> Result<T> {
        let lock = store::private(&self.0.join("edit.lock"))?;
        lock.lock()?;
        let mut board = self.read()?;
        let result = f(&mut board, now()?)?;
        board.revision += 1;
        store::publish(&self.0.join("ledger.json"), serde_json::to_vec(&board)?)?;
        Ok(result)
    }

    pub fn request(&self, cmd: Command) -> Result<Value> {
        match cmd {
            Command::List | Command::Show { .. } | Command::Memory | Command::Eval => {
                self.read()?.apply(cmd, now()?)
            }
            _ => self.edit(|board, now| board.apply(cmd, now)),
        }
    }

    pub fn interrupted_goal(&self, id: &str) -> Result<Option<Goal>> {
        let board = self.read()?;
        Ok(if board.reconcile.as_deref() == Some(id) {
            board.goals.into_iter().find(|goal| goal.id == id)
        } else {
            None
        })
    }

    /// The goal that still needs a session's journal. An open goal needs the
    /// runs since its last pass. A turn that has not settled, or was
    /// interrupted and not yet acknowledged, needs its latest run.
    pub fn holder(&self, session: &str) -> Result<Option<(String, Phase)>> {
        let board = self.read()?;
        let held = |g: &&Goal| {
            let unsettled = [&board.executing, &board.reconcile]
                .into_iter()
                .any(|id| id.as_ref() == Some(&g.id));
            let open = !matches!(g.phase, Phase::Done | Phase::Cancelled);
            unsettled && g.runs.last().is_some_and(|r| r.session == session)
                || open
                    && g.runs
                        .iter()
                        .rev()
                        .take_while(|r| !r.passed)
                        .any(|r| r.session == session)
        };
        Ok(board
            .goals
            .iter()
            .find(held)
            .map(|g| (g.id.clone(), g.phase)))
    }

    pub fn supervise(&self) -> Result<Supervisor> {
        let owner = store::private(&self.0.join("owner.lock"))?;
        owner
            .try_lock()
            .context("another goal supervisor is running")?;
        let snapshot = self.read()?;
        if snapshot.executing.is_some() || snapshot.goals.iter().any(|g| g.phase.running()) {
            self.edit(|board, now| {
                board.reconcile = board.executing.take();
                for goal in board.goals.iter_mut().filter(|g| g.phase.running()) {
                    board.reconcile = Some(goal.id.clone());
                    goal.block(now, "Supervisor interrupted. Inspect the session before resuming. Outcome unknown.")?;
                }
                Ok(())
            })?;
        }
        Ok(Supervisor {
            ledger: self.clone(),
            _owner: owner,
            idle: None,
            drain: None,
        })
    }
}

pub struct Supervisor {
    ledger: Ledger,
    _owner: File,
    idle: Option<Idle>,
    drain: Option<HashSet<String>>,
}

struct Idle {
    stamp: Option<LedgerStamp>,
    wake: Option<u64>,
}

pub struct Job<'a> {
    owner: &'a mut Supervisor,
    goal: Goal,
    memories: Vec<Note>,
    checked: Option<LedgerStamp>,
}

impl Supervisor {
    pub fn interrupted(&self) -> Result<Option<String>> {
        Ok(self.ledger.read()?.reconcile)
    }

    /// Limit this supervisor to one cycle of each goal currently due.
    pub fn drain_due(&mut self) -> Result<()> {
        let time = now()?;
        let snapshot = self.ledger.read()?;
        self.drain = Some(
            snapshot
                .goals
                .into_iter()
                .filter(|g| g.due <= time && g.phase.runnable())
                .map(|g| g.id)
                .collect(),
        );
        self.idle = None;
        Ok(())
    }

    pub fn claim(&mut self) -> Result<Option<Job<'_>>> {
        let time = now()?;
        let stamp = self.ledger.stamp();
        if let Some(idle) = &self.idle
            && idle.stamp == stamp
            && idle.wake.is_none_or(|due| due > time)
        {
            return Ok(None);
        }
        let board = self.ledger.read()?;
        let drain = self.drain.as_ref();
        let wake = board.candidate(drain).map(|g| g.due);
        if wake.is_none_or(|due| due > time) {
            self.idle = Some(Idle { stamp, wake });
            return Ok(None);
        }
        self.idle = None;
        // A client may cancel the first candidate before we acquire the edit
        // lock. Returning None here would end a one-shot run for every goal.
        let claim = self.ledger.edit(|board, now| board.claim_due(drain, now))?;
        Ok(claim.map(|(goal, memories)| Job {
            owner: self,
            goal,
            memories,
            checked: None,
        }))
    }
}

impl Job<'_> {
    pub fn goal(&self) -> &Goal {
        &self.goal
    }
    pub fn session(&self) -> &str {
        &self.goal.runs.last().unwrap().session
    }
    pub fn cancelled(&mut self) -> Result<bool> {
        // During long turns, only read the full ledger after another edit.
        let stamp = self.owner.ledger.stamp();
        if stamp.is_some() && stamp == self.checked {
            return Ok(false);
        }
        let cancelled = self.owner.ledger.read()?.goal(&self.goal.id)?.phase == Phase::Cancelled;
        if !cancelled {
            self.checked = stamp;
        }
        Ok(cancelled)
    }

    pub fn finish(self, result: Result<String>, metrics: Option<Metrics>) -> Result<Goal> {
        self.settle(result, metrics, false)
    }

    /// A command may still have effects after this turn, even if cancelled.
    pub fn unresolved(self, metrics: Option<Metrics>) -> Result<Goal> {
        let error =
            anyhow::anyhow!("Terminal outcome unknown. Inspect the session before resuming.");
        self.settle(Err(error), metrics, true)
    }

    fn settle(
        self,
        result: Result<String>,
        metrics: Option<Metrics>,
        unresolved: bool,
    ) -> Result<Goal> {
        let finished = self.owner.ledger.edit(|board, now| {
            if unresolved {
                board.reconcile = Some(self.goal.id.clone());
            }
            board.executing = None;
            let goal = board
                .goals
                .iter_mut()
                .find(|g| g.id == self.goal.id)
                .context("unknown goal")?;
            if goal.phase == Phase::Cancelled {
                return Ok(goal.clone());
            }
            let run = goal.runs.last_mut().context("missing run")?;
            ensure!(
                run.session == self.session() && goal.phase == self.goal.phase,
                "stale claim"
            );
            run.metrics = metrics;
            if let Err(error) = result.and_then(|text| goal.accept(now, text, &mut board.memory)) {
                goal.block(now, &format!("{error:#}"))?;
            } else if self.goal.phase == Phase::Verifying {
                board.evaluation.record(goal);
            }
            Ok(goal.clone())
        })?;
        if !matches!(finished.phase, Phase::Ready | Phase::Checking)
            && let Some(ids) = &mut self.owner.drain
        {
            ids.remove(&finished.id);
        }
        Ok(finished)
    }
}
