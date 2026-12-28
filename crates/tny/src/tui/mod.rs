mod commands;
mod editor;
mod goals;
mod history;
mod light_table;
mod review;
mod screen;
mod terminal;

use crate::rex::State;
use crate::{
    agent::{self, Inputs, Notice, Notify, Prompt},
    assets::{Assets, FileIndex, Files},
    config::{Args, Config, Credentials},
    control,
    input::{Input, Key, Mode},
    provider::{self, Model},
};
use anyhow::Result;
use editor::{Catalog, Destination, Editor, Kind};
use history::Entry;
use screen::Screen;
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tny_kernel::journal::{Info, Media, Session};
use tny_ui::*;
use tokio::sync::{
    mpsc::{self, UnboundedSender},
    oneshot,
};

// Positions change when a peer closes. Asynchronous updates belong to one lifetime.
#[derive(Clone, Copy, PartialEq, Eq)]
struct WorkerId(u64);

struct Worker {
    key: WorkerId,
    cfg: Config,
    session: Option<Session>,
    id: String,
    title: String,
    status: String,
    waiting_since: Option<Instant>,
    editor: Editor,
    draft: Option<Editor>,
    media: Vec<Media>,
    attached: Option<String>,
    stop: Option<oneshot::Sender<()>>,
    confirm: Option<(String, oneshot::Sender<bool>)>,
    waiting: Inputs,
    // Account accepting steering for the running turn or its redirect.
    account: Option<Credentials>,
    unread: bool,
    failed: bool,
    backlog: VecDeque<Entry>,
    runs: light_table::Runs,
    streaming: Stream,
    reviews: review::Reviews,
    card_stats: Option<String>,
    voice: Option<oneshot::Sender<()>>,
    return_audio: Option<oneshot::Sender<String>>,
}

impl Worker {
    fn new(cfg: Config, session: Option<Session>, n: usize) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let key = WorkerId(NEXT.fetch_add(1, Ordering::Relaxed));
        let id = session
            .as_ref()
            .map_or_else(|| format!("job{}", key.0), |s| s.id().into());
        Self {
            key,
            cfg,
            reviews: review::Reviews::new(session.is_some()),
            session,
            id,
            title: format!("Agent {n}"),
            status: String::new(),
            waiting_since: None,
            editor: Editor::default(),
            draft: None,
            media: vec![],
            attached: None,
            stop: None,
            confirm: None,
            waiting: Inputs::default(),
            account: None,
            unread: false,
            failed: false,
            backlog: VecDeque::new(),
            runs: light_table::Runs::default(),
            streaming: Stream::default(),
            card_stats: None,
            voice: None,
            return_audio: None,
        }
    }
    fn sync_card(&mut self) {
        let change = self.streaming.card.take_change();
        self.draft
            .as_mut()
            .unwrap_or(&mut self.editor)
            .reconcile(change);
    }

    fn summary(&self) -> String {
        let status = if self.confirm.is_some() {
            "! approval"
        } else if self.busy() {
            "◌ working"
        } else if self.failed {
            "× stopped"
        } else if self.voice.is_some() {
            "◉ listening"
        } else if self.unread {
            "◆ finished"
        } else if !self.editor.text.is_empty() && self.draft.is_none() {
            "✎ draft"
        } else {
            "○ ready"
        };
        let mut line = format!("{status:<11}  {}", self.title);
        if let Some(waiting) = self.waiting() {
            line.push_str(&format!("  +{waiting}"));
        }
        line
    }

    fn waiting(&self) -> Option<String> {
        let (steering, queued) = self.waiting.lock().unwrap().counts();
        let labels = [(steering, "steering"), (queued, "queued")]
            .iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, label)| format!("{count} {label}"))
            .collect::<Vec<_>>();
        (!labels.is_empty()).then(|| labels.join(" · "))
    }

    fn busy(&self) -> bool {
        !self.status.is_empty()
    }

    fn can_spawn_draft(&self) -> bool {
        self.media.is_empty() && self.attached.is_none()
    }

    fn next_destination(&self) -> Option<Destination> {
        let e = &self.editor;
        if self.draft.is_some() || e.menu.kind != Kind::None || !e.plain_message() {
            return None;
        }
        match e.destination {
            Destination::Here if self.busy() => Some(Destination::Next),
            Destination::Here | Destination::Next if self.can_spawn_draft() => {
                Some(Destination::Parallel)
            }
            Destination::Here => None,
            _ => Some(Destination::Here),
        }
    }
    /// While a turn runs, a message steers it unless it asks to be queued or
    /// needs a turn of its own.
    fn wait(&mut self, prompt: Prompt, queue: bool) {
        let mut waiting = self.waiting.lock().unwrap();
        // During cancellation the first input starts the next turn, exactly
        // as if Finish had already arrived. Later steering must stay behind it.
        if self.stop.is_none() && waiting.counts() == (0, 0) {
            self.account = prompt.account();
            waiting.steer(prompt);
            return;
        }
        match &self.account {
            Some(turn) if !queue && prompt.joins(turn) => waiting.steer(prompt),
            _ => waiting.queue(prompt),
        }
    }
    fn stop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        // Detach the old turn before accepting steering for its replacement.
        self.account = None;
        self.waiting.lock().unwrap().clear();
        self.waiting = Inputs::default();
        self.confirm = None;
    }
}

