use super::{App, Destination, Event, Key, Kind, Update, Worker, editor::COMMANDS};
use crate::rex::State;
use crate::{
    agent::Prompt,
    assets::{self, Form},
    control, definitions,
    input::Mode,
    media,
    provider::efforts,
};
use anyhow::{Context, Result, bail, ensure};
use std::{path::Path, time::Duration};
use tny_kernel::journal;
use tny_ui::*;
use tokio::sync::oneshot;

fn sent_prompt(text: &str) -> String {
    let text = clean(text);
    let (first, rest) = text.split_once('\n').unwrap_or((&text, ""));
    let mut echo = format!("\n{MINT}▞{SKY}▚ {CLEAR}{BOLD}{first}{CLEAR}");
    for line in rest.lines() {
        echo.push_str("\n   ");
        echo.push_str(line);
    }
    echo
}

impl App {
    fn touch_card(&mut self, event: input::Pointer, x: usize, y: usize) {
        let a = &mut self.work[self.active];
        if !self.screen.reading()
            && a.confirm.is_none()
            && a.draft.is_none()
            && a.editor.form.is_none()
            && a.editor.menu.kind == Kind::None
            && let Some((hit, dragged)) = self.screen.pointer(a.key, event, x, y)
            && let Some(text) = a.streaming.card.touch(hit, x, dragged)
        {
            a.editor.reply(&text);
        }
    }

