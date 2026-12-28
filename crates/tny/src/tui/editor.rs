use crate::{
    assets::{Assets, FileIndex, Form},
    config::{Config, Wire},
    input::Key,
    provider::Model,
};
use std::ops::Range;
use tny_kernel::journal::Info;
use unicode_segmentation::UnicodeSegmentation;

pub const COMMANDS: &[(&str, &str)] = &[
    ("/model", "choose a model"),
    ("/effort", "choose reasoning effort"),
    ("/agent", "manage saved agents"),
    ("/agents", "switch running agents"),
    ("/spawn", "start a parallel task"),
    ("/goal", "queue a goal"),
    ("/goals", "manage persistent goals"),
    ("/queue", "send a message after the current turn"),
    ("/new", "start a clean conversation"),
    ("/resume", "continue a saved chat"),
    ("/recall", "quote a previous chat"),
    ("/remote", "move work to an SSH host"),
    ("/rename", "name this chat"),
    ("/sessions", "list saved chats"),
    ("/status", "model, workspace and account"),
    ("/stop", "interrupt work"),
    ("/clear", "discard attachments and draft"),
    ("/close", "close this agent without deleting its session"),
    ("/attach", "attach local images, audio or video"),
    ("/voice", "start realtime voice"),
    ("/fullscreen", "toggle fullscreen · ctrl-f"),
    ("/view", "interact with the last card"),
    ("/inbox", "read messages from peers"),
    ("/send", "send a message to another session"),
    ("/rollback", "restore the previous controller"),
    ("/login", "continue with ChatGPT"),
    ("/logout", "disconnect this ChatGPT account"),
    ("/help", "keys and commands"),
    ("/quit", "exit Tiny"),
];

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    #[default]
    None,
    Command,
    Model,
    Effort,
    File,
    Skill,
    Resume,
    Recall,
    Agent,
}

#[derive(Default)]
pub struct Menu {
    pub kind: Kind,
    pub begin: usize,
    pub items: Vec<(String, String)>,
    pub index: usize,
    pub waiting: bool,
    pub error: Option<String>,
}

impl Menu {
    pub fn selected(&self) -> Option<&str> {
        self.items.get(self.index).map(|i| i.0.as_str())
    }
}

#[derive(Clone)]
struct CardReply {
    span: Range<usize>,
    literal: bool,
    // Remember the separators we inserted. Text later typed against either
    // end of the draft (such as punctuation) must stay exactly there.
    leading: bool,
    trailing: bool,
}

// Editing a recalled line must never change how the parked draft is sent.
struct HistoryCursor {
    index: usize,
    draft: String,
    literal: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Destination {
    #[default]
    Here,
    Next,
    Parallel,
}

#[derive(Default)]
pub struct Editor {
    pub(super) destination: Destination,
    pub text: String,
    pub at: usize,
    pub literal: bool,
    pub pasted_goal: Option<String>,
    pub form: Option<Form>,
    pub menu: Menu,
    pub queued: Option<bool>,
    pub hidden: bool,
    pub review: Option<&'static str>,
    card_reply: Option<CardReply>,
    history: Vec<String>,
    browsing: Option<HistoryCursor>,
}

impl Editor {
    pub(super) fn plain_message(&self) -> bool {
        let text = self.text.trim_start();
        !text.is_empty()
            && !text.starts_with(['/', '!'])
            && !self.literal
            && self.form.is_none()
            && self.review.is_none()
            && self.card_reply.is_none()
    }

    pub fn set(&mut self, text: impl Into<String>) {
        self.destination = Destination::Here;
        self.pasted_goal = None;
        self.browsing = None;
        self.review = None;
        self.card_reply = None;
        self.text = text.into();
        self.at = self.text.len();
        self.hidden = false;
        self.queued = None;
        self.menu = Menu::default();
    }
    pub fn reset(&mut self) {
        self.set("");
        self.literal = false;
        self.form = None;
    }
    pub fn cancel(&mut self) {
        if let Some(form) = self.form.take() {
            self.set(form.original);
        } else {
            self.reset();
        }
    }
    pub fn remember(&mut self) {
        if self.text.is_empty() || self.text.len() > 32768 || self.literal {
            return;
        }
        if self.history.last() != Some(&self.text) {
            if self.history.len() >= 80 {
                self.history.remove(0);
            }
            self.history.push(self.text.clone());
        }
    }
    // Keep a mark on the generated portion. Edits on either side move the
    // mark, while editing the generated text makes it the user's own.
    fn replace(&mut self, range: Range<usize>, text: &str) {
        if let Some(CardReply { span: mark, .. }) = &mut self.card_reply {
            if range.end <= mark.start {
                mark.start = mark.start - range.len() + text.len();
                mark.end = mark.end - range.len() + text.len();
            } else if range.start < mark.end {
                self.card_reply = None;
            }
        }
        self.at = range.start + text.len();
        self.text.replace_range(range, text);
    }