enum Update {
    GoalsStopped(Result<()>),
    GoalReply(u64, Result<(String, bool)>),
    GoalNotice(u64, String),
    GoalCompletion(u64, String, oneshot::Sender<()>),
    Files(u64, Result<Files>),
    Models(u64, Result<Vec<Model>>),
    Worker(WorkerId, Event),
}

enum Event {
    Agent(Notice),
    Finish(Box<Session>, Option<String>),
    Shell(String, Result<tny_kernel::terminal::Output>),
    Pasted(Result<Media>),
    Voice(u64, crate::voice::Event),
}

struct App {
    supervisor: Option<tokio::sync::watch::Sender<bool>>,
    goal_requests: Option<tokio::task::JoinHandle<()>>,
    monitor: Option<tokio::task::JoinHandle<()>>,
    work: Vec<Worker>,
    active: usize,
    tx: UnboundedSender<Update>,
    screen: Screen,
    input: Input,
    mode: Option<Mode>,
    assets: Assets,
    files: FileIndex,
    file_epoch: u64,
    models: Vec<Model>,
    model_epoch: u64,
    loading: bool,
    error: Option<String>,
    sessions: Vec<Info>,
    alert: Option<String>,
    dirty: bool,
    exiting: bool,
    voice_epoch: u64,
    term: terminal::Features,
}

pub async fn start(cfg: Config, args: &Args) -> Result<()> {
    let session = if args.resume.is_some() || args.harness.is_some() || args.agent.is_some() {
        Some(control::open_with(
            &cfg,
            args.resume.as_deref(),
            args.harness.as_deref(),
        )?)
    } else {
        None
    };
    let assets = Assets::scan(&cfg);
    let mut worker = Worker::new(cfg, session, 1);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let input = Input::new()?;
    let mode = Mode::enter(true)?;
    let mut screen = Screen::default();
    screen.dims = screen::size();
    screen.fullscreen = args.fullscreen;
    if let Some(session) = &worker.session
        && session.turns() > 0
    {
        worker.title = worker.id.clone();
    }
    let mut app = App {
        supervisor: None,
        goal_requests: None,
        monitor: None,
        work: vec![worker],
        active: 0,
        tx,
        screen,
        input,
        mode: Some(mode),
        assets,
        files: FileIndex::Cold,
        file_epoch: 0,
        models: vec![],
        model_epoch: 0,
        loading: false,
        error: None,
        sessions: vec![],
        alert: None,
        dirty: true,
        exiting: false,
        voice_epoch: 0,
        term: terminal::Features::new(),
    };
    app.intro();
    app.reset_index();
    for path in &args.attach {
        app.attach(0, crate::media::read(app.cfg().wire, path, None)?)?;
    }
    app.resume_record();
    app.publish(0, State::Idle, "Ready");
    let mut tick = tokio::time::interval(Duration::from_millis(40));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut resize = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::window_change())?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut hangup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?;
    let mut streamed = false;
    let mut elapsed = None;
    loop {
        if app.exiting && app.supervisor.is_none() && app.work.iter().all(|a| !a.busy()) {
            break;
        }
        if app.dirty
            && (!app.input.queued()
                || app.screen.pending()
                || app.work[app.active].confirm.is_some())
        {
            app.draw()?;
            app.dirty = false;
        }
        tokio::select! {
            _=terminate.recv()=>app.quit(),
            _=hangup.recv()=>app.quit(),
            _=tokio::signal::ctrl_c()=>app.quit(),
            _=resize.recv()=>{
                app.screen.dims=screen::size();app.dirty=true;
            }
            _=tick.tick()=>{
                let seconds = app.work[app.active].waiting_since.map(|t| t.elapsed().as_secs());
                app.dirty |= !app.screen.reading() && (streamed || elapsed != seconds);
                elapsed = seconds;
                streamed = false;
            }
            Some(update)=rx.recv()=>{
                let draw=!matches!(&update,Update::Worker(_,Event::Agent(Notice::Text(_))));
                if let Err(e)=app.update(update).await{app.fail(e);}
                streamed |= !draw;
                app.dirty|=draw;
            }
            byte=app.input.byte(),if !app.exiting=>{
                if let Some(c)=byte {
                    // Only the composer distinguishes raw Ctrl-J (LF) from Enter (CR).
                    let key = match (c, app.input.decode(c).await?) {
                        (b'\n', _) | (_, Key::Ctrl('j')) => Key::Newline,
                        (_, key) => key,
                    };
                    if let Key::Cursor(row) = key {
                        app.screen.position(row);
                        continue;
                    }
                    if !matches!(key, Key::Alternate(_) | Key::Ignore | Key::Osc(_) | Key::Graphics
                        | Key::Palette | Key::Focus(_) | Key::Pointer(input::Pointer::Up, ..)) {
                        app.alert = None;
                    }
                    if let Err(e)=app.key(key).await{app.fail(e);}
                }else{app.quit();}
                app.dirty=true;
            }
        }
    }
    if let Some(pending) = app.goal_requests.take() {
        pending.await?;
    }
    for i in 0..app.work.len() {
        app.publish(i, State::Clear, "");
    }
    app.archive_card(app.active);
    app.term.clear_resume(&mut app.screen.controls);
    app.screen.suspend()?;
    Ok(())
}

