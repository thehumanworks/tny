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
    ("/agents", "switch between agents"),
    ("/spawn", "work on another task in parallel"),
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
    ("/harness", "inspect or load a Lua controller"),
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

#[derive(Default)]
pub struct Editor {
    pub text: String,
    pub at: usize,
    pub literal: bool,
    pub form: Option<Form>,
    pub menu: Menu,
    pub queued: Option<bool>,
    pub hidden: bool,
    pub review: Option<&'static str>,
    card_reply: Option<CardReply>,
    history: Vec<String>,
    position: Option<usize>,
    draft: String,
}

impl Editor {
    pub fn set(&mut self, text: impl Into<String>) {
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
        self.position = None;
        self.draft.clear();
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
                let i = self.position.unwrap_or(n);
                if i == n {
                    self.draft = self.text.clone();
                }
                let j = if back {
                    i.saturating_sub(1)
                } else {
                    (i + 1).min(n)
                };
                self.set(if j < n {
                    self.history[j].clone()
                } else {
                    self.draft.clone()
                });
                self.position = Some(j);
            }
            Key::Escape => {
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