    // A stream may change only the range we still own. Editing inside that
    // range detaches it, including while the editor is behind a shortcut.
    pub(super) fn reconcile(&mut self, change: tny_ui::CardChange) {
        if let Some(text) = change.draft {
            if self.card_reply.is_some() {
                let literal = self.literal;
                self.reply(&text);
                self.literal |= literal && !self.text.is_empty();
            } else if !self.text.is_empty() {
                self.review = Some("Card changed · your edits kept");
                return;
            }
        }
        if let Some(notice) = change.notice {
            self.review = Some(notice);
        }
    }

    pub fn reply(&mut self, value: &str) {
        self.destination = Destination::Here;
        let mut mark = self.card_reply.clone().unwrap_or_else(|| CardReply {
            span: self.at..self.at,
            literal: self.literal,
            leading: self.at > 0 && !self.text[..self.at].ends_with(char::is_whitespace),
            trailing: self.at < self.text.len()
                && !self.text[self.at..].starts_with(char::is_whitespace),
        });
        let old = mark.span;
        let start = old.start;
        let cursor = self.at;
        let before = &self.text[..start];
        let after = &self.text[old.end..];
        let mut text = String::new();
        if !value.is_empty() {
            if mark.leading && !before.is_empty() && !before.ends_with(char::is_whitespace) {
                text.push(' ');
            }
            text.push_str(value);
            if mark.trailing && !after.is_empty() && !after.starts_with(char::is_whitespace) {
                text.push(' ');
            }
        }
        if self.text.len() - old.len() + text.len() > 4 << 20 {
            return;
        }
        self.review = None;
        self.replace(old.clone(), &text);
        // Keep the insertion point even if the last check was just cleared.
        // The cursor may have moved on to a user-written suffix.
        mark.span = start..self.at;
        self.browsing = None;
        self.literal = mark.literal || !text.is_empty();
        self.card_reply = Some(mark);
        if cursor > old.end {
            self.at += cursor - old.end;
        } else if cursor < start {
            self.at = cursor;
        }
        self.menu = Menu::default();
        self.hidden = true;
        self.queued = None;
    }

    pub fn insert(&mut self, s: &str) {
        if self.text.len() + s.len() > 4 << 20 {
            return;
        }
        self.replace(self.at..self.at, s);
        self.hidden = false;
        self.queued = None;
    }

