//! One Apple presentation owns one immutable reply and its live edits.
//! Each partial update is a disposable, read-only preview. Only the final
//! assistant message can create forms. No history or model owns these handles.
mod ffi;

use serde::Deserialize;
use serde_json::{Value, json};
use tny_ui::{
    Canvas,
    document::{self, Node},
    ui::{self, Event, Outcome, Session},
};

const LIMIT: usize = 1 << 20;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Command {
    Read,
    Card {
        card: String,
        id: String,
        value: Value,
    },
    Set {
        form: usize,
        id: String,
        value: Value,
    },
    Press {
        form: usize,
        id: String,
    },
    Cancel {
        form: usize,
    },
}

struct Reply {
    canvas: Canvas,
    forms: Vec<Session>,
    complete: bool,
}

impl Reply {
    // Only an explicit local import may open an unfenced document.
    fn standalone(source: &str) -> Option<Self> {
        let doc = document::parse(source).ok()?;
        let mut canvas = Canvas::default();
        canvas.update("\0", true);
        Some(Self {
            canvas,
            forms: vec![Session::new(doc, "form-0", 1)],
            complete: true,
        })
    }

    fn new(source: &str, complete: bool) -> Result<Self, String> {
        if source.len() > LIMIT || source.contains('\0') {
            return Err("Expected at most 1 MiB of text without NUL".into());
        }
        let mut forms = vec![];
        let mut text = String::new();
        let mut cursor = 0;
        // Resolve top-level fences against the original Markdown, never
        // against fragments split by cards. NUL is reserved above so that
        // repeated identical forms occupy distinct positions in the prose.
        if complete {
            for fence in document::fences(source) {
                let Ok(doc) = document::parse(&fence.source) else {
                    continue;
                };
                if forms.len() == 32 {
                    return Err("Too many forms in one reply".into());
                }
                text.push_str(&source[cursor..fence.range.start]);
                text.push_str("\0\n");
                cursor = fence.range.end;
                forms.push(Session::new(doc, &format!("form-{}", forms.len()), 1));
            }
        }
        text.push_str(&source[cursor..]);
        let mut canvas = Canvas::default();
        canvas.update(&text, complete);
        Ok(Self {
            canvas,
            forms,
            complete,
        })
    }

    fn form(&mut self, index: usize) -> Result<&mut Session, String> {
        self.forms
            .get_mut(index)
            .ok_or_else(|| "Unknown form".into())
    }

    fn apply(&mut self, command: Command) -> Result<Option<String>, String> {
        if !self.complete && !matches!(command, Command::Read) {
            return Err("Wait for the completed reply".into());
        }
        match command {
            Command::Read => (),
            Command::Card { card, id, value } => {
                return self.canvas.interact(&card, &id, value).map(Some);
            }
            Command::Set { form, id, value } => {
                self.form(form)?.handle(Event::Set { id, value })?;
            }
            Command::Press { form, id } => {
                let session = self.form(form)?;
                if let Some(Outcome::Submitted { .. }) = session.activate_button(&id)? {
                    return Ok(session.draft());
                }
            }
            Command::Cancel { form } => {
                self.form(form)?.handle(Event::Cancel)?;
            }
        }
        Ok(None)
    }

    fn snapshot(&self) -> Result<Vec<Value>, String> {
        let mut blocks = vec![];
        let mut index = 0;
        for block in self.canvas.snapshot() {
            if block["kind"] != "prose" {
                blocks.push(block);
                continue;
            }
            for (i, part) in block["text"]
                .as_str()
                .unwrap_or_default()
                .split('\0')
                .enumerate()
            {
                if i != 0 {
                    let session = self.forms.get(index).ok_or("Unexpected document")?;
                    blocks.push(json!({
                        "kind":"form", "index":index, "live":session.interactive(),
                        "nodes":nodes(session.document().nodes()), "values":session.values()
                    }));
                    index += 1;
                }
                if !part.trim().is_empty() {
                    blocks.push(json!({"kind":"prose", "text":part}));
                }
            }
        }
        if index != self.forms.len() {
            return Err("Ambiguous document boundaries".into());
        }
        Ok(blocks)
    }

    fn dispatch(&mut self, command: Command) -> Result<Value, String> {
        let draft = self.apply(command)?;
        Ok(json!({"blocks":self.snapshot()?, "draft":draft}))
    }
}

fn nodes(items: &[Node]) -> Vec<Value> {
    items
        .iter()
        .map(|node| {
            let mut item = json!({"kind":node.kind,"attrs":node.attrs,
            "text":node.text,"children":nodes(&node.children)});
            if let Some((ids, values)) = ui::inline_series(node) {
                item["ids"] = json!(ids);
                item["samples"] = json!(values);
            }
            item
        })
        .collect()
}

#[cfg(test)]
mod tests;