    pub(super) async fn key(&mut self, key: Key) -> Result<()> {
        match key {
            Key::Osc(s) => return self.osc(&s),
            Key::Palette => {
                self.screen.controls.push_str(palette::QUERY);
                return Ok(());
            }
            Key::Graphics => {
                self.term.graphics();
                return Ok(());
            }
            Key::Focus(focused) => {
                self.review_key(&key);
                self.term.focused = focused;
                if !focused {
                    self.screen.cancel_drag();
                }
                if focused && !self.current().busy() {
                    self.publish(self.active, State::Idle, "Ready");
                }
                return Ok(());
            }
            Key::Alternate(active) => {
                self.screen.alternate(active);
                return Ok(());
            }
            _ if self.screen.compare_key(&key) => return Ok(()),
            Key::Ctrl('l')
                if !self.screen.reading()
                    && self.current().confirm.is_none()
                    && self.current().reviews.active.is_none() =>
            {
                if let Some(table) = self.current().runs.open() {
                    self.screen.compare(table);
                } else {
                    self.alert = Some("Run the same command twice to compare its output".into());
                }
                return Ok(());
            }
            Key::Pointer(input::Pointer::Down, x, y) => {
                let a = &mut self.work[self.active];
                if let Some(text) = self.screen.frame_click(a.key, x, y) {
                    let message =
                        clipboard::copy(&text, std::io::stdout().lock()).unwrap_or("Copy failed");
                    self.screen.copied(message);
                    self.alert = Some(message.into());
                    return Ok(());
                }
                if a.reviews.active.is_none() {
                    self.touch_card(input::Pointer::Down, x, y);
                }
                return Ok(());
            }
            _ if self.current().reviews.active.is_some() => {
                self.review_key(&key);
                return Ok(());
            }
            // Repeated Enter from the same input burst must never submit
            // the composer before the person can review the staged text.
            Key::Enter | Key::Ctrl('g' | 'c') if self.current().reviews.returning => {
                return Ok(());
            }
            Key::Pointer(event, x, y) => {
                self.touch_card(event, x, y);
                return Ok(());
            }
            Key::PageDown | Key::PageUp if !self.screen.reading() => {
                let a = &mut self.work[self.active];
                if a.confirm.is_none()
                    && self
                        .screen
                        .page_card(a.key, &mut a.streaming.card, key == Key::PageDown)
                {
                    return Ok(());
                }
            }
            Key::Ignore | Key::Cursor(_) => return Ok(()),
            _ => {}
        }
        let tail = if !self.screen.reading()
            && matches!(key, Key::PageUp | Key::WheelUp)
            && let Some(mut tail) = self.stream_frame()
        {
            let card = &self.work[self.active].streaming.card;
            if card.controls() > 0 {
                tail.splice(0..0, card.render(self.screen.dims.0 - 1));
            }
            Some(tail)
        } else {
            None
        };
        if self
            .screen
            .navigation(&key, self.work[self.active].confirm.is_some(), tail)
            .await
        {
            return Ok(());
        }
        if self.current().streaming.card.focused() {
            if let Some(action) = key.card_action()
                && let Some(text) = self.current().streaming.card.action(action)
            {
                self.editor().reply(&text);
            }
            return Ok(());
        }
        // An Enter aimed at a vanished control must never submit the composer.
        if matches!(key, Key::Enter | Key::Escape)
            && self.current().confirm.is_none()
            && self.editor().menu.kind == Kind::None
            && self.editor().review.take().is_some()
        {
            if key == Key::Enter {
                self.alert = Some("Review draft · Enter to send".into());
            }
            return Ok(());
        }
        if self.current().draft.is_some() && matches!(key, Key::Escape | Key::Ctrl('c' | 'u')) {
            self.restore_draft();
            self.refresh();
            return Ok(());
        }
        if self.current().confirm.is_some() && self.current().draft.is_none() {
            match key {
                Key::Text(s) if matches!(s.as_str(), "y" | "Y" | "n" | "N") => {
                    let (_, tx) = self.current().confirm.take().unwrap();
                    let _ = tx.send(s.eq_ignore_ascii_case("y"));
                    self.publish(self.active, State::Working, "Continuing");
                    return Ok(());
                }
                Key::Enter | Key::Escape => {
                    self.current().confirm = None;
                    return Ok(());
                }
                Key::Ctrl('c' | 't' | 'n' | 'p') => {}
                _ => return Ok(()),
            }
        }
        match key {
            Key::Ctrl('d') if self.editor().text.is_empty() => self.quit(),
            Key::Ctrl('c') => {
                if !self.editor().text.is_empty() || self.editor().form.is_some() {
                    self.editor().cancel();
                    if self.editor().text.is_empty() {
                        self.current().streaming.card.reset_values();
                    }
                    self.refresh();
                } else if self.current().busy() {
                    self.current().stop();
                } else {
                    self.current().media.clear();
                    self.current().attached = None;
                }
            }
            Key::Ctrl('n' | 'p') => {
                let n = self.work.len();
                let i = (self.active + if key == Key::Ctrl('n') { 1 } else { n - 1 }) % n;
                self.switch(i)?;
            }
            Key::Ctrl('f') => self.fullscreen(),
            Key::Ctrl('g') => self.focus_card()?,
            Key::Ctrl('t') => self.shortcut("/agents"),
            Key::Ctrl('o') => self.shortcut("/model"),
            Key::Ctrl('e') => self.shortcut("/effort"),
            Key::Ctrl('v') => self.paste_image(),
            Key::Ctrl('r') => self.voice()?,
            Key::Paste(raw) => self.paste(self.active, &raw)?,
            Key::Enter | Key::Tab => self.accept(key == Key::Enter).await?,
            _ => {
                if self.editor().key(key) {
                    if self.editor().text.is_empty() {
                        self.current().streaming.card.reset_values();
                    }
                    self.refresh();
                }
            }
        }
        Ok(())
    }

    fn fullscreen(&mut self) {
        self.screen.fullscreen = !self.screen.fullscreen;
        self.resume_record();
    }

    fn shortcut(&mut self, name: &str) {
        let worker = self.current();
        if worker.draft.is_none() {
            worker.draft = Some(std::mem::take(&mut worker.editor));
        } else if worker.editor.text.trim_end() == name {
            self.restore_draft();
            self.refresh();
            return;
        }
        self.picker(name);
    }

