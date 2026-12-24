use super::{Document, Kind, Node, Value, key};
use crate::document::{MAX_ANSWER, safe_text};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy)]
enum Review {
    Field,
    Selection,
    Range,
}

impl Review {
    fn message(self) -> &'static str {
        match self {
            Self::Field => "Field changed · edit or press Enter to confirm",
            Self::Selection => "Selection changed · choose again or press Enter to confirm",
            Self::Range => "Range narrowed · edit or press Enter to confirm",
        }
    }
}

pub(super) struct Control {
    pub series: Option<std::sync::Arc<crate::chart::Series>>,
    pub node: Node,
    pub value: Value,
    // Byte offset, always a grapheme boundary, including after pasted marks.
    pub caret: usize,
    dirty: bool,
    review: Option<Review>,
    error: Option<&'static str>,
}

pub(super) fn collect(document: &Document) -> Vec<Control> {
    fn visit(document: &Document, nodes: &[Node], controls: &mut Vec<Control>) {
        for node in nodes {
            let value = match node.kind {
                Kind::Input => node.attr("value").unwrap_or("").into(),
                Kind::Check => node.attr("checked").is_some().into(),
                Kind::Choice => node.attr("value").into(),
                Kind::Series if node.attr("id").is_some() => Value::Null,
                Kind::Slider => number(node, "value").into(),
                Kind::Button => Value::Null,
                _ => {
                    visit(document, &node.children, controls);
                    continue;
                }
            };
            controls.push(Control {
                series: document.series(node),
                node: node.clone(),
                caret: value.as_str().map_or(0, str::len),
                value,
                dirty: false,
                review: None,
                error: None,
            });
        }
    }
    let mut controls = Vec::new();
    visit(document, document.nodes(), &mut controls);
    controls
}

pub(super) fn number(node: &Node, attr: &str) -> i32 {
    node.attrs[attr].parse().expect("validated integer")
}

pub(super) fn display(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "no selection".into(),
        Value::Bool(b) => if *b { "yes" } else { "no" }.into(),
        _ => value.to_string(),
    }
}

impl Control {
    pub fn id(&self) -> &str {
        key(&self.node)
    }

    pub fn submits(&self) -> bool {
        self.node.attr("action") == Some("submit")
    }

    fn option(&self, value: &Value) -> Option<&Node> {
        let text = value.as_str()?;
        self.node
            .children
            .iter()
            .find(|n| n.attr("value") == Some(text))
    }

    pub fn bounds(&self) -> (i32, i32) {
        (number(&self.node, "min"), number(&self.node, "max"))
    }

    fn label(&self) -> &str {
        self.node.attr("label").unwrap_or(&self.node.text)
    }

    pub fn summary(&self) -> String {
        if let Some(sample) = self.sample_summary() {
            return format!("{} = {sample}", self.label());
        }
        let label = self.label();
        let answer = self
            .option(&self.value)
            .map_or_else(|| display(&self.value), |n| n.text.clone());
        format!("{label} = {answer}")
    }

    pub fn sample_index(&self) -> Option<usize> {
        let id = self.value.as_str()?;
        self.series.as_ref()?.ids.iter().position(|s| s == id)
    }

    pub fn sample_summary(&self) -> Option<String> {
        let data = self.series.as_ref()?;
        let index = self.sample_index()?;
        Some(format!(
            "{} · {} {} ({}/{})",
            data.ids[index],
            data.values[index],
            self.node.attrs["unit"],
            index + 1,
            data.values.len()
        ))
    }

    pub fn move_sample(&mut self, event: super::Event) -> Result<(), String> {
        let data = self.series.as_ref().ok_or("Missing local samples.")?;
        let last = data.values.len() - 1;
        let next = match event {
            super::Event::Toggle => {
                let range = crate::chart::Range::of(&data.values, 0, data.values.len());
                if self.sample_index() == Some(range.high) {
                    range.low
                } else {
                    range.high
                }
            }
            super::Event::Home => 0,
            super::Event::End => last,
            super::Event::Left => self.sample_index().map_or(last, |i| i.saturating_sub(1)),
            _ => self.sample_index().map_or(0, |i| (i + 1).min(last)),
        };
        self.set(data.ids[next].clone().into())
    }