    /// A submitted form inserts one literal value. It never replaces the
    /// mark owned by an unrelated legacy card.
    pub(super) fn stage(&mut self, value: &str) -> bool {
        let before = &self.text[..self.at];
        let after = &self.text[self.at..];
        let mut text = String::new();
        if !before.is_empty() && !before.ends_with(char::is_whitespace) {
            text.push(' ');
        }
        text.push_str(value);
        if !after.is_empty() && !after.starts_with(char::is_whitespace) {
            text.push(' ');
        }
        if value.is_empty() || self.text.len() + text.len() > 4 << 20 {
            return false;
        }
        self.insert(&text);
        self.browsing = None;
        if let Some(mark) = &mut self.card_reply {
            mark.literal = true;
        }
        self.literal = true;
        self.hidden = true;
        self.menu = Menu::default();
        true
    }
    pub fn replace_token(&mut self, s: &str) {
        self.replace(self.menu.begin..self.at, s);
        self.hidden = true;
        self.menu = Menu::default();
        self.queued = None;
    }
    pub fn key(&mut self, k: Key) -> bool {
        let upfront = &self.text[..self.at];
        let prev = || {
            upfront
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(i, _)| i)
        };
        let next = || {
            self.at
                + self.text[self.at..]
                    .graphemes(true)
                    .next()
                    .map_or(0, str::len)
        };
        self.queued = None;
        self.hidden = false;
        match k {
            Key::Text(s) => self.insert(&s),
            Key::Newline => self.insert("\n"),
            Key::Left => self.at = prev(),
            Key::Right => self.at = next(),
            Key::Delete => {
                self.replace(self.at..next(), "");
            }
            Key::Backspace => {
                self.replace(prev()..self.at, "");
            }
            Key::Home | Key::Ctrl('a') => self.at = 0,
            Key::End => self.at = self.text.len(),
            Key::Ctrl('w') => {
                let start = upfront
                    .trim_end()
                    .rfind(char::is_whitespace)
                    .map_or(0, |i| i + self.text[i..].chars().next().unwrap().len_utf8());
                self.replace(start..self.at, "");
            }
            Key::Ctrl('k') => self.replace(self.at..self.text.len(), ""),
            Key::Ctrl('u') => self.reset(),
            Key::Up | Key::Down | Key::BackTab => {
                let back = k != Key::Down;
                let m = &mut self.menu;
                if !m.items.is_empty() {
                    let n = m.items.len();
                    m.index = (m.index + if back { n - 1 } else { 1 }) % n;
                    return false;
                }
                let n = self.history.len();
                let mut cursor = self.browsing.take().unwrap_or_else(|| HistoryCursor {
                    index: n,
                    draft: self.text.clone(),
                    literal: self.literal,
                });
                cursor.index = if back {
                    cursor.index.saturating_sub(1)
                } else {
                    (cursor.index + 1).min(n)
                };
                if cursor.index < n {
                    self.set(self.history[cursor.index].clone());
                    // remember() only records non-literal entries.
                    self.literal = false;
                    self.browsing = Some(cursor);
                } else {
                    self.set(cursor.draft);
                    self.literal = cursor.literal;
                }
            }
            Key::Escape => {
                self.destination = Destination::Here;
                self.hidden = true;
                self.menu = Menu::default();
                return false;
            }
            _ => return false,
        }
        if self.text.is_empty() {
            self.literal = false;
        }
        true
    }

    pub fn trigger(&self) -> (Kind, usize) {
        if self.hidden {
            return (Kind::None, 0);
        }
        let before = &self.text[..self.at];
        if !self.literal && self.form.is_none() && before.starts_with('/') {
            if !before.contains(char::is_whitespace) {
                return (Kind::Command, 0);
            }
            for (prefix, kind) in [
                ("/model ", Kind::Model),
                ("/effort ", Kind::Effort),
                ("/resume ", Kind::Resume),
                ("/recall ", Kind::Recall),
                ("/agents ", Kind::Agent),
            ] {
                if before.starts_with(prefix) {
                    return (kind, prefix.len());
                }
            }
        }
        let token = before
            .rsplit(char::is_whitespace)
            .next()
            .unwrap_or_default();
        let kind = match token.as_bytes().first() {
            Some(b'@') => Kind::File,
            Some(b'$') => Kind::Skill,
            _ => Kind::None,
        };
        (kind, before.len() - token.len())
    }
}
pub struct Catalog<'a> {
    pub cfg: &'a Config,
    pub assets: &'a Assets,
    pub files: &'a FileIndex,
    pub models: &'a [Model],
    pub loading: bool,
    pub error: Option<&'a str>,
    pub sessions: &'a [Info],
    pub agents: &'a [String],
}