    fn restore_draft(&mut self) {
        let worker = self.current();
        if let Some(editor) = worker.draft.take() {
            worker.editor = editor;
        }
    }

    fn picker(&mut self, name: &str) {
        self.editor().reset();
        self.editor().set(format!("{name} "));
        self.refresh();
    }
    fn focus_card(&mut self) -> Result<()> {
        let review = !self.current().busy() && !self.current().reviews.ready.is_empty();
        if !review && self.current().streaming.card.controls() == 0 {
            ensure!(self.replay_review(), "no interactive card in this answer");
            return Ok(());
        }
        self.restore_draft();
        ensure!(self.editor().form.is_none(), "finish the prompt first");
        self.editor().key(Key::Escape);
        if review {
            let forms = &mut self.current().reviews;
            forms.active = forms.ready.pop_front();
        } else {
            self.current().streaming.card.focus();
        }
        Ok(())
    }

    pub(super) async fn accept(&mut self, enter: bool) -> Result<()> {
        if !enter && let Some(destination) = self.current().next_destination() {
            self.editor().destination = destination;
            return Ok(());
        }
        let kind = self.editor().menu.kind;
        let choice = self.editor().menu.selected().map(String::from);
        if self.editor().menu.waiting
            && (!enter || kind == Kind::Model && self.editor().text.trim_end() == "/model")
        {
            self.editor().queued = Some(enter);
            return Ok(());
        }
        if let Some(value) = choice {
            match kind {
                Kind::File | Kind::Skill => {
                    let value = if kind == Kind::File && value.contains(char::is_whitespace) {
                        serde_json::to_string(&value)?
                    } else {
                        value
                    };
                    self.editor().replace_token(&format!("{value} "));
                    if !enter || self.editor().destination != Destination::Here {
                        return Ok(());
                    }
                }
                Kind::Command => {
                    if !COMMANDS.iter().any(|(name, _)| *name == value) {
                        let template = assets::prompt(self.cfg(), &value[1..])?;
                        let form = Form::new(self.editor().text.clone(), template);
                        self.editor().reset();
                        if !form.names.is_empty() {
                            self.editor().form = Some(form);
                            return Ok(());
                        }
                        self.editor().set(form.template);
                        self.editor().literal = true;
                        if !enter {
                            return Ok(());
                        }
                    } else if matches!(
                        value.as_str(),
                        "/model" | "/effort" | "/recall" | "/resume" | "/agents"
                    ) {
                        self.picker(&value);
                        return Ok(());
                    } else if matches!(
                        value.as_str(),
                        "/rename" | "/attach" | "/spawn" | "/queue" | "/send" | "/goal"
                    ) {
                        self.editor().set(format!("{value} "));
                        return Ok(());
                    } else {
                        self.editor().set(value);
                        if !enter {
                            return Ok(());
                        }
                    }
                }
                Kind::Resume | Kind::Recall if !enter => {
                    if kind == Kind::Resume {
                        self.editor().replace_token(&value);
                    } else {
                        self.recall(&value)?;
                    }
                    return Ok(());
                }
                Kind::Model | Kind::Effort | Kind::Resume | Kind::Recall | Kind::Agent => {
                    self.editor().replace_token(&value);
                    if !enter {
                        return Ok(());
                    }
                }
                _ => {}
            }
        } else if !enter || (kind != Kind::None && self.editor().destination != Destination::Here) {
            return Ok(());
        }
        let e = self.editor();
        let text = e.text.trim().to_owned();
        if let Some(mut form) = e.form.take() {
            form.values.push(text);
            e.reset();
            if form.values.len() == form.names.len() {
                e.set(form.fill());
                e.literal = true;
            } else {
                e.form = Some(form);
            }
            return Ok(());
        }
        let literal = e.literal;
        if literal
            && let Some(prefix) = e.pasted_goal.take()
            && (text == prefix
                || (prefix.starts_with("/goals resume ")
                    && text.starts_with(&format!("{prefix} "))))
        {
            e.literal = false;
            self.screen
                .print(" Press Enter again to run this goal command or Ctrl-C to discard");
            return Ok(());
        }
        if self.current().draft.is_some() {
            self.restore_draft();
            self.refresh();
            let (command, args) = text
                .split_once(char::is_whitespace)
                .context("select an option")?;
            ensure!(
                !literal && matches!(command, "/model" | "/effort" | "/agents"),
                "select an option"
            );
            return self.command(command, args.trim()).await;
        }
        if self.editor().destination == Destination::Parallel {
            ensure!(
                self.editor().plain_message() && self.current().can_spawn_draft(),
                "parallel needs plain text · esc reset"
            );
            self.spawn(&text)?;
            self.editor().remember();
            self.editor().reset();
            return Ok(());
        }
        self.editor().remember();
        if !literal && text.starts_with('/') {
            let (command, args) = text.split_once(char::is_whitespace).unwrap_or((&text, ""));
            if command != "/harness" && !COMMANDS.iter().any(|(key, _)| *key == command) {
                if self.editor().menu.kind == Kind::Command {
                    assets::prompt(self.cfg(), &command[1..])?;
                }
                bail!("unknown command {command}");
            }
            self.editor().reset();
            self.command(command, args.trim()).await?;
        } else if !literal && text.starts_with('!') {
            self.editor().reset();
            self.shell(&text[1..])?;
        } else {
            if text.is_empty() && self.current().media.is_empty() {
                return Ok(());
            }
            let queue = self.editor().destination == Destination::Next;
            self.send(text, queue)?;
        }
        Ok(())
    }

