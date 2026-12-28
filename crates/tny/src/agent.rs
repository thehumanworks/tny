use crate::{
    config::{Config, Credentials},
    control::{self, ContextState},
    metrics::{Meter, Usage},
    provider::{Reply, Request, Uploads},
};
use anyhow::{Result, bail, ensure};
use futures_util::{StreamExt, stream::FuturesUnordered};
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tny_kernel::{
    controller::{self, Decision, Event},
    journal::{self, Call, Media, Message, Session},
    terminal::Output,
    waiting::Waiting,
};
use tokio::sync::oneshot;

pub enum Notice {
    Thinking,
    Reasoning(String),
    Text(String),
    Message(String),
    Running(String),
    /// A command started by a foreground delegate, while the parent's own still runs.
    Delegated(String),
    Receipt {
        command: String,
        ok: bool,
        text: String,
    },
    Image(crate::media::Preview),
    Info(String),
    Confirm(String, oneshot::Sender<bool>),
    Stats(Usage),
}

pub type Notify = Arc<dyn Fn(Notice) + Send + Sync>;
/// Messages sent during a turn, shared with the task that runs it.
pub type Inputs = Arc<Mutex<Waiting<Prompt>>>;

#[derive(Clone, Copy)]
pub enum Surface {
    Plain,
    Terminal(usize),
    Native,
}

pub struct Prompt {
    pub text: String,
    pub surface: Surface,
    media: Vec<Media>,
    auth: Result<Credentials>,
}

impl Prompt {
    pub fn new(cfg: &Config, text: String, media: Vec<Media>) -> Self {
        // Pin the registration before queueing work. Tokens can still refresh.
        Self {
            text,
            surface: Surface::Plain,
            media,
            auth: cfg.credentials(),
        }
    }
    pub fn account(&self) -> Option<Credentials> {
        self.auth.as_ref().ok().cloned()
    }
    /// Steering is sent under the turn's account. Audio and video depend on
    /// the endpoint or an upload and could fail work that is already underway.
    pub fn joins(&self, turn: &Credentials) -> bool {
        self.auth.as_ref().is_ok_and(|auth| auth == turn)
            && self.media.iter().all(|m| m.mime.starts_with("image/"))
    }
}

fn question(cfg: &Config, text: String, surface: Surface) -> Result<String> {
    // A native draft may contain agent-authored labels, including $skill names.
    let text = match surface {
        Surface::Native => text,
        _ => crate::assets::expand(cfg, text)?,
    };
    ensure!(text.len() <= 4 << 20, "prompt exceeds 4 MiB");
    Ok(text)
}

#[derive(Serialize)]
pub struct Report {
    pub session_id: Option<String>,
    provider: String,
    model: String,
    pub output: String,
    pub tool_calls: Vec<Value>,
    pub usage: Usage,
    pub error: Option<String>,
    #[serde(skip)]
    pub unresolved: bool,
    #[serde(skip)]
    pub steps: usize,
}

struct Runner<'a> {
    cfg: &'a Config,
    session: &'a mut Session,
    meter: Meter,
    notify: &'a Notify,
    waiting: &'a Inputs,
    uploads: Uploads,
    terminal: bool,
    tools: Vec<Value>,
    // A dropped batch may leave a remote command running even without a receipt.
    outstanding: usize,
    steps: usize,
    context: ContextState,
}

pub async fn turn(
    cfg: &Config,
    session: &mut Session,
    prompt: Prompt,
    waiting: &Inputs,
    notify: &Notify,
    stop: impl Future<Output = ()> + Send,
) -> Report {
    let context = ContextState::new(session, cfg);
    let mut runner = Runner {
        cfg,
        session,
        notify,
        waiting,
        meter: Meter::new(),
        uploads: Uploads::new(cfg),
        terminal: !matches!(prompt.surface, Surface::Native),
        context,
        tools: vec![],
        outstanding: 0,
        steps: 0,
    };
    let mut result = tokio::select! {
        biased;
        _=stop=>Err(anyhow::anyhow!("interrupted")),
        r=runner.run(prompt)=>r,
    };
    runner.context.mcp.close().await;
    if let Err(e) = runner.session.recover() {
        result = Err(e);
    }
    let usage = runner.meter.finish();
    let mut data = json!(usage);
    data["model"] = json!(cfg.model);
    data["last_input_tokens"] = json!(runner.context.last);
    if let Err(e) = runner.session.finish(data) {
        result = Err(e);
    }
    if let Err(e) = runner.uploads.release().await {
        notify(Notice::Info(format!("video cleanup failed: {e}")));
    }
    notify(Notice::Stats(usage.clone()));
    let error = result.as_ref().err().map(|e| format!("{e:#}"));
    Report {
        session_id: runner.session.saved().then(|| runner.session.id().into()),
        provider: cfg.provider.clone(),
        model: cfg.model.clone(),
        usage,
        output: result.unwrap_or_default(),
        error,
        tool_calls: runner.tools,
        unresolved: runner.outstanding != 0,
        steps: runner.steps,
    }
}

