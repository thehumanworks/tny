use crate::{
    controller,
    effect::{Action, Phase},
    store,
};
use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub fn id() -> Result<String> {
    let mut bytes = [0; 8];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!("{:016x}", u64::from_le_bytes(bytes)))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Media {
    pub name: String,
    pub mime: String,
    pub data: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Call {
    pub id: String,
    pub command: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Message {
    User {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        media: Vec<Media>,
    },
    Assistant {
        text: String,
        calls: Vec<Call>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replay: Option<Value>,
    },
    Tool {
        id: String,
        text: String,
        ok: bool,
    },
}

impl Message {
    pub fn text(&self) -> &str {
        match self {
            Self::User { text, .. } | Self::Assistant { text, .. } | Self::Tool { text, .. } => {
                text
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Record {
    Message { message: Message },
    Dispatch { id: String, command: String },
    Interrupt { id: String, reason: String },
    Install { source: String },
    Import { messages: Vec<Message> },
    Finish { usage: Value },
    Focus { keep: Vec<usize>, note: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Info {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    pub id: String,
    pub workspace: String,
    pub title: String,
    pub updated: u64,
}

#[derive(Default)]
struct State {
    messages: Vec<Message>,
    pending: BTreeMap<String, Phase>,
    harness: Option<String>,
    previous: Option<String>,
    turns: usize,
    keep: Vec<usize>,
    note: Option<Message>,
    last: Value,
    transient: BTreeMap<String, String>,
}

impl State {
    fn check(&self, record: &Record) -> Result<Option<Phase>> {
        let (id, action) = match record {
            Record::Message {
                message: Message::Tool { id, .. },
            } => (id, Action::Receive),
            Record::Interrupt { id, .. } => (id, Action::Interrupt),
            Record::Dispatch { id, .. } => (id, Action::Dispatch),
            Record::Install { .. } | Record::Focus { .. } => return Ok(None),
            _ => {
                ensure!(self.pending.is_empty(), "terminal results still pending");
                if let Record::Message {
                    message: Message::Assistant { calls, .. },
                } = record
                {
                    for (i, c) in calls.iter().enumerate() {
                        ensure!(
                            !c.id.is_empty() && !calls[..i].iter().any(|p| p.id == c.id),
                            "invalid or duplicate call id"
                        );
                    }
                }
                return Ok(None);
            }
        };
        Ok(Some(
            self.pending
                .get(id)
                .context("unexpected terminal result")?
                .next(action)?,
        ))
    }

    fn apply(&mut self, record: Record, next: Option<Phase>) {
        match record {
            Record::Message { message } => {
                match &message {
                    Message::Assistant { calls, .. } => {
                        for call in calls {
                            self.pending.insert(call.id.clone(), Phase::Ready);
                        }
                    }
                    Message::Tool { id, .. } => {
                        self.pending.remove(id);
                    }
                    Message::User { .. } => self.turns += 1,
                }
                self.keep.push(self.messages.len());
                self.messages.push(message);
            }
            Record::Dispatch { id, .. } => {
                self.pending.insert(id, next.unwrap());
            }
            Record::Interrupt { id, reason } => {
                self.pending.remove(&id);
                let status = if next == Some(Phase::Unknown) {
                    "outcome unknown, inspect before retry"
                } else {
                    "not started"
                };
                self.keep.push(self.messages.len());
                self.messages.push(Message::Tool {
                    id,
                    ok: false,
                    text: format!("{reason} ({status})"),
                });
            }
            Record::Import { messages } => {
                self.keep
                    .extend(self.messages.len()..self.messages.len() + messages.len());
                self.messages.extend(messages);
            }
            Record::Install { source } => {
                self.previous = Some(
                    self.harness
                        .replace(source)
                        .unwrap_or_else(|| controller::DEFAULT.into()),
                );
            }
            Record::Finish { usage } => self.last = usage,
            Record::Focus { keep, note } => {
                self.keep = keep;
                self.note = (!note.is_empty()).then_some(Message::Assistant {
                    text: note,
                    calls: vec![],
                    replay: None,
                });
                self.last = Value::Null;
            }
        }
    }
}

/// A session's title, taken from its first prompt.
pub fn title(text: &str) -> String {
    text.lines().next().unwrap_or("").chars().take(80).collect()
}

/// A session of this workspace. Fails if its file cannot be read or holds
/// something else than metadata, whichever workspace that belongs to.
fn saved(dir: &Path, workspace: &str) -> Result<Option<Info>> {
    // Finder and other tools can leave plain files such as .DS_Store here.
    if dir.is_dir()
        && let Some(s) = store::read(&dir.join("session.json"))?
        && let info = serde_json::from_str::<Info>(&s)?
        && info.workspace == workspace
        && dir.ends_with(&info.id)
        && store::name(&info.id).is_ok()
    {
        return Ok(Some(info));
    }
    Ok(None)
}

pub fn list(root: &Path, workspace: &str) -> Result<Vec<Info>> {
    let (items, errors) = readable(root, workspace)?;
    // A file that holds something else is skipped.
    let error = errors.into_iter().find(|e| !e.is::<serde_json::Error>());
    error.map_or(Ok(items), Err)
}

/// The sessions that can be read, newest first, and why others could not be.
pub fn readable(root: &Path, workspace: &str) -> Result<(Vec<Info>, Vec<anyhow::Error>)> {
    let (mut items, mut errors) = (Vec::new(), Vec::new());
    let path = root.join("runs");
    if path.exists() {
        for entry in fs::read_dir(path)? {
            let path = entry?.path();
            match saved(&path, workspace) {
                // A session without a message has nothing to resume. `remove`
                // deletes the journal first.
                Ok(Some(info)) if info.updated > 0 && path.join("events.jsonl").is_file() => {
                    items.push(info);
                }
                Ok(_) => {}
                Err(e) => errors.push(e),
            }
        }
    }
    items.sort_by_key(|s| std::cmp::Reverse(s.updated));
    Ok((items, errors))
}

/// Whether a session's journal ends inside a turn, which is then still running
/// or was cut off. This takes no lock and changes nothing.
pub fn unfinished(root: &Path, id: &str) -> std::io::Result<bool> {
    let journal = fs::read(root.join("runs").join(id).join("events.jsonl"))?;
    // What follows the last newline is still being written. An installed
    // controller or a changed focus says nothing about the turn.
    let last = (journal.rsplit(|&b| b == b'\n').skip(1))
        .map(serde_json::from_slice)
        .find(|r| !matches!(r, Ok(Record::Install { .. } | Record::Focus { .. })));
    use Record::{Dispatch, Interrupt, Message};
    Ok(matches!(
        last.transpose()?,
        Some(Message { .. } | Dispatch { .. } | Interrupt { .. })
    ))
}

pub fn transcript(root: &Path, id: &str) -> Result<String> {
    let file = File::open(
        root.join("runs")
            .join(store::name(id)?)
            .join("events.jsonl"),
    )?;
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    let mut recent = String::new();
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 || buf.last() != Some(&b'\n') {
            break;
        }
        if let Record::Message { message } = serde_json::from_slice::<Record>(&buf)? {
            let role = match message {
                Message::User { .. } => "User",
                Message::Assistant { .. } => "Assistant",
                _ => continue,
            };
            let text = message
                .text()
                .split("\n\n<tny-context>")
                .next()
                .unwrap_or_default();
            if !text.is_empty() {
                recent.push_str(&format!("{role} · {text}\n"));
                if recent.len() > 16000 {
                    recent.drain(..recent.ceil_char_boundary(recent.len() - 16000));
                }
            }
        }
    }
    Ok(recent)
}

const UNKNOWN: &str = "unknown session for this workspace";

fn open_journal(path: &Path, create: bool) -> Result<File> {
    if create {
        return store::private(path);
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .context(UNKNOWN)
}

// The journal is also the writer lock. A descriptor opened just before `remove`
// unlinked it can still be locked afterwards, so the file must still have a name.
fn claim(file: &File) -> Result<()> {
    file.try_lock()
        .context("session busy in another agent, close it first")?;
    ensure!(file.metadata()?.nlink() > 0, UNKNOWN);
    Ok(())
}

/// The unfinished metadata beside an empty journal, if there is nothing else.
/// The session then stopped while it was being created and holds nothing.
fn unstarted(dir: &Path) -> Result<Option<Vec<PathBuf>>> {
    let mut staged = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_string_lossy().starts_with(".stage-") {
            staged.push(entry.path());
        } else if name != "events.jsonl" || entry.metadata()?.len() > 0 {
            return Ok(None);
        }
    }
    Ok(Some(staged))
}

/// Delete a saved session of this workspace, named by its whole id. Running it
/// again finishes a deletion that was interrupted.
pub fn remove(root: &Path, workspace: &str, id: &str) -> Result<()> {
    let dir = root.join("runs").join(store::name(id).context(UNKNOWN)?);
    let path = dir.join("events.jsonl");
    // A file that holds something else names no session.
    let info =
        saved(&dir, workspace).or_else(|e| e.downcast::<serde_json::Error>().map(|_| None))?;
    if info.is_none() {
        // Look before locking, because this can be a session of another
        // workspace, and again after it, because this one can just be starting.
        // The journal goes last, so a new one never loses its metadata.
        if let Ok(file) = open_journal(&path, false)
            && unstarted(&dir)?.is_some()
        {
            claim(&file)?;
            if let Some(staged) = unstarted(&dir)? {
                for file in staged {
                    fs::remove_file(file)?;
                }
                fs::remove_file(path)?;
            }
        }
        // All that can be left after the metadata is the empty directory, and
        // this deletes nothing else.
        use std::io::ErrorKind::{DirectoryNotEmpty, NotADirectory, NotFound};
        return fs::remove_dir(&dir).map_err(|e| match e.kind() {
            NotFound | NotADirectory | DirectoryNotEmpty => anyhow!(UNKNOWN),
            _ => anyhow!(e).context(format!("could not delete {}", dir.display())),
        });
    }
    // Listing and resume need the journal, so it goes first. The metadata names
    // the workspace, so it goes last.
    if path.try_exists()? {
        let file = open_journal(&path, false)?;
        claim(&file)?;
        fs::remove_file(path)?;
        File::open(&dir)?.sync_all()?;
    }
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
        } else if entry.file_name() != "session.json" {
            fs::remove_file(entry.path())?;
        }
    }
    fs::remove_dir_all(dir)?;
    Ok(())
}

// A dispatch is single-use. Only a successful durable journal append can mint it.
pub struct Dispatch(String);
impl Dispatch {
    pub async fn shell(self, workspace: &crate::terminal::Workspace) -> crate::terminal::Output {
        self.shell_with_limits(workspace, 1 << 20, std::time::Duration::from_secs(1800))
            .await
            .unwrap_or_else(crate::terminal::Output::failure)
    }
    pub async fn shell_with_limits(
        self,
        workspace: &crate::terminal::Workspace,
        limit: usize,
        timeout: std::time::Duration,
    ) -> Result<crate::terminal::Output> {
        workspace.run(&self.0, limit, timeout).await
    }
    pub fn control<T>(self, f: impl FnOnce(&str) -> T) -> T {
        f(&self.0)
    }
}

pub struct Session {
    info: Info,
    dir: PathBuf,
    file: Option<File>,
    state: State,
    poisoned: bool,
}

impl Drop for Session {
    fn drop(&mut self) {
        // A concurrent fork may briefly share the descriptor before exec.
        if let Some(file) = &self.file {
            let _ = file.unlock();
        }
    }
}

impl Session {
    pub fn open(root: &Path, workspace: &str, id: &str, ephemeral: bool) -> Result<Self> {
        Self::load(root, workspace, id, ephemeral, true)
    }

    /// Open a saved session without creating it, so one removed since it was
    /// listed does not come back empty.
    pub fn resume(root: &Path, workspace: &str, id: &str) -> Result<Self> {
        Self::load(root, workspace, id, false, false)
    }

    fn load(root: &Path, workspace: &str, id: &str, ephemeral: bool, create: bool) -> Result<Self> {
        let dir = root.join("runs").join(store::name(id)?);
        let mut state = State::default();
        let mut info = Info {
            goal: None,
            id: id.into(),
            workspace: workspace.into(),
            title: String::new(),
            updated: 0,
        };
        let file = if ephemeral {
            None
        } else {
            let path = dir.join("events.jsonl");
            let mut file = open_journal(&path, create)?;
            claim(&file)?;
            if let Some(s) = store::read(&dir.join("session.json"))? {
                info = serde_json::from_str(&s)?;
                ensure!(
                    info.id == id && info.workspace == workspace,
                    "session belongs to another workspace"
                );
            } else {
                ensure!(create, UNKNOWN);
                ensure!(file.metadata()?.len() == 0, "session metadata missing");
                store::publish(&dir.join("session.json"), serde_json::to_vec(&info)?)?;
            }
            let mut reader = BufReader::new(&mut file);
            let mut bytes = Vec::new();
            let mut valid = 0;
            while reader.read_until(b'\n', &mut bytes)? != 0 {
                if bytes.last() != Some(&b'\n') {
                    reader.get_mut().set_len(valid)?;
                    break;
                }
                let record = serde_json::from_slice(&bytes).context("invalid session journal")?;
                let next = state.check(&record)?;
                state.apply(record, next);
                valid += bytes.len() as u64;
                bytes.clear();
            }
            file.seek(std::io::SeekFrom::End(0))?;
            Some(file)
        };
        let mut session = Self {
            info,
            dir,
            state,
            file,
            poisoned: false,
        };
        session.recover()?;
        Ok(session)
    }

    fn append(&mut self, record: Record) -> Result<()> {
        ensure!(!self.poisoned, "journal write failed, reopen session");
        let next = self.state.check(&record)?;
        if let Some(file) = &mut self.file {
            self.poisoned = true;
            let mut bytes = serde_json::to_vec(&record)?;
            bytes.push(b'\n');
            file.write_all(&bytes)?;
            file.sync_data()?;
            self.poisoned = false;
        }
        self.state.apply(record, next);
        Ok(())
    }

    pub fn preview(&mut self, text: String) -> Result<String> {
        if text.len() <= 8192 {
            return Ok(text);
        }
        let key = id()?;
        let preview = format!(
            "{}\n… {} bytes …\n{}\ntny context read @{key}",
            &text[..text.floor_char_boundary(4032)],
            text.len(),
            &text[text.ceil_char_boundary(text.len() - 4032)..]
        );
        if self.saved() {
            store::publish(&self.dir.join("blobs").join(key), text)?;
        } else {
            self.state.transient.insert(key, text);
        }
        Ok(preview)
    }
    pub fn blob(&self, key: &str) -> Result<String> {
        let key = store::name(key)?;
        let s = if self.saved() {
            store::read(&self.dir.join("blobs").join(key))?
        } else {
            self.state.transient.get(key).cloned()
        };
        s.context("unknown output")
    }
    pub fn saved(&self) -> bool {
        self.file.is_some()
    }
    pub fn is_goal(&self) -> bool {
        self.info.goal.is_some()
    }
    pub fn id(&self) -> &str {
        &self.info.id
    }
    pub fn messages(&self) -> &[Message] {
        &self.state.messages
    }
    pub fn rename(&mut self, title: &str) -> Result<()> {
        ensure!(!title.trim().is_empty(), "missing session title");
        self.info.title = title.chars().take(80).collect();
        if self.file.is_some() {
            store::publish(
                &self.dir.join("session.json"),
                serde_json::to_vec(&self.info)?,
            )?;
        }
        Ok(())
    }
    pub fn assign(&mut self, goal: &str, title: &str) -> Result<()> {
        ensure!(self.state.turns == 0, "expected a new worker session");
        self.info.goal = Some(goal.to_owned());
        self.rename(title)
    }
    pub fn turns(&self) -> usize {
        self.state.turns
    }
    pub fn message(&mut self, message: Message) -> Result<()> {
        if let Message::User { text, .. } = &message {
            if self.info.title.is_empty() {
                self.info.title = title(text);
            }
            self.info.updated = SystemTime::now().duration_since(UNIX_EPOCH)?.as_micros() as u64;
            if self.file.is_some() {
                store::publish(
                    &self.dir.join("session.json"),
                    serde_json::to_vec(&self.info)?,
                )?;
            }
        }
        self.append(Record::Message { message })
    }

    pub fn dispatch(&mut self, id: &str, command: &str) -> Result<Dispatch> {
        self.append(Record::Dispatch {
            id: id.into(),
            command: command.into(),
        })?;
        Ok(Dispatch(command.into()))
    }
    pub fn interrupt(&mut self, id: &str, reason: &str) -> Result<()> {
        self.append(Record::Interrupt {
            id: id.into(),
            reason: reason.into(),
        })
    }
    pub fn finish(&mut self, usage: Value) -> Result<()> {
        self.append(Record::Finish { usage })
    }
    pub fn recover(&mut self) -> Result<()> {
        while let Some((id, _)) = self.state.pending.first_key_value() {
            self.interrupt(&id.clone(), "interrupted")?;
        }
        Ok(())
    }
    pub fn last(&self) -> &Value {
        &self.state.last
    }
    pub fn active(&self, i: usize) -> bool {
        self.state.keep.binary_search(&i).is_ok()
    }
    pub fn history(&self) -> Vec<&Message> {
        self.state
            .note
            .iter()
            .chain(
                self.state
                    .keep
                    .iter()
                    .filter_map(|&i| self.state.messages.get(i)),
            )
            .collect()
    }
    pub fn select(&self, indexes: &[usize]) -> Result<Vec<usize>> {
        let mut keep = vec![];
        for &idx in indexes {
            ensure!(idx < self.messages().len(), "unknown message {idx}");
            let mut from = idx;
            while from > 0 && matches!(self.messages()[from], Message::Tool { .. }) {
                from -= 1;
            }
            let n = match &self.messages()[from] {
                Message::Assistant { calls, .. } => calls.len(),
                _ => 0,
            };
            ensure!(
                from + n < self.messages().len(),
                "terminal batch is incomplete"
            );
            keep.extend(from..=from + n);
        }
        keep.sort_unstable();
        keep.dedup();
        Ok(keep)
    }
    pub fn focus(&mut self, note: String, indexes: &[usize]) -> Result<()> {
        let mut keep = self.select(indexes)?;
        if !self.state.pending.is_empty() {
            let i = self
                .messages()
                .iter()
                .rposition(|m| matches!(m, Message::Assistant { .. }))
                .context("missing terminal batch")?;
            keep.extend(i..self.messages().len());
        }
        self.append(Record::Focus { note, keep })
    }
    pub fn fork(&self, root: &Path, note: String, indexes: &[usize]) -> Result<String> {
        ensure!(self.file.is_some(), "fork requires a saved session");
        let keep = self.select(indexes)?;
        let id = id()?;
        let mut child = Session::open(root, &self.info.workspace, &id, false)?;
        child.info.goal.clone_from(&self.info.goal);
        child.message(Message::User {
            text: note,
            media: vec![],
        })?;
        let messages = keep
            .into_iter()
            .map(|i| self.messages()[i].clone())
            .collect();
        child.append(Record::Import { messages })?;
        if let Some(source) = &self.state.harness {
            child.install(source)?;
        }
        Ok(id)
    }
    pub fn source(&self) -> &str {
        self.state.harness.as_deref().unwrap_or(controller::DEFAULT)
    }
    pub fn install(&mut self, source: &str) -> Result<()> {
        controller::validate(source)?;
        self.append(Record::Install {
            source: source.into(),
        })
    }
    pub fn rollback(&mut self) -> Result<()> {
        let previous = self.state.previous.clone().context("no earlier agent")?;
        self.install(&previous)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_the_start_of_the_first_line() {
        assert_eq!(title(""), "");
        assert_eq!(title("fix it\r\nand this"), "fix it");
        assert_eq!(title(&"é".repeat(90)), "é".repeat(80));
    }

    #[test]
    fn state_comes_from_the_last_complete_line() -> Result<()> {
        let root = std::env::temp_dir().join(format!("tny-test-{}", id()?));
        let path = root.join("runs/s/events.jsonl");
        fs::create_dir_all(path.parent().unwrap())?;
        let line = |record: Record| serde_json::to_string(&record).unwrap() + "\n";
        let finish = line(Record::Finish { usage: Value::Null });
        let message = |text: String| {
            line(Record::Message {
                message: Message::User {
                    text,
                    media: vec![],
                },
            })
        };
        let long = message("x".repeat(20_000));
        let dispatch = line(Record::Dispatch {
            id: "a".into(),
            command: "pwd".into(),
        });
        let interrupt = line(Record::Interrupt {
            id: "a".into(),
            reason: "interrupted".into(),
        });
        let install = line(Record::Install { source: "".into() });
        let focus = line(Record::Focus {
            keep: vec![],
            note: String::new(),
        });
        let torn = "{\"event\":\"fin";
        for (text, expected) in [
            (String::new(), false),
            (torn.into(), false),
            (finish.clone(), false),
            (format!("{finish}{torn}"), false),
            (format!("{finish}{dispatch}"), true),
            (format!("{dispatch}{finish}"), false),
            (format!("{finish}{interrupt}"), true),
            (format!("{finish}{dispatch}{install}{focus}"), true),
            (format!("{dispatch}{finish}{install}{focus}"), false),
            (install.clone(), false),
            (long.clone(), true),
            (format!("{finish}{long}"), true),
            (format!("{finish}{long}{torn}"), true),
            (format!("{finish}{}{long}", message("short".into())), true),
            (format!("{long}{finish}"), false),
            (format!("{}{}", message("m".into()), "x".repeat(9000)), true),
        ] {
            fs::write(&path, &text)?;
            assert_eq!(unfinished(&root, "s")?, expected, "{}", text.len());
        }
        // A damaged line says nothing. The session cannot be resumed either.
        fs::write(&path, format!("{finish}{torn}\n"))?;
        assert!(unfinished(&root, "s").is_err());
        Ok(fs::remove_dir_all(root)?)
    }

    #[test]
    fn fork_inherits_goal_before_first_publication() -> Result<()> {
        let root = std::env::temp_dir().join(format!("tny-test-{}", id()?));
        let mut worker = Session::open(&root, "here", "worker", false)?;
        worker.assign("release", "check tag")?;
        let child = worker.fork(&root, "check version".into(), &[])?;
        let sessions = list(&root, "here")?;
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, child);
        assert_eq!(sessions[0].goal.as_deref(), Some("release"));
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn choosing_context_changes_what_the_model_is_sent() -> Result<()> {
        let root = std::env::temp_dir().join(format!("tny-test-{}", id()?));
        let user = |text: String| Message::User {
            text,
            media: vec![],
        };
        let texts = |s: &Session| {
            let history = s.history().into_iter();
            history.map(|m| m.text().to_owned()).collect::<Vec<_>>()
        };
        let mut s = Session::open(&root, "here", "s", false)?;
        s.message(user("one".into()))?;
        s.message(Message::Assistant {
            text: "ok".into(),
            calls: vec![],
            replay: None,
        })?;
        s.message(user("two".into()))?;
        assert_eq!(s.turns(), 2);
        let child = s.fork(&root, "note".into(), &[0, 2])?;
        let child = Session::resume(&root, "here", &child)?;
        assert_eq!(texts(&child), ["note", "one", "two"]);
        s.focus(String::new(), &[0])?;
        assert_eq!(texts(&s), ["one"]);
        assert!(s.active(0) && !s.active(2));

        let long = s.preview("y".repeat(9000))?;
        let (_, key) = long.rsplit_once('@').unwrap();
        assert_eq!(s.blob(key)?, "y".repeat(9000));
        let original = s.source().to_owned();
        s.install(&format!("{original}\n-- mine"))?;
        s.rollback()?;
        assert_eq!(s.source(), original);

        // Peers see the end of a long conversation.
        s.message(user("a".repeat(10_000)))?;
        s.message(user("b".repeat(10_000)))?;
        let recent = transcript(&root, "s")?;
        assert!(recent.len() > 15_000 && recent.len() <= 16_000);
        assert!(recent.ends_with("bbb\n"));
        // A peer may read while the next record is still being written.
        let path = root.join("runs/s/events.jsonl");
        fs::OpenOptions::new()
            .append(true)
            .open(path)?
            .write_all(b"{")?;
        assert_eq!(transcript(&root, "s")?, recent);
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn list_skips_stray_files() -> Result<()> {
        let root = std::env::temp_dir().join(format!("tny-test-{}", id()?));
        let mut s = Session::open(&root, "here", "s", false)?;
        s.message(Message::User {
            text: "hello".into(),
            media: vec![],
        })?;
        // Finder leaves this file behind when someone opens the folder.
        fs::write(root.join("runs/.DS_Store"), "")?;
        let sessions = list(&root, "here")?;
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "s");
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn remove_takes_the_writer_lock_and_the_literal_id() -> Result<()> {
        let root = std::env::temp_dir().join(format!("tny-test-{}", id()?));
        let mut s = Session::open(&root, "here", "s1", false)?;
        s.message(Message::User {
            text: "hello".into(),
            media: vec![],
        })?;
        let busy = remove(&root, "here", "s1").unwrap_err();
        assert!(busy.to_string().contains("busy"));
        drop(s);
        for name in ["s", "s*", "last", "all", "", "../runs/s1"] {
            assert!(remove(&root, "here", name).is_err(), "{name}");
        }
        assert!(remove(&root, "elsewhere", "s1").is_err());
        assert_eq!(list(&root, "here")?.len(), 1);
        // A resume that opened the journal first cannot use it afterwards.
        let early = open_journal(&root.join("runs/s1/events.jsonl"), false)?;
        remove(&root, "here", "s1")?;
        assert!(claim(&early).is_err());
        // Nor can one that listed the session first and opens it afterwards.
        assert!(Session::resume(&root, "here", "s1").is_err());
        assert!(!root.join("runs/s1").exists());
        assert!(remove(&root, "here", "s1").is_err());
        Ok(fs::remove_dir_all(root)?)
    }

    #[test]
    fn a_session_without_a_message_can_be_removed_once_closed() -> Result<()> {
        let root = std::env::temp_dir().join(format!("tny-test-{}", id()?));
        let starting = Session::open(&root, "here", "s1", false)?;
        let busy = remove(&root, "here", "s1").unwrap_err();
        assert!(busy.to_string().contains("busy"));
        drop(starting);
        assert!(remove(&root, "elsewhere", "s1").is_err());
        assert!(list(&root, "here")?.is_empty());
        // Both refusals left it whole.
        drop(Session::resume(&root, "here", "s1")?);
        remove(&root, "here", "s1")?;
        assert!(!root.join("runs/s1").exists());
        Ok(fs::remove_dir_all(root)?)
    }

    #[test]
    fn a_session_that_stopped_while_starting_can_be_removed() -> Result<()> {
        let root = std::env::temp_dir().join(format!("tny-test-{}", id()?));
        let dir = root.join("runs/s1");
        let path = dir.join("events.jsonl");
        // It locks the journal before it saves the metadata.
        let starting = store::private(&path)?;
        fs::write(dir.join(".stage-1"), "{")?;
        claim(&starting)?;
        let busy = remove(&root, "here", "s1").unwrap_err();
        assert!(busy.to_string().contains("busy"));
        assert!(dir.join(".stage-1").exists());
        // A journal with events or any other file is not such a leftover, so
        // its lock does not matter.
        for other in ["events.jsonl", "session.json", "blobs"] {
            fs::write(dir.join(other), "{}")?;
            let unknown = remove(&root, "here", "s1").unwrap_err();
            assert_eq!(unknown.to_string(), UNKNOWN, "{other}");
            assert!(path.exists() && dir.join(".stage-1").exists());
            match other {
                "events.jsonl" => fs::write(&path, "")?,
                _ => fs::remove_file(dir.join(other))?,
            }
        }
        starting.unlock()?;
        remove(&root, "here", "s1")?;
        assert!(!dir.exists());
        // One that had not locked its journal yet cannot start any more.
        assert!(claim(&starting).is_err());
        assert!(remove(&root, "here", "s1").is_err());
        Ok(fs::remove_dir_all(root)?)
    }

    #[test]
    fn interrupted_removal_hides_the_session_until_finished() -> Result<()> {
        let root = std::env::temp_dir().join(format!("tny-test-{}", id()?));
        let mut s = Session::open(&root, "here", "s1", false)?;
        s.message(Message::User {
            text: "hello".into(),
            media: vec![],
        })?;
        s.preview("x".repeat(9000))?;
        drop(s);
        let dir = root.join("runs/s1");
        fs::remove_file(dir.join("events.jsonl"))?;
        assert!(list(&root, "here")?.is_empty());
        assert!(Session::resume(&root, "here", "s1").is_err());
        assert!(!dir.join("events.jsonl").exists());
        assert!(remove(&root, "elsewhere", "s1").is_err());
        assert!(dir.join("blobs").exists());
        remove(&root, "here", "s1")?;
        assert!(!dir.exists());
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn single_writer_recovers_torn_tail_without_replaying_tools() -> Result<()> {
        let root = std::env::temp_dir().join(format!("tny-test-{}", id()?));
        let open = || Session::open(&root, "here", "s", false);
        let mut s = open()?;
        assert!(open().is_err());
        s.message(Message::User {
            text: "do it".into(),
            media: vec![],
        })?;
        s.message(Message::Assistant {
            text: String::new(),
            calls: ["a", "b", "c"]
                .map(|k| Call {
                    id: k.into(),
                    command: "pwd".into(),
                })
                .to_vec(),
            replay: None,
        })?;
        assert!(s.finish(Value::Null).is_err());
        s.dispatch("a", "pwd")?;
        assert!(s.dispatch("a", "pwd").is_err());
        s.message(Message::Tool {
            id: "a".into(),
            text: "ok".into(),
            ok: true,
        })?;
        s.dispatch("b", "pwd")?;
        let log = s.dir.join("events.jsonl");
        let inherited = s.file.as_ref().unwrap().try_clone()?;
        drop(s);
        OpenOptions::new()
            .append(true)
            .open(log)?
            .write_all(b"{\"event\":")?;
        let mut recovered = open()?;
        drop(inherited);
        assert!(recovered.dispatch("a", "pwd").is_err());
        assert!(recovered.dispatch("b", "pwd").is_err());
        assert!(recovered.dispatch("c", "pwd").is_err());
        assert_eq!(recovered.messages()[2].text(), "ok");
        assert!(recovered.messages()[3].text().contains("unknown"));
        assert!(recovered.messages()[4].text().contains("not started"));
        recovered.finish(Value::Null)?;
        drop(recovered);
        assert_eq!(open()?.messages().len(), 5);
        assert!(Session::open(&root, "elsewhere", "s", false).is_err());
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