    fn spawn(&mut self, text: &str) -> Result<()> {
        let n = self.work.len();
        let worker = Worker::new(self.cfg().clone(), None, n + 1);
        let prompt = Prompt::new(&worker.cfg, text.into(), vec![]);
        self.work.push(worker);
        self.line(n, sent_prompt(text));
        if let Err(error) = self.start_job(n, prompt) {
            self.work.pop();
            return Err(error);
        }
        self.screen.print(format!(
            " {LILAC}◌ agent {}  {SOFT}{}  ·  ctrl-t",
            n + 1,
            single(text)
        ));
        Ok(())
    }

    fn send(&mut self, mut text: String, queue: bool) -> Result<()> {
        let i = self.active;
        self.archive_card(i);
        self.line(i, sent_prompt(&text));
        let a = self.current();
        a.editor.reset();
        if let Some(output) = a.attached.take() {
            text.push_str(&format!(
                "\n\n<tny-context>\nShell output\n{output}\n</tny-context>"
            ));
        }
        let prompt = Prompt::new(&a.cfg, text, std::mem::take(&mut a.media));
        if !a.busy() {
            return self.start_job(i, prompt);
        }
        a.wait(prompt, queue);
        Ok(())
    }

    fn shell(&mut self, cmd: &str) -> Result<()> {
        ensure!(!self.current().busy(), "agent is busy, use /spawn");
        let i = self.active;
        let (stop, rx) = oneshot::channel();
        let key = self.work[i].key;
        let workspace = self.cfg().workspace();
        let cmd = cmd.trim().to_owned();
        let tx = self.tx.clone();
        self.current().status = "Running shell".into();
        self.current().stop = Some(stop);
        self.line(i, format!(" {SKY}$ {}", clean(&cmd)));
        self.publish(i, State::Working, "Running shell");
        tokio::spawn(async move {
            let result = tokio::select! {
                _=rx=>Err(anyhow::anyhow!("interrupted")),
                output=workspace.run(&cmd,1<<20,Duration::from_secs(1800))=>output
            };
            let _ = tx.send(Update::Worker(key, Event::Shell(cmd, result)));
        });
        Ok(())
    }