    /// Return whether focus can follow this control to its new position.
    pub fn reconcile(&mut self, old: &Self) -> bool {
        if self.node.kind == Kind::Series {
            // Any new revision requires a fresh selection, even if IDs recur.
            return old.node.kind == Kind::Series;
        }
        if self.node.kind == Kind::Button {
            return old.node.kind == Kind::Button
                && self.node.attr("action") == old.node.attr("action")
                && self.node.text == old.node.text;
        }
        if self.node.kind != old.node.kind || self.label() != old.label() {
            // The replacement default is a proposal. Even a checked default
            // cannot authorize a different question under a reused ID.
            self.review = Some(Review::Field);
            return false;
        }
        self.review = old.review;
        if old.dirty || self.review.is_some() {
            self.value = old.value.clone();
            self.caret = old.caret;
            self.dirty = old.dirty;
        } else if self.value == old.value {
            self.caret = old.caret;
        }
        match self.node.kind {
            Kind::Choice if !old.value.is_null() => {
                let prior = old.option(&old.value);
                let next = self.option(&old.value);
                if next.is_none() || prior.map(|n| &n.text) != next.map(|n| &n.text) {
                    self.value = Value::Null;
                    self.dirty = true;
                    self.review = Some(Review::Selection);
                }
            }
            Kind::Slider => {
                let (lo, hi) = self.bounds();
                let (was_lo, was_hi) = old.bounds();
                if lo > was_lo || hi < was_hi {
                    self.value = self.integer().clamp(lo, hi).into();
                    self.review = Some(Review::Range);
                }
            }
            _ => {}
        }
        true
    }

    pub fn notice(&self) -> Option<&'static str> {
        self.error.or_else(|| self.review.map(Review::message))
    }

    pub fn reset(&mut self, mut initial: Self) {
        initial.review = self.review;
        *self = initial;
    }

    pub fn needs_review(&self) -> bool {
        self.review.is_some()
    }

    pub fn confirm(&mut self) -> Result<(), String> {
        self.validate_current()?;
        self.review = None;
        self.dirty = true;
        Ok(())
    }

    fn validate_current(&mut self) -> Result<(), &'static str> {
        let result = self.validate(&self.value, true);
        self.error = result.err();
        result
    }

    pub fn ready(&mut self) -> Result<(), &'static str> {
        self.validate_current()?;
        match self.review {
            Some(reason) => Err(reason.message()),
            None => Ok(()),
        }
    }

    pub fn validate(&self, value: &Value, final_answer: bool) -> Result<(), &'static str> {
        let valid = match self.node.kind {
            Kind::Input => {
                let text = value.as_str().ok_or("Expected text")?;
                if final_answer && self.node.attr("required").is_some() && text.trim().is_empty() {
                    return Err("This field is required.");
                }
                if text.len() > MAX_ANSWER || !safe_text(text) {
                    return Err("Use a single line up to 1024 bytes without control characters.");
                }
                true
            }
            Kind::Choice => value.is_null() || self.option(value).is_some(),
            Kind::Series => {
                let id = value.as_str().ok_or("Select a sample.")?;
                self.series
                    .as_ref()
                    .is_some_and(|s| s.ids.iter().any(|item| item == id))
            }
            Kind::Check => value.is_boolean(),
            Kind::Slider => {
                let (lo, hi) = self.bounds();
                value
                    .as_i64()
                    .is_some_and(|n| (i64::from(lo)..=i64::from(hi)).contains(&n))
            }
            _ => false,
        };
        valid.then_some(()).ok_or("Invalid value for this field")
    }

    pub fn set(&mut self, value: Value) -> Result<(), String> {
        self.validate(&value, false)?;
        self.caret = value.as_str().map_or(0, str::len);
        self.value = value;
        self.dirty = true;
        self.review = None;
        self.error = None;
        Ok(())
    }

    pub fn integer(&self) -> i32 {
        self.value.as_i64().expect("validated integer") as i32
    }

    pub fn choose(&mut self, next: bool) -> Result<(), String> {
        let options = &self.node.children;
        let count = options.len();
        let current = options
            .iter()
            .position(|n| n.attr("value") == self.value.as_str());
        let i = match (current, next) {
            (Some(i), true) => (i + 1) % count,
            (Some(i), false) => (i + count - 1) % count,
            (None, true) => 0,
            (None, false) => count - 1,
        };
        self.set(options[i].attr("value").into())
    }

    pub fn left(&self) -> usize {
        self.value.as_str().unwrap()[..self.caret]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    pub fn right(&self) -> usize {
        self.caret
            + self.value.as_str().unwrap()[self.caret..]
                .graphemes(true)
                .next()
                .map_or(0, str::len)
    }

    pub fn splice(&mut self, start: usize, end: usize, insert: &str) -> Result<(), String> {
        if start == end && insert.is_empty() {
            return Ok(());
        }
        let before = self.value.as_str().unwrap();
        if insert.len() > MAX_ANSWER {
            return Err("Text exceeds 1024 bytes".into());
        }
        let next = format!("{}{}{}", &before[..start], insert, &before[end..]);
        let offset = start + insert.len();
        let caret = next
            .grapheme_indices(true)
            .find(|(i, _)| *i >= offset)
            .map_or(next.len(), |(i, _)| i);
        self.set(next.into())?;
        self.caret = caret;
        Ok(())
    }
}