impl App {
    fn quit(&mut self) {
        if let Some(stop) = &self.supervisor {
            let _ = stop.send(true);
        }
        for a in &mut self.work {
            a.stop();
            a.voice.take();
        }
        self.exiting = true;
    }
    fn position(&self, key: WorkerId) -> Option<usize> {
        self.work.iter().position(|worker| worker.key == key)
    }
    fn current(&mut self) -> &mut Worker {
        &mut self.work[self.active]
    }
    fn editor(&mut self) -> &mut Editor {
        &mut self.current().editor
    }
    fn cfg(&self) -> &Config {
        &self.work[self.active].cfg
    }
    fn fail(&mut self, e: anyhow::Error) {
        let reason = clean(&format!("{e:#}"));
        self.screen.print(format!(" {ROSE}tny: {reason}"));
    }
    fn reset_index(&mut self) {
        self.files = FileIndex::Cold;
        self.file_epoch += 1;
        self.monitor_goals();
        let cfg = self.cfg();
        let home = if cfg.remote.is_some() {
            cfg.remote_cwd.is_none()
        } else {
            cfg.cwd == cfg.home || cfg.home.canonicalize().as_ref().ok() == Some(&cfg.cwd)
        };
        if !home {
            self.scan();
        }
    }
    fn scan(&mut self) {
        self.files = FileIndex::Scanning;
        let epoch = self.file_epoch;
        let (tx, cfg) = (self.tx.clone(), self.cfg().clone());
        tokio::spawn(async move {
            let _ = tx.send(Update::Files(epoch, Files::scan(&cfg).await));
        });
    }
    fn lookup(&mut self) {
        self.model_epoch += 1;
        let epoch = self.model_epoch;
        self.loading = true;
        self.error = None;
        let (tx, cfg) = (self.tx.clone(), self.cfg().clone());
        tokio::spawn(async move {
            let _ = tx.send(Update::Models(epoch, provider::models(&cfg).await));
        });
    }
    fn refresh(&mut self) {
        let a = &self.work[self.active];
        let (kind, _) = a.editor.trigger();
        let prior = a.editor.menu.kind;
        if kind == Kind::File
            && (matches!(self.files, FileIndex::Cold)
                || prior != kind && matches!(self.files, FileIndex::Failed(_)))
        {
            self.scan();
        }
        if kind == Kind::Model && prior != kind {
            self.lookup();
        } else if prior == Kind::Model && kind != prior && self.loading {
            self.loading = false;
            self.model_epoch += 1;
        }
        if matches!(kind, Kind::Resume | Kind::Recall) && kind != prior {
            self.sessions = control::sessions(self.cfg()).unwrap_or_default();
        }
        let titles = if kind == Kind::Agent {
            self.work.iter().map(Worker::summary).collect()
        } else {
            vec![]
        };
        let a = &mut self.work[self.active];
        if !a.editor.plain_message() {
            a.editor.destination = Destination::Here;
        }
        a.editor.menu(Catalog {
            cfg: &a.cfg,
            assets: &self.assets,
            files: &self.files,
            models: if self.loading { &[] } else { &self.models },
            loading: self.loading,
            error: self.error.as_deref(),
            sessions: &self.sessions,
            agents: &titles,
        });
    }
    fn line(&mut self, i: usize, text: impl Into<String>) {
        self.entry(
            i,
            Entry {
                text: text.into(),
                ..Entry::default()
            },
        );
    }