    fn switch(&mut self, i: usize) -> Result<()> {
        ensure!(i < self.work.len(), "unknown agent");
        self.restore_draft();
        self.focus(i);
        Ok(())
    }

    fn close(&mut self) -> Result<()> {
        let i = self.active;
        ensure!(!self.work[i].busy(), "agent busy · /stop before closing");
        self.archive_card(i);
        if self.work.len() == 1 {
            self.replace_worker(None);
        } else {
            self.publish(i, State::Clear, "");
            self.work.remove(i);
            self.focus(i.saturating_sub(1));
        }
        self.alert = Some("Agent closed".into());
        Ok(())
    }

    fn focus(&mut self, i: usize) {
        self.active = i;
        let a = &mut self.work[i];
        self.screen
            .print(format!("\n {LILAC}◆  {}  {SOFT}{}", single(&a.title), a.id));
        a.unread = false;
        for row in a.backlog.drain(..) {
            self.screen.entry(row);
        }
        let state = if a.confirm.is_some() {
            State::Permission
        } else if a.busy() {
            State::Working
        } else {
            State::Idle
        };
        self.publish(i, state, "Focused");
        self.resume_record();
        self.refresh();
    }

    fn recall(&mut self, id: &str) -> Result<()> {
        let s = control::peer(self.cfg(), &self.work[self.active].id, "recall", id, "")?;
        self.editor().reset();
        self.editor()
            .set(format!("Quoted context from chat {id}\n{s}End of quote\n"));
        self.editor().literal = true;
        Ok(())
    }
}
impl App {
    fn label(&mut self) {
        self.screen.print(format!(
            " {SKY}model {}  ·  effort {}",
            single(&self.cfg().model),
            single(self.cfg().effort.as_deref().unwrap_or("default"))
        ));
    }

    fn replace_worker(&mut self, session: Option<journal::Session>) {
        let i = self.active;
        let cfg = self.cfg().clone();
        self.publish(i, State::Clear, "");
        self.archive_card(i);
        self.work[i] = Worker::new(cfg, session, i + 1);
        self.resume_record();
        self.publish(i, State::Idle, "Ready");
    }

    async fn change_workspace(&mut self, args: &str) -> Result<()> {
        ensure!(
            self.supervisor.is_none(),
            "use /goals stop before switching workspace"
        );
        ensure!(
            self.work.iter().all(|a| !a.busy()),
            "stop running jobs before switching"
        );
        ensure!(
            self.work.len() == 1,
            "switch workspace in a new Tiny window while peers are open"
        );
        let mut cfg = self.cfg().clone();
        let (host, path) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
        cfg.remote = (host != "off").then(|| host.to_owned());
        cfg.remote_cwd = (!path.is_empty()).then(|| path.trim().to_owned());
        cfg.workspace().validate()?;
        if cfg.remote.is_some() {
            let out = cfg
                .workspace()
                .run("pwd", 4096, Duration::from_secs(15))
                .await?;
            ensure!(out.ok, "failed to connect to remote");
        }
        self.current().cfg = cfg;
        self.replace_worker(None);
        self.reset_index();
        if let Some(host) = &self.cfg().remote {
            self.screen.print(format!(
                " remote {}  |  {}",
                single(host),
                single(self.cfg().remote_cwd.as_deref().unwrap_or("~"))
            ));
        } else {
            self.screen.print(format!(
                " local  |  {}",
                single(&self.cfg().workspace().label())
            ));
        }
        Ok(())
    }