impl Runner<'_> {
    fn decision(
        &mut self,
        kind: &str,
        step: usize,
        text: &str,
        calls: &[Call],
        outputs: &[String],
    ) -> Result<Decision> {
        let commands = calls.iter().map(|c| c.command.as_str()).collect::<Vec<_>>();
        let results = outputs.iter().map(String::as_str).collect::<Vec<_>>();
        let event = Event {
            kind,
            step,
            model: &self.cfg.model,
            remote: self.cfg.remote.is_some(),
            text,
            commands: &commands,
            outputs: &results,
        };
        match controller::decide(self.session.source(), &event) {
            Ok(action) => Ok(action),
            Err(e) if self.session.source() != controller::DEFAULT => {
                (self.notify)(Notice::Info(format!(
                    "controller failed, restoring default: {e}"
                )));
                self.session.install(controller::DEFAULT)?;
                controller::decide(controller::DEFAULT, &event)
            }
            Err(e) => Err(e),
        }
    }

    fn record(&mut self, reply: Reply) -> Result<()> {
        self.session.message(Message::Assistant {
            text: reply.text,
            calls: reply.calls,
            replay: reply.replay,
        })
    }

    /// Record waiting steering just before a request that will carry it. Any
    /// earlier and the controller could end the turn without an answer.
    fn steer(&mut self) -> Result<()> {
        let mut added = false;
        loop {
            // Release the lock before reading a skill or writing the journal.
            let next = self.waiting.lock().unwrap().join();
            let Some(prompt) = next else { break };
            match question(self.cfg, prompt.text, prompt.surface) {
                Ok(text) => {
                    self.session.message(Message::User {
                        text,
                        media: prompt.media,
                    })?;
                    added = true;
                }
                Err(e) => (self.notify)(Notice::Info(format!("steering not sent: {e:#}"))),
            }
        }
        if added {
            (self.notify)(Notice::Info("steering added to this turn".into()));
        }
        Ok(())
    }

    async fn run(&mut self, prompt: Prompt) -> Result<String> {
        let cfg = self.cfg;
        let mut reply = Reply::default();
        let mut event_index = 0;
        let mut kind = "start";
        let mut outputs = Vec::new();
        let mut last_batch = 0;
        let question = question(cfg, prompt.text, prompt.surface)?;
        // A Lua controller can finish a turn entirely offline.
        let credentials = || prompt.auth.as_ref().map_err(|e| anyhow::anyhow!("{e:#}"));
        if self.session.source() == controller::DEFAULT {
            credentials()?;
        }
        self.session.message(Message::User {
            text: question.clone(),
            media: prompt.media,
        })?;
        let instructions = match &cfg.job_instructions {
            Some(inherited) => inherited.clone(),
            None => cfg.workspace().instructions().await?,
        };
        let place = cfg.workspace().label();
        let append = cfg.appends_instructions();
        let width = match prompt.surface {
            Surface::Terminal(n) => format!("Display width {n} columns. "),
            _ => String::new(),
        };
        let (ui, forms) = match prompt.surface {
            Surface::Plain => ("", ""),
            _ => (tny_ui::GUIDE, tny_ui::document::GUIDE),
        };
        // Goal sessions carry their unique ID in the stage prompt so identical
        // workspace instructions can share a prefix across independent turns.
        let session = if cfg.goal_worker {
            "goal"
        } else {
            self.session.id()
        };
        let session = format!("Session {session}");
        let (guide, delegates, goals) = match prompt.surface {
            Surface::Native => (
                "You are Tiny. Answer directly. This client denies all terminal commands.",
                "",
                "",
            ),
            _ => (
                control::GUIDE,
                crate::delegate::guide(cfg, self.session),
                crate::goals::guide(cfg, self.session),
            ),
        };
        let mcp = if matches!(prompt.surface, Surface::Native) {
            String::new()
        } else {
            crate::mcp_client::guide(cfg)
        };
        let policy = format!(
            "{guide}{delegates}{goals}{mcp}\nWorkspace: {place}\n{ui}\n{forms}\n{}",
            &instructions[..instructions.floor_char_boundary(32768)]
        );
        loop {
            tokio::task::yield_now().await;
            let text = if kind == "reply" {
                &reply.text
            } else {
                &question
            };
            let action = self.decision(kind, event_index, text, &reply.calls, &outputs)?;
            event_index += 1;
            // Finish the last allowed request, including its commands or final
            // answer. Only a new request or an independent Lua batch costs a step.
            let starts_step = match &action {
                Decision::Infer(_) => true,
                Decision::Run { .. } => reply.calls.is_empty(),
                Decision::Answer(_) => false,
            };
            if starts_step {
                if cfg.max_steps > 0 && self.steps == cfg.max_steps {
                    if kind == "reply" {
                        (self.notify)(Notice::Message(reply.text.clone()));
                        self.record(reply)?;
                    }
                    bail!("step limit reached");
                }
                self.steps += 1;
            }
            match action {
                Decision::Answer(answer) => {
                    reply.text = answer.clone();
                    self.record(reply)?;
                    (self.notify)(Notice::Message(answer.clone()));
                    if cfg.job_instructions.is_some()
                        && let Some(failed) = self.tools[last_batch..]
                            .iter()
                            .find(|tool| tool["status"] != "success")
                    {
                        bail!("command failed: {}\n{}", failed["output"], answer);
                    }
                    return Ok(answer);
                }
                Decision::Infer(extra) => {
                    if kind == "reply" {
                        (self.notify)(Notice::Message(reply.text.clone()));
                        self.record(reply)?;
                    }
                    (self.notify)(Notice::Thinking);
                    let auth = credentials()?;
                    if self.meter.requests() == 0
                        && let Some(Message::User { media, .. }) = self
                            .session
                            .messages()
                            .iter()
                            .rev()
                            .find(|m| matches!(m, Message::User { .. }))
                    {
                        self.uploads.prepare(cfg, auth, media).await?;
                    }
                    // A hosted video step answers only the message it came with.
                    if !self.uploads.hosted() {
                        self.steer()?;
                    }
                    let hint = self.context.hint(self.session, cfg);
                    // Keep the replayed input append-only. Resizes, budget updates and
                    // controller decisions apply only to the current inference.
                    let (prefix, mut system, hint) = if append && !self.uploads.hosted() {
                        (
                            Some(policy.as_str()),
                            format!("{session}\n{width}{hint}"),
                            "",
                        )
                    } else {
                        (None, format!("{policy}\n{session}\n{width}"), hint.as_str())
                    };
                    if !extra.is_empty() {
                        system.push('\n');
                        system.push_str(&extra);
                    }
                    let history = self.session.history();
                    let req = Request {
                        offer_terminal: self.terminal,
                        summaries: matches!(prompt.surface, Surface::Terminal(_)),
                        cfg,
                        auth,
                        thread_id: self.session.id(),
                        prefix,
                        system: &system,
                        hint,
                        history: &history,
                        uploads: &self.uploads,
                    };
                    reply = req
                        .send(&mut self.meter, |s| {
                            (self.notify)(Notice::Text(s.to_owned()))
                        })
                        .await?;
                    if !reply.summary.trim().is_empty() {
                        (self.notify)(Notice::Reasoning(std::mem::take(&mut reply.summary)));
                    }
                    self.context.last = reply.usage["input_tokens"]
                        .as_u64()
                        .or_else(|| reply.usage["prompt_tokens"].as_u64());
                    outputs.clear();
                    if reply.handoff {
                        self.uploads.release().await?;
                        (self.notify)(Notice::Info(
                            "Video inspected · continuing in workspace".into(),
                        ));
                        outputs.push(reply.text.clone());
                        reply.text = format!("Video observations for this task:\n{}", reply.text);
                        self.record(std::mem::take(&mut reply))?;
                        kind = "results";
                    } else {
                        kind = "reply";
                    }
                }
                Decision::Run { commands, parallel } => {
                    if !reply.text.is_empty() {
                        (self.notify)(Notice::Message(reply.text.clone()));
                    }
                    if reply.calls.is_empty() {
                        for command in &commands {
                            reply.calls.push(Call {
                                id: format!("lua_{}", journal::id()?),
                                command: command.clone(),
                            });
                        }
                    }
                    let calls = reply.calls.clone();
                    self.record(std::mem::take(&mut reply))?;
                    last_batch = self.tools.len();
                    outputs = self.batch(&calls, &commands, parallel).await?;
                    kind = "results";
                }
            }
        }
    }

    async fn approve(&self, command: &str) -> bool {
        // Also reject unsolicited calls and commands from a saved Lua controller.
        if !self.terminal {
            return false;
        }
        if !self.cfg.confirm {
            return true;
        }
        let (tx, rx) = oneshot::channel();
        (self.notify)(Notice::Confirm(command.into(), tx));
        let approved = rx.await.unwrap_or(false);
        // The CLI answers without a wait, even after Ctrl-C at the prompt.
        tokio::task::yield_now().await;
        approved
    }

    fn receive(&mut self, id: &str, command: &str, result: Output) -> Result<String> {
        if !result.unknown {
            self.outstanding -= 1;
        }
        let ok = result.ok;
        let status = if result.unknown {
            "unknown"
        } else if ok {
            "success"
        } else {
            "error"
        };
        // The journal can replace the middle of a long result with a blob
        // reference. The terminal disclosure still has the captured output.
        let display = format!("exit: {}\n{}", result.code, result.text);
        let text = format!(
            "exit: {}\n{}",
            result.code,
            self.session.preview(result.text)?
        );
        if result.unknown {
            self.session.interrupt(id, &text)?;
        } else {
            self.session.message(Message::Tool {
                id: id.into(),
                text: text.clone(),
                ok,
            })?;
        }
        (self.notify)(Notice::Receipt {
            command: command.to_owned(),
            ok,
            text: display,
        });
        self.tools.push(
            json!({"name":"terminal","call_id":id,"command":command,"status":status,"output":text}),
        );
        ensure!(
            !self.cfg.goal_worker || !result.unknown,
            "terminal outcome unknown, inspect the worker session before resuming"
        );
        Ok(text)
    }

    async fn batch(
        &mut self,
        calls: &[Call],
        commands: &[String],
        parallel: bool,
    ) -> Result<Vec<String>> {
        let workspace = self.cfg.workspace();
        let parallel = parallel && !commands.iter().any(|c| control::internal(c));
        let mut pending = FuturesUnordered::new();
        let mut results = vec![String::new(); calls.len()];
        for (i, (call, cmd)) in calls.iter().zip(commands).enumerate() {
            if !self.approve(cmd).await {
                self.session.interrupt(&call.id, "permission denied")?;
                self.tools.push(
                    json!({"name":"terminal","call_id":call.id,"command":cmd,"status":"denied"}),
                );
                results[i] = "permission denied".into();
                (self.notify)(Notice::Receipt {
                    command: cmd.clone(),
                    ok: false,
                    text: results[i].clone(),
                });
                continue;
            }
            let invocation = self.session.dispatch(&call.id, cmd)?;
            self.outstanding += 1;
            (self.notify)(Notice::Running(cmd.clone()));
            if parallel {
                let workspace = &workspace;
                pending.push(async move { (i, invocation.shell(workspace).await) });
                continue;
            }
            let result = if control::display(cmd) {
                let line = invocation.control(str::to_owned);
                match crate::media::display(&workspace, line).await {
                    Ok(preview) => {
                        (self.notify)(Notice::Image(preview));
                        Output {
                            text: "image ready".into(),
                            ok: true,
                            code: 0,
                            truncated: false,
                            unknown: false,
                        }
                    }
                    Err(e) => Output::failure(e),
                }
            } else if control::internal(cmd) {
                let line = invocation.control(str::to_owned);
                self.context
                    .execute(self.cfg, self.session, &line, calls.len(), self.notify)
                    .await
            } else {
                invocation.shell(&workspace).await
            };
            results[i] = self.receive(&call.id, cmd, result)?;
            // A built-in command never yields. Let the turn see a stop before
            // the next command starts.
            tokio::task::yield_now().await;
        }
        while let Some((i, result)) = pending.next().await {
            results[i] = self.receive(&calls[i].id, &commands[i], result)?;
        }
        Ok(results)
    }
}