    fn section(&mut self, i: usize, section: Section) {
        let (text, button) = section.header(self.screen.dims.0 - 1, false);
        self.entry(
            i,
            Entry {
                text,
                copies: vec![button],
                section: Some(section),
            },
        );
    }

    fn entry(&mut self, i: usize, entry: Entry) {
        if self.active == i {
            self.screen.entry(entry);
        } else {
            let a = &mut self.work[i];
            let mut bytes = a.backlog.iter().map(Entry::bytes).sum::<usize>() + entry.bytes();
            while a.backlog.len() >= 128 || bytes > 4 << 20 {
                let Some(old) = a.backlog.pop_front() else {
                    break;
                };
                bytes -= old.bytes();
            }
            a.backlog.push_back(entry);
            a.unread = true;
        }
    }

    fn archive_card(&mut self, i: usize) {
        let w = self.screen.dims.0;
        let worker = &mut self.work[i];
        worker.reviews = review::Reviews::default();
        let mut card = worker.streaming.take_card();
        if card.controls() == 0 {
            return;
        }
        card.action(Action::Close);
        let Layout {
            mut rows, copies, ..
        } = card.chat_copyable(w - 1, usize::MAX, 0);
        if let Some(stats) = worker.card_stats.take() {
            rows.extend(screen::stats(&stats, w));
        }
        self.entry(
            i,
            Entry {
                text: rows.join("\n"),
                copies,
                section: None,
            },
        );
    }

    fn start_job(&mut self, i: usize, prompt: Prompt) -> Result<()> {
        self.archive_card(i);
        let a = &mut self.work[i];
        let mut session = if let Some(s) = a.session.take() {
            s
        } else {
            control::open(&a.cfg, None)?
        };
        if session.turns() == 0 && !prompt.text.trim().is_empty() {
            a.title = clip(&prompt.text, 34);
        }
        a.id = session.id().into();
        let (cancel, rx) = oneshot::channel();
        a.stop = Some(cancel);
        a.account = prompt.account();
        a.failed = false;
        a.status = "Starting".into();
        a.streaming = Stream::with_copy();
        let key = a.key;
        let answer = a.return_audio.take();
        let mut prompt = prompt;
        if answer.is_none() {
            prompt.surface = agent::Surface::Terminal(self.screen.dims.0);
        }
        let cfg = a.cfg.clone();
        let waiting = a.waiting.clone();
        let tx = self.tx.clone();
        self.publish(i, State::Working, "Starting");
        self.resume_record();
        tokio::spawn(async move {
            let sender = tx.clone();
            let on: Notify = Arc::new(move |event| {
                let _ = sender.send(Update::Worker(key, Event::Agent(event)));
            });
            let report = agent::turn(&cfg, &mut session, prompt, &waiting, &on, async {
                let _ = rx.await;
            })
            .await;
            if let Some(tx) = answer {
                let _ = tx.send(report.error.clone().unwrap_or(report.output));
            }
            let _ = tx.send(Update::Worker(
                key,
                Event::Finish(Box::new(session), report.error),
            ));
        });
        Ok(())
    }

