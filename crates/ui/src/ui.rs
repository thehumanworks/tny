//! One live interaction with one validated document. The host owns the
//! view, allocates unique instances, and checks the instance, revision and
//! event ID before dispatching any interaction. Never open a saved receipt as a
//! live session. A replacement updates the current instance in place.

mod control;
mod frame;
mod input;
mod layout;
#[cfg(feature = "terminal")]
mod media;
#[cfg(feature = "terminal")]
pub use media::preview;
mod theme;
mod transcript;
pub use frame::{Frame, Images, Placement, Role, Span};
pub use theme::{Rgb, Theme};

use crate::document::{Document, Kind, Node, safe_text};
use control::Control;
use input::View;
pub use input::{Event, Hit};
use serde::Serialize;
use serde_json::Value;

/// Return the ordered sample IDs and values for an inline series. Local
/// snapshots are host-owned and are never exposed through this function.
pub fn inline_series(node: &Node) -> Option<(Vec<String>, Vec<f64>)> {
    if node.kind != Kind::Series || node.attr("ref").is_some() {
        return None;
    }
    let series = crate::chart::Series::inline(node).ok()?;
    Some((series.ids, series.values))
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum Outcome {
    Submitted { id: String, values: Value },
    Cancelled,
}

impl Outcome {
    /// Compact field IDs for consumers without a document. Use [Session::draft]
    /// to preserve labels, button text and the author's field order.
    pub fn draft(&self) -> Option<String> {
        let Self::Submitted { id, values } = self else {
            return None;
        };
        let values = values.as_object()?;
        if values.is_empty() {
            return safe_text(id).then(|| id.clone());
        }
        let mut parts = Vec::new();
        for (key, value) in values {
            let text = control::display(value);
            if !safe_text(key) || !safe_text(&text) {
                return None;
            }
            parts.push(format!("{key} = {text}"));
        }
        Some(parts.join(" · "))
    }
}

// Keep the completion local. Session deliberately has no Clone or Deserialize,
// so a snapshot cannot fork ownership of a live decision.
enum Completion {
    Submitted(String),
    Cancelled,
}

pub struct Session {
    document: Document,
    instance: String,
    revision: u64,
    controls: Vec<Control>,
    selected: Option<usize>,
    active: bool,
    completion: Option<Completion>,
    view: View,
    #[cfg(feature = "terminal")]
    assets: std::collections::BTreeMap<String, crate::kitty::Preview>,
}

impl Session {
    /// The instance should identify both the host session and this specific
    /// occurrence of the document, even when two sources are byte-identical.
    pub fn new(document: Document, instance: &str, revision: u64) -> Self {
        let controls = control::collect(&document);
        Self {
            document,
            instance: instance.to_owned(),
            revision,
            selected: (!controls.is_empty()).then_some(0),
            controls,
            active: true,
            completion: None,
            view: View::default(),
            #[cfg(feature = "terminal")]
            assets: Default::default(),
        }
    }

    pub fn document(&self) -> &Document {
        &self.document
    }
    pub fn instance(&self) -> &str {
        &self.instance
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn interactive(&self) -> bool {
        self.completion.is_none() && !self.instance.is_empty() && !self.controls.is_empty()
    }

    pub fn focus(&self) -> Option<&str> {
        if !self.active || !self.interactive() {
            return None;
        }
        Some(self.controls[self.selected?].id())
    }

    pub fn notice(&self, id: &str) -> Option<&str> {
        self.control(id)?.notice()
    }

    /// A changed field needs explicit confirmation or a fresh edit. Ordinary
    /// validation errors have a notice but cannot be dismissed by confirming.
    pub fn needs_review(&self, id: &str) -> bool {
        self.control(id).is_some_and(Control::needs_review)
    }

    /// Zero-based position in the current snapshot, for local inspection.
    pub fn sample_index(&self, id: &str) -> Option<usize> {
        if !self.interactive() {
            return None;
        }
        self.control(id)?.sample_index()
    }

    fn control(&self, id: &str) -> Option<&Control> {
        self.controls.iter().find(|c| c.id() == id)
    }

    fn fields(&self) -> impl Iterator<Item = &Control> {
        self.controls.iter().filter(|c| c.node.kind != Kind::Button)
    }

    /// A strictly newer, complete revision. The caller keeps partial source
    /// outside the session. A discarded control cannot later recover its edit.
    pub fn replace(&mut self, document: Document, revision: u64) -> Result<(), String> {
        if self.completion.is_some() || revision <= self.revision {
            return Err("Closed session or stale revision".into());
        }
        let mut controls = control::collect(&document);
        let mut selected = None;
        if document.form_id() == self.document.form_id() {
            for (index, next) in controls.iter_mut().enumerate() {
                let Some(old) = self.control(next.id()) else {
                    continue;
                };
                let compatible = next.reconcile(old);
                if compatible
                    && self
                        .selected
                        .is_some_and(|i| self.controls[i].id() == next.id())
                {
                    selected = Some(index);
                }
            }
        }
        self.document = document;
        self.revision = revision;
        self.controls = controls;
        self.selected = selected;
        self.view = View::default();
        Ok(())
    }

    /// Inspect the local edits. An inspection does not consume or submit them.
    pub fn values(&self) -> Value {
        if matches!(self.completion, Some(Completion::Cancelled)) {
            return Value::Object(Default::default());
        }
        Value::Object(
            self.fields()
                .map(|c| (c.id().to_owned(), c.value.clone()))
                .collect(),
        )
    }

    /// Check a complete external answer without filling missing fields from
    /// defaults. The external owner must itself consume the event once.
    pub fn validate(&self, answers: &Value) -> Result<Value, String> {
        if !self.interactive() || !self.controls.iter().any(Control::submits) {
            return Err("No live submission".into());
        }
        let data = answers.as_object().ok_or("Expected an object of answers")?;
        if data.len() != self.fields().count() {
            return Err("Answer keys must exactly match the form fields".into());
        }
        for field in self.fields() {
            let value = data.get(field.id()).ok_or("Missing form field")?;
            field.validate(value, true)?;
        }
        Ok(answers.clone())
    }

    /// A human-readable, unsent draft is available only after submission.
    pub fn draft(&self) -> Option<String> {
        let Completion::Submitted(button) = self.completion.as_ref()? else {
            return None;
        };
        let parts: Vec<_> = self.fields().map(Control::summary).collect();
        Some(if parts.is_empty() {
            button.clone()
        } else {
            parts.join(" · ")
        })
    }

    /// Consume one explicit response from an external form. Missing fields,
    /// ambiguous buttons and invalid values leave the local draft intact.
    pub fn answer(&mut self, answers: &Value) -> Result<Outcome, String> {
        if !self.active {
            return Err("Session is inactive".into());
        }
        let values = self.validate(answers)?;
        let index = self.submit_index(None)?;
        let mut controls = control::collect(&self.document);
        for c in controls.iter_mut().filter(|c| c.node.kind != Kind::Button) {
            c.set(values[c.id()].clone())?;
        }
        self.controls = controls;
        Ok(self.consume(index))
    }

    fn submit_index(&self, button: Option<usize>) -> Result<usize, String> {
        if let Some(i) = button.filter(|&i| self.controls[i].submits()) {
            return Ok(i);
        }
        let mut buttons = self
            .controls
            .iter()
            .enumerate()
            .filter(|(_, c)| c.submits());
        let (index, _) = buttons.next().ok_or("No submit button")?;
        if buttons.next().is_some() {
            return Err("Focus a submit button".into());
        }
        Ok(index)
    }

    fn submit(&mut self, button: Option<usize>) -> Result<Option<Outcome>, String> {
        let index = self.submit_index(button)?;
        for (i, c) in self.controls.iter_mut().enumerate() {
            if c.node.kind != Kind::Button
                && let Err(message) = c.ready()
            {
                self.selected = Some(i);
                self.view.invalidate();
                return Err(message.into());
            }
        }
        Ok(Some(self.consume(index)))
    }

    fn consume(&mut self, index: usize) -> Outcome {
        self.completion = Some(Completion::Submitted(
            self.controls[index].node.text.clone(),
        ));
        self.view.invalidate();
        Outcome::Submitted {
            id: self.document.form_id().into(),
            values: self.values(),
        }
    }
}

fn key(node: &Node) -> &str {
    node.attr("id")
        .or_else(|| node.attr("action"))
        .expect("validated control ID")
}