impl Editor {
    pub fn menu(&mut self, data: Catalog<'_>) {
        let (kind, begin) = self.trigger();
        let mut menu = Menu {
            kind,
            begin,
            ..Menu::default()
        };
        let q = self.text[begin..self.at].to_lowercase();
        let mut add = |value: &str, label: &str| {
            if kind == Kind::Model || menu.items.len() < 40 {
                menu.items.push((value.into(), label.into()));
            }
        };
        match kind {
            Kind::File => match data.files {
                FileIndex::Ready(files) => {
                    for file in files.search(&q[1..]) {
                        add(&file, "");
                    }
                }
                FileIndex::Failed(error) => menu.error = Some(error.clone()),
                _ => menu.waiting = true,
            },
            Kind::Skill => {
                for (name, desc) in &data.assets.skills {
                    if name.to_lowercase().contains(&q[1..]) {
                        add(&format!("${}", name), desc);
                    }
                }
            }
            Kind::Command => {
                for &(name, help) in COMMANDS {
                    if name.starts_with(&q) {
                        add(name, help);
                    }
                }
                for name in &data.assets.prompts {
                    if name.starts_with(&q) && !COMMANDS.iter().any(|(key, _)| key == name) {
                        add(name, "prompt");
                    }
                }
            }
            Kind::Model => {
                menu.waiting = data.loading;
                menu.error = data.error.map(String::from);
                for model in data.models {
                    if data.cfg.provider == "openai" && dedicated_endpoint(&model.id) {
                        continue;
                    }
                    if !model.id.to_lowercase().contains(&q)
                        && !model.label.to_lowercase().contains(&q)
                    {
                        continue;
                    }
                    let label = if model.id == data.cfg.model {
                        "current"
                    } else {
                        &model.label
                    };
                    add(&model.id, label);
                }
                if !q.is_empty()
                    && let Some(at) = menu
                        .items
                        .iter()
                        .position(|(id, _)| id.eq_ignore_ascii_case(&q))
                {
                    menu.items[..=at].rotate_right(1);
                }
            }
            Kind::Effort => {
                for item in efforts(data.cfg, data.models) {
                    if item.starts_with(&q) {
                        add(
                            item,
                            if item == "default" {
                                "provider decides"
                            } else {
                                ""
                            },
                        );
                    }
                }
            }
            Kind::Resume | Kind::Recall => {
                for entry in data.sessions {
                    if entry.title.to_lowercase().contains(&q) || entry.id.contains(&q) {
                        add(&entry.id, &entry.title);
                    }
                }
            }
            Kind::Agent => {
                for (i, title) in data.agents.iter().enumerate() {
                    let number = (i + 1).to_string();
                    if number.starts_with(&q) || title.to_lowercase().contains(&q) {
                        add(&number, title);
                    }
                }
            }
            Kind::None => {}
        }
        self.menu = menu;
    }
}

// OpenAI's /models also includes standalone services. Keep the CLI catalog
// complete and let new model families appear automatically.
fn dedicated_endpoint(id: &str) -> bool {
    [
        "gpt-live-",
        "gpt-realtime",
        "gpt-image-",
        "chatgpt-image-",
        "text-embedding-",
        "whisper-",
        "tts-",
        "omni-moderation-",
        "dall-e-",
        "sora-",
    ]
    .iter()
    .any(|s| id.starts_with(s))
        || id.contains("-transcribe")
        || id.contains("-realtime-")
        || id.ends_with("-tts")
}

pub fn efforts<'a>(cfg: &Config, models: &'a [Model]) -> Vec<&'a str> {
    let mut values = vec!["default"];
    if let Some(m) = models
        .iter()
        .find(|m| m.id == cfg.model && !m.efforts.is_empty())
    {
        values.extend(
            m.efforts
                .iter()
                .map(String::as_str)
                .filter(|&v| v != "default"),
        );
    } else if cfg.wire == Wire::Messages {
        values.extend(["low", "medium", "high", "max"]);
    } else if cfg
        .model
        .strip_prefix("openai/")
        .unwrap_or(&cfg.model)
        .starts_with("gpt-6.3-astra")
    {
        values.extend(["low", "medium", "high", "xhigh", "max"]);
    } else {
        values.extend(["none", "minimal", "low", "medium", "high", "xhigh", "max"]);
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_drafts_survive_history_edits_and_restaging() {
        for label in ["!touch never", "/clear"] {
            let mut editor = Editor::default();
            for text in ["older", "newer"] {
                editor.set(text);
                editor.remember();
            }
            editor.reset();
            assert!(editor.stage(label));
            for key in [
                Key::Up,
                Key::Up,
                Key::Ctrl('a'),
                Key::Ctrl('k'),
                Key::Down,
                Key::Down,
            ] {
                editor.key(key);
            }
            assert_eq!(editor.text, label);
            assert!(editor.literal);
            assert_eq!(editor.trigger().0, Kind::None);
            editor.remember();
            assert_eq!(editor.history, ["older", "newer"]);

            // Staging while viewing history creates the new current draft.
            // Its predecessor must not replace it on the next round trip.
            for legacy in [false, true] {
                editor.key(Key::Up);
                assert_eq!(editor.text, "newer");
                assert!(!editor.literal);
                editor.key(Key::End);
                if legacy {
                    editor.reply(label);
                } else {
                    assert!(editor.stage(label));
                }
                editor.key(Key::Up);
                editor.key(Key::Down);
                assert_eq!(editor.text, format!("newer {label}"));
                assert!(editor.literal);
            }
            editor.reset();
            editor.set("/clear");
            editor.key(Key::BackTab);
            editor.key(Key::Down);
            assert!(!editor.literal);
            assert_eq!(editor.trigger().0, Kind::Command);
        }
    }
}