    fn report(&mut self, i: usize, notice: Notice) {
        if matches!(
            notice,
            Notice::Thinking | Notice::Running(_) | Notice::Confirm(..)
        ) {
            self.archive_card(i);
        }
        let a = &mut self.work[i];
        if matches!(
            notice,
            Notice::Text(_)
                | Notice::Message(_)
                | Notice::Running(_)
                | Notice::Confirm(..)
                | Notice::Stats(_)
        ) {
            a.waiting_since = None;
        }
        match notice {
            Notice::Text(s) => {
                if a.status != "Writing" {
                    a.status = "Writing".into();
                    self.publish(i, State::Working, "Writing");
                }
                self.work[i].streaming.push(&s);
            }
            Notice::Message(s) => {
                let w = self.screen.dims.0 - 1;
                let (rows, docs) = a.streaming.finish_marked(Some(&s), w);
                a.reviews.receive(&a.id, a.key, docs);
                a.sync_card();
                if !rows.is_empty() {
                    let copies = a.streaming.take_copies();
                    self.entry(
                        i,
                        Entry {
                            text: rows.join("\n"),
                            copies,
                            section: None,
                        },
                    );
                }
            }
            Notice::Image(image) => self.show_image(i, image),
            Notice::Info(s) => self.line(i, format!(" {AMBER}{}", clean(&s))),
            Notice::Thinking => {
                a.waiting_since = Some(Instant::now());
                a.status = "Thinking".into();
                self.publish(i, State::Working, "Thinking");
            }
            Notice::Reasoning(summary) => self.section(i, Section::reasoning(&summary)),
            Notice::Running(s) => {
                let line = clip(s.lines().next().unwrap_or(""), self.screen.dims.0 - 5);
                a.status = format!("Running {line}");
                self.publish(i, State::Working, "Running a command");
            }
            // The status keeps naming the parent's delegate command.
            Notice::Delegated(_) => {}
            Notice::Confirm(cmd, tx) => {
                let details = single(&cmd).len() + 11 >= self.screen.dims.0 || cmd.contains('\n');
                a.confirm = Some((cmd.clone(), tx));
                if details {
                    self.line(i, format!(" {AMBER}Review command{CLEAR}\n{}", clean(&cmd)));
                }
                self.publish(i, State::Permission, "Approve terminal command");
            }
            Notice::Receipt { command, ok, text } => {
                let section = Section::terminal(&command, &text, ok);
                if let Some((status, output)) = text.split_once('\n') {
                    a.runs.record(command, status, output, ok);
                }
                self.section(i, section)
            }
            Notice::Stats(u) => {
                // Retain visible partial text if the request was interrupted.
                if !a.streaming.is_empty() {
                    let (rows, _) = a.streaming.finish_marked(None, self.screen.dims.0 - 1);
                    a.sync_card();
                    if !rows.is_empty() {
                        let copies = a.streaming.take_copies();
                        self.entry(
                            i,
                            Entry {
                                text: rows.join("\n"),
                                copies,
                                section: None,
                            },
                        );
                    }
                }
                let label = u.line();
                if self.work[i].streaming.card.controls() > 0 {
                    self.work[i].card_stats = Some(label);
                } else {
                    self.line(i, screen::stats(&label, self.screen.dims.0).join("\n"));
                }
            }
        }
    }
}
impl App {
    /// Start the next turn with the oldest message that is still waiting.
    fn start_waiting(&mut self, i: usize) -> Result<()> {
        let next = self.work[i].waiting.lock().unwrap().start();
        next.map_or(Ok(()), |prompt| self.start_job(i, prompt))
    }

    fn deliver(&mut self, i: usize, event: Event) -> Result<()> {
        match event {
            Event::Agent(event) => self.report(i, event),
            Event::Finish(session, error) => {
                let a = &mut self.work[i];
                a.waiting_since = None;
                a.session = Some(*session);
                a.confirm = None;
                a.status.clear();
                a.stop = None;
                a.account = None;
                a.failed = error.is_some();
                if let Some(e) = error {
                    a.reviews = review::Reviews::default();
                    self.line(i, format!(" {ROSE}tny: {}", clean(&e)));
                    self.publish(i, State::Error, "Agent stopped");
                } else {
                    self.publish(i, State::Done, "Answer ready");
                }
                self.start_waiting(i)?;
            }
            Event::Shell(cmd, result) => {
                let a = &mut self.work[i];
                a.status.clear();
                a.stop = None;
                a.failed = !result.as_ref().is_ok_and(|o| o.ok);
                match result {
                    Ok(out) => {
                        let label = format!("shell exit {}", out.code);
                        a.runs
                            .record(cmd, &format!("exit: {}", out.code), &out.text, out.ok);
                        let text = clean(&out.text);
                        self.work[i].attached = Some(text.clone());
                        self.line(i, text.trim_end());
                        self.line(i, format!(" {SOFT}{label}"));
                    }
                    Err(e) => self.line(i, format!(" {ROSE}{}", clean(&e.to_string()))),
                }
                self.publish(i, State::Idle, "Ready");
                self.start_waiting(i)?;
            }
            Event::Pasted(media) => self.attach(i, media?)?,
            Event::Voice(epoch, event)
                if self.voice_epoch == epoch && self.work[i].voice.is_some() =>
            {
                self.speech(i, event)?
            }
            Event::Voice(..) => {}
        }
        Ok(())
    }