    async fn command(&mut self, cmd: &str, args: &str) -> Result<()> {
        let i = self.active;
        match cmd {
            "/quit" => self.quit(),
            "/goal" | "/goals" => self.goals(cmd, args)?,
            "/fullscreen" => self.fullscreen(),
            "/help" => {
                self.screen.print(format!(
                    " {LILAC}Tiny  {SOFT}enter runs the selection · ctrl-j newline · tab fills it"
                ));
                for &(name, help) in COMMANDS {
                    self.screen.print(format!(" {SKY}{name:<11} {SOFT}{help}"));
                }
                self.screen
                    .print(" ! runs in your workspace and attaches output · /clear discards it");
                self.screen
                    .print(" ctrl-f fullscreen · pgup/pgdn scroll · end or esc back to live");
                self.screen
                    .print(" ctrl-l light table · compare repeated commands · space flips runs");
                self.screen.print(
                    " ctrl-t agents · ctrl-n/p switch · ctrl-g card · ctrl-v image · ctrl-r voice",
                );
            }
            "/status" => self.screen.print(format!(
                " {MINT}tny  |  {}  |  {}\n {SOFT}{}  ·  {}  ·  {}",
                single(&self.cfg().model),
                single(&self.cfg().status()?),
                self.cfg().provider,
                single(&self.cfg().workspace().label()),
                self.work[i].id
            )),
            "/model" | "/effort" | "/agents" | "/resume" | "/recall" if args.is_empty() => {
                self.picker(cmd)
            }
            "/model" => {
                ensure!(!args.contains(char::is_whitespace), "use one model id");
                self.current().cfg.model = args.into();
                self.current().cfg.pins.model = Some(args.into());
                if let Some(e) = &self.cfg().effort
                    && !efforts(self.cfg(), &self.models).contains(&e.as_str())
                {
                    self.current().cfg.effort = None;
                    self.current().cfg.pins.effort = None;
                }
                self.label();
                self.resume_record();
            }
            "/effort" => {
                ensure!(
                    efforts(self.cfg(), &self.models).contains(&args),
                    "choose a listed /effort level"
                );
                self.current().cfg.effort = (args != "default").then(|| args.to_string());
                self.current().cfg.pins.effort = Some(args.to_string());
                self.label();
                self.resume_record();
            }
            "/clear" => {
                self.current().media.clear();
                self.current().attached = None;
            }
            "/stop" => self.current().stop(),
            "/close" => self.close()?,
            "/agents" => self.switch(
                args.parse::<usize>()?
                    .checked_sub(1)
                    .context("agent numbers start at 1")?,
            )?,
            "/spawn" => self.spawn(args)?,
            "/queue" => {
                ensure!(
                    !args.is_empty() || !self.current().media.is_empty(),
                    "add a message to queue"
                );
                self.send(args.into(), true)?;
            }
            "/new" => {
                if self.current().busy() {
                    self.work
                        .push(Worker::new(self.cfg().clone(), None, self.work.len() + 1));
                    self.switch(self.work.len() - 1)?;
                } else {
                    self.replace_worker(None);
                    self.screen.print(format!(" {MINT}New conversation"));
                }
            }
            "/sessions" => {
                self.screen.print(" /sessions");
                let list = control::sessions(self.cfg())?;
                for a in &self.work {
                    if !a.cfg.ephemeral
                        && a.busy()
                        && a.id.len() == 16
                        && !list.iter().any(|s| s.id == a.id)
                    {
                        self.screen
                            .print(format!(" {}  |  {}", a.id, single(&a.title)));
                    }
                }
                for item in list {
                    self.screen
                        .print(format!(" {}  |  {}", item.id, single(&item.title)));
                }
            }
            "/resume" => {
                ensure!(
                    !self.current().busy(),
                    "agent busy · /new to work in parallel"
                );
                let info = if args == "last" {
                    let list = control::sessions(self.cfg())?;
                    if let Some(idx) = self.work.iter().rposition(|w| {
                        w.busy() && w.id.len() == 16 && !list.iter().any(|s| s.id == w.id)
                    }) {
                        return self.switch(idx);
                    }
                    list.into_iter().find(|s| s.goal.is_none())
                } else {
                    control::find(self.cfg(), args)?
                }
                .context("unknown session")?;
                if let Some(idx) = self.work.iter().position(|w| w.id == info.id) {
                    self.switch(idx)?;
                } else {
                    let session = control::open(self.cfg(), Some(&info.id))?;
                    self.replace_worker(Some(session));
                    self.current().title = info.title.clone();
                }
                self.screen.print(format!(
                    " {MINT}> /resume {}  {SOFT}{}",
                    info.id,
                    single(&info.title)
                ));
            }
            "/recall" => self.recall(args)?,
            "/rename" => {
                let s = self
                    .current()
                    .session
                    .as_mut()
                    .context("send a message first")?;
                s.rename(args)?;
                self.current().title = args.into();
                self.screen.print(format!(" {MINT}{}", single(args)));
            }
            "/remote" if args.is_empty() => {
                self.screen.print(format!(" {MINT}> /remote"));
                self.screen.print(format!(
                    " {SOFT}{}  ·  /remote USER@HOST[:PORT] [PATH]  ·  /remote off",
                    single(&self.cfg().workspace().label())
                ));
            }
            "/remote" => {
                if let Err(e) = self.change_workspace(args).await {
                    self.input.discard();
                    return Err(e.context("workspace unchanged"));
                }
            }
            "/inbox" | "/send" => {
                let (id, text) = args.split_once(' ').unwrap_or((args, ""));
                let answer = control::peer(self.cfg(), &self.work[i].id, &cmd[1..], id, text)?;
                self.screen.print(format!(" {SKY}{}", clean(&answer)));
            }
            "/attach" => {
                let path = Path::new(args.trim_matches(['\'', '"']));
                self.attach(i, media::read(self.cfg().wire, path, None)?)?;
            }
            "/view" => self.focus_card()?,
            "/voice" => self.voice()?,
            "/agent" | "/harness" if args == "list" => {
                self.screen.print(definitions::list(self.cfg())?)
            }
            "/agent" | "/harness" if args.starts_with("show ") => {
                let source = definitions::load(self.cfg(), args[5..].trim())?;
                self.screen.print(clean(&source));
            }
            "/agent" | "/harness" | "/rollback" => {
                ensure!(
                    !self.current().busy(),
                    "wait for the current turn before accessing the agent"
                );
                if cmd != "/rollback"
                    && matches!(
                        args.split_whitespace().next(),
                        Some("sync" | "define" | "extend")
                    )
                {
                    let words = shlex::split(args).context("invalid quoting")?;
                    self.screen
                        .print(clean(&definitions::edit(self.cfg(), &words, None)?));
                    return Ok(());
                }
                if cmd != "/rollback"
                    && (args.is_empty() || args == "show" || args.starts_with("save "))
                {
                    let source = match &self.work[i].session {
                        Some(s) => s.source().to_owned(),
                        None => control::initial(self.cfg(), None)?
                            .unwrap_or_else(|| tny_kernel::controller::DEFAULT.into()),
                    };
                    if args.starts_with("save ") {
                        let words = shlex::split(args).context("invalid quoting")?;
                        let result = definitions::edit(self.cfg(), &words, Some(&source))?;
                        self.screen.print(format!(" {MINT}✓ {}", clean(&result)));
                    } else {
                        self.screen.print(clean(&source));
                    }
                    return Ok(());
                }
                let source = if cmd == "/rollback" {
                    None
                } else if args == "reset" {
                    Some(tny_kernel::controller::DEFAULT.to_owned())
                } else if let Some(selector) = args.strip_prefix("load ") {
                    Some(definitions::load(self.cfg(), selector.trim())?)
                } else if cmd == "/harness" {
                    Some(std::fs::read_to_string(args)?)
                } else {
                    bail!(
                        "use /agent show [NAME], save NAME, define NAME TEXT, sync NAME, extend NAME TEXT, list, load NAME|FILE or reset"
                    );
                };
                if self.current().session.is_none() {
                    self.current().session = Some(control::open(self.cfg(), None)?);
                }
                let s = self.current().session.as_mut().unwrap();
                if let Some(source) = source {
                    s.install(&source)?;
                } else {
                    s.rollback()?;
                }
                self.screen.print(format!(" {MINT}✓ Controller installed"));
            }
            "/login" | "/logout" => {
                ensure!(
                    self.cfg().plan_eligible(),
                    "ChatGPT requires the official Responses API"
                );
                let auth = self.cfg().auth.clone();
                self.models.clear();
                self.error = None;
                self.model_epoch += 1;
                self.loading = false;
                if cmd == "/logout" {
                    auth.logout(args == "--forget").await?;
                    self.screen.print(" Signed out");
                    return Ok(());
                }
                self.publish(i, State::Auth, "Continue with ChatGPT");
                self.archive_card(i);
                self.screen.suspend()?;
                self.mode.take();
                let device = args.split_whitespace().any(|a| a == "--device");
                let browser = !args.split_whitespace().any(|a| a == "--no-browser");
                let name = args
                    .split_whitespace()
                    .find(|a| !matches!(*a, "--device" | "--no-browser"))
                    .unwrap_or("");
                let result = auth
                    .login(&mut self.input, name.into(), browser, device)
                    .await;
                self.mode = Some(Mode::enter(true)?);
                self.publish(i, State::Idle, "Ready");
                result?;
            }
            _ => bail!("unknown command"),
        }
        Ok(())
    }
    fn voice(&mut self) -> Result<()> {
        if let Some(index) = self.work.iter().position(|w| w.voice.is_some()) {
            self.work[index].voice.take();
            self.line(index, format!(" {SOFT}○ Voice off"));
            return Ok(());
        }
        let cfg = self.cfg().clone();
        self.voice_epoch += 1;
        let epoch = self.voice_epoch;
        let i = self.active;
        let tx = self.tx.clone();
        let key = self.work[i].key;
        self.work[i].voice = Some(crate::voice::start(cfg, false, move |e| {
            let _ = tx.send(Update::Worker(key, Event::Voice(epoch, e)));
        }));
        self.line(i, format!(" {LILAC}◌ Connecting voice…"));
        Ok(())
    }
}
impl App {
    pub(super) fn speech(&mut self, i: usize, e: crate::voice::Event) -> Result<()> {
        use crate::voice::Event;
        match e {
            Event::Ready => self.line(
                i,
                format!(
                    " {MINT}◉ Listening · {} · ctrl-r stop",
                    single(&self.work[i].cfg.voice_model)
                ),
            ),
            Event::Heard(text) => self.line(i, format!(" {MINT}› {}", clean(&text))),
            Event::Said(text) => self.line(i, format!(" {LILAC}‹ {}", clean(&text))),
            Event::Stats(u) => self.line(i, format!(" {SOFT}voice · {}", u.line())),
            Event::Closed(result) => {
                self.work[i].voice = None;
                match result {
                    Ok(()) => self.line(i, format!(" {SOFT}○ Voice off")),
                    Err(e) => self.line(i, format!(" {ROSE}voice · {}", clean(&format!("{e:#}")))),
                };
            }
            Event::Ask {
                question,
                audio,
                answer,
            } => {
                if self.work[i].busy() {
                    let _ = answer
                        .send("The agent is still working. Ask again when it is free.".into());
                    return Ok(());
                }
                let a = &mut self.work[i];
                let mut media = std::mem::take(&mut a.media);
                media.extend(audio);
                a.return_audio = Some(answer);
                self.line(i, format!(" {LILAC}↳ {}", clean(&question)));
                if let Err(e) = self.start_job(i, Prompt::new(&self.work[i].cfg, question, media)) {
                    self.work[i].return_audio.take();
                    return Err(e);
                }
            }
        }
        Ok(())
    }
}