    async fn update(&mut self, update: Update) -> Result<()> {
        match update {
            Update::GoalsStopped(result) => {
                self.supervisor = None;
                result?;
                self.screen.print(" Goal supervisor stopped");
            }
            Update::GoalReply(epoch, result) if epoch == self.file_epoch => {
                let (text, queued) = result?;
                self.screen.print(format!(" {SKY}Goals{CLEAR}\n{text}"));
                if queued && self.supervisor.is_none() {
                    self.screen
                        .print(format!(" {SOFT}If no service is running, use /goals start"));
                }
            }
            Update::GoalNotice(epoch, notice) if epoch == self.file_epoch => {
                self.screen.print(format!(" {MINT}Goal  {CLEAR}{notice}"));
            }
            Update::GoalCompletion(epoch, notice, shown) if epoch == self.file_epoch => {
                self.screen.print(format!(" {MINT}Goal  {CLEAR}{notice}"));
                let _ = shown.send(());
            }
            Update::Worker(key, event) => {
                if let Some(i) = self.position(key) {
                    self.deliver(i, event)?;
                }
            }
            Update::Models(epoch, result) if epoch == self.model_epoch => {
                self.loading = false;
                match result {
                    Ok(models) => self.models = models,
                    Err(e) => {
                        self.error = Some(format!("models unavailable · {e}"));
                        self.models.clear();
                    }
                }
                self.arrived(Kind::Model).await?;
            }
            Update::Files(epoch, result) if epoch == self.file_epoch => {
                self.files = match result {
                    Ok(files) => FileIndex::Ready(files),
                    Err(e) => FileIndex::Failed(format!("{e}")),
                };
                self.arrived(Kind::File).await?;
            }
            _ => {}
        }
        Ok(())
    }

    async fn arrived(&mut self, kind: Kind) -> Result<()> {
        if self.editor().trigger().0 == kind {
            let queued = self.editor().queued.take();
            self.editor().menu.kind = kind;
            self.refresh();
            if let Some(run) = queued {
                self.accept(run).await?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    // The end of a stopped turn is too brief to hit reliably from a terminal.
    #[test]
    fn a_stopped_turn_takes_no_more_steering() {
        let options = "tny --provider local --base-url http://localhost/v1 --model test";
        let args = Args::parse_from(options.split(' '));
        let cfg = Config::new(&args, std::env::temp_dir().join("tny-no-home")).unwrap();
        let prompt = || Prompt::new(&cfg, "next".into(), vec![]);
        let mut worker = Worker::new(cfg.clone(), None, 1);
        let counts = |worker: &Worker| worker.waiting.lock().unwrap().counts();
        let stopped = worker.waiting.clone();
        worker.stop = Some(oneshot::channel().0);
        worker.account = prompt().account();
        worker.wait(prompt(), false);
        worker.wait(prompt(), true);
        assert_eq!(counts(&worker), (1, 1));
        worker.stop();
        assert_eq!(counts(&worker), (0, 0));
        let send = |text: &str| Prompt::new(&cfg, text.into(), vec![]);
        worker.wait(send("redirect"), false);
        worker.wait(send("first"), false);
        worker.wait(send("later"), true);
        assert!(stopped.lock().unwrap().join().is_none());
        let next = worker.waiting.lock().unwrap().start().unwrap();
        assert_eq!(next.text, "redirect");
        worker.stop = Some(oneshot::channel().0);
        worker.account = next.account();
        worker.wait(send("second"), false);
        let mut waiting = worker.waiting.lock().unwrap();
        assert_eq!(waiting.join().unwrap().text, "first");
        assert_eq!(waiting.join().unwrap().text, "second");
        assert!(waiting.join().is_none());
        assert_eq!(waiting.start().unwrap().text, "later");
    }
}
