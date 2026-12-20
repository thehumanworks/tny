mod layout;

use super::*;
pub(crate) use layout::bar;
pub use layout::{Hit, Layout};
use serde::Deserialize;
use std::{borrow::Cow, collections::BTreeMap};

pub const GUIDE: &str = r#"This chat renders interactive tny-ui cards. Choose them proactively whenever they make a result easier to see or act on. Keep simple answers in prose. Honor explicit format requests.
Prefer cards over Markdown tables and lists for structured results. Compare quantities with bars in the same units, sequences with trend, key results with metrics, completion with progress (0–100), and text or mixed columns with table (header first). Keep real values and units. Never invent data or rescale numbers.
Use choices for a single decision, checks for independent options, a slider for an integer range. Never duplicate checks as choices. Each tap prepares an editable reply. Only the user sends it. Put controls last and present each result once. On phones aim for two short columns.
Use a fenced tny-ui block with one JSON object per line. Give each card an id, reuse it for updates. Use short labels and only the relevant fields shown.
~~~tny-ui
{"id":"time","title":"Build time · seconds","bars":[["Linux",9],["Mac",6]],"choices":[["Linux","Use Linux"],["Mac","Use Mac"]]}
{"id":"checks","title":"Build","metrics":[["Tests","41/42"]],"trend":[3,2,7],"progress":75,"table":[["Name","Time"],["check","2s"]],"text":"One failing test"}
{"id":"setup","title":"Options","checks":[["Lint",true],["Tests",false]],"slider":{"name":"Workers","min":1,"max":8,"value":3}}
~~~"#;

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Cell {
    Text(String),
    Number(serde_json::Number),
}

impl Cell {
    fn label(&self, unit: Option<&String>) -> Cow<'_, str> {
        let value: Cow<'_, str> = match self {
            Self::Text(text) => Cow::Borrowed(text),
            Self::Number(n) => Cow::Owned(n.to_string()),
        };
        if let Some(unit) = unit
            && !value.ends_with(unit.as_str())
        {
            return Cow::Owned(format!("{value} {unit}"));
        }
        value
    }
}

// Models sometimes use the same quoted values for a label and its numeric series.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(try_from = "Cell")]
struct Measure(f64);

impl TryFrom<Cell> for Measure {
    type Error = &'static str;

    fn try_from(value: Cell) -> Result<Self, Self::Error> {
        match value {
            Cell::Text(s) => s.trim().parse().ok(),
            Cell::Number(n) => n.as_f64(),
        }
        .filter(|n| n.is_finite())
        .map(Self)
        .ok_or("expected a finite number")
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Card {
    id: String,
    title: String,
    text: String,
    metrics: Vec<(String, Cell)>,
    units: BTreeMap<String, String>,
    trend: Vec<Measure>,
    bars: Vec<(String, Measure)>,
    progress: Option<Measure>,
    table: Vec<Vec<Cell>>,
    slider: Option<Slider>,
    #[serde(alias = "checkboxes")]
    checks: Vec<(String, bool)>,
    choices: Vec<(String, String)>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Slider {
    name: String,
    min: i32,
    max: i32,
    value: i32,
}

impl Card {
    fn valid(&self) -> bool {
        !self.id.is_empty()
            && !self.id.contains(char::is_control)
            && self.id.len() <= 64
            && self.title.len() <= 512
            && self.text.len() <= 2048
            && self.metrics.len() <= 8
            && self.units.len() <= 8
            && self.units.values().all(|s| s.len() <= 32)
            && self.trend.len() <= 1024
            && self.bars.len() <= 16
            && self.choices.len() <= 9
            && self.checks.len() <= 16
            && self
                .checks
                .iter()
                .all(|(s, _)| !s.trim().is_empty() && s.len() <= 512)
            && self.choices.iter().all(|(s, _)| s.len() <= 512)
            && self.table.len() <= 24
            && self.table.iter().all(|r| r.len() <= 8)
            && self
                .slider
                .as_ref()
                .is_none_or(|s| s.min < s.max && (s.min..=s.max).contains(&s.value))
    }
}

enum Block {
    Prose(String),
    Card(Box<Card>),
}

#[derive(Default)]
struct Values {
    slider: Option<i32>,
    checks: BTreeMap<String, bool>,
    choice: Option<(String, String)>,
    drafted: bool,
}

impl Card {
    fn controls(&self) -> usize {
        self.choices.len() + self.checks.len() + usize::from(self.slider.is_some())
    }

    fn reply(&self, values: &Values) -> String {
        let mut parts = Vec::new();
        if let Some(slider) = &self.slider {
            parts.push(format!(
                "{} = {}",
                single(&slider.name),
                values.slider.unwrap_or(slider.value)
            ));
        }
        if !self.checks.is_empty() {
            let labels = self
                .checks
                .iter()
                .filter(|(label, initial)| *values.checks.get(label).unwrap_or(initial))
                .map(|(label, _)| single(label))
                .collect::<Vec<_>>();
            if !labels.is_empty() {
                parts.push(labels.join(", "));
            }
        }
        let detail = parts.join(" · ");
        if let Some((_, text)) = &values.choice {
            let mut reply = single(text);
            if !detail.is_empty() {
                reply.push_str(&format!(" ({detail})"));
            }
            reply
        } else {
            detail
        }
    }
}

#[derive(Default)]
pub struct Canvas {
    blocks: Vec<Block>,
    values: BTreeMap<String, Values>,
    selected: usize,
    focused: bool,
    page: usize,
}

pub enum Action {
    Next,
    Previous,
    Left,
    Right,
    Accept,
    Close,
}

impl Values {
    fn reconcile(&mut self, c: &Card) {
        self.slider = self
            .slider
            .zip(c.slider.as_ref())
            .map(|(v, s)| v.clamp(s.min, s.max));
        self.checks
            .retain(|label, _| c.checks.iter().any(|(key, _)| key == label));
        if self
            .choice
            .as_ref()
            .is_some_and(|pair| !c.choices.contains(pair))
        {
            self.choice = None;
        }
    }
}

impl Canvas {
    pub fn update(&mut self, source: &str, complete: bool) {
        let mut blocks = Vec::new();
        let mut ids = BTreeMap::new();
        let mut prose = String::new();
        let mut open: Option<(&str, bool)> = None;
        let mut object = String::new();
        let flush = |text: &mut String, blocks: &mut Vec<Block>| {
            if !text.is_empty() {
                blocks.push(Block::Prose(std::mem::take(text)));
            }
        };
        for raw in source.split_inclusive('\n') {
            if let Some((marker, lang)) = stream::fence(raw) {
                if let Some((start, is_ui)) = open {
                    if marker.starts_with(start) && lang.is_empty() {
                        open = None;
                        if is_ui {
                            prose.push_str(&object);
                            object.clear();
                            continue;
                        }
                    }
                } else {
                    let ui = lang == "tny-ui";
                    open = Some((marker, ui));
                    if ui {
                        flush(&mut prose, &mut blocks);
                        continue;
                    }
                }
            }
            if !matches!(open, Some((_, true))) {
                prose.push_str(raw);
                continue;
            }
            if !complete && !raw.ends_with('\n') || raw.trim().is_empty() {
                continue;
            }
            object.push_str(raw);
            // Accept a formatted JSON object as well as a single line. Never
            // expose an unfinished object's fragments to the terminal.
            if object.len() <= 32768 {
                match serde_json::from_str::<Card>(&object) {
                    Err(e) if e.is_eof() => continue,
                    Ok(mut c) if c.valid() && (ids.len() < 12 || ids.contains_key(&c.id)) => {
                        // Some models repeat each checkbox as a single-choice reply.
                        if !c.checks.is_empty()
                            && c.choices.len() == c.checks.len()
                            && c.choices
                                .iter()
                                .zip(&c.checks)
                                .all(|((a, _), (b, _))| a == b)
                        {
                            c.choices.clear();
                        }
                        if let Some(values) = self.values.get_mut(&c.id) {
                            values.reconcile(&c);
                        }
                        flush(&mut prose, &mut blocks);
                        let i = *ids.entry(c.id.clone()).or_insert(blocks.len());
                        let block = Block::Card(Box::new(c));
                        if i == blocks.len() {
                            blocks.push(block);
                        } else {
                            blocks[i] = block;
                        }
                        object.clear();
                        continue;
                    }
                    _ => {}
                }
            }
            prose.push_str(&object);
            object.clear();
        }
        if complete {
            prose.push_str(&object);
        }
        flush(&mut prose, &mut blocks);
        self.blocks = blocks;
        self.selected = self.selected.min(self.controls().saturating_sub(1));
    }

    pub(crate) fn task(&mut self, label: &str, checked: bool, append: bool) -> bool {
        let label = inline::Text::parse(label).plain().to_owned();
        if label.trim().is_empty() || label.len() > 512 {
            return false;
        }
        if append
            && let Some(Block::Card(c)) = self.blocks.last_mut()
            && c.checks.len() < 16
            && !c.checks.iter().any(|(name, _)| *name == label)
        {
            c.checks.push((label, checked));
            return true;
        }
        if self.blocks.len() >= 12 {
            return false;
        }
        self.blocks.push(Block::Card(Box::new(Card {
            id: format!("\0{}", self.blocks.len()),
            title: "Checklist".into(),
            checks: vec![(label, checked)],
            ..Card::default()
        })));
        true
    }

    // Interactive cards stay live beside the draft until the next prompt.
    // A replacement with the same id keeps its slot and the user's choices.
    pub(crate) fn take_controls(&mut self, active: &mut Self) {
        for block in std::mem::take(&mut self.blocks) {
            let Block::Card(card) = block else {
                self.blocks.push(block);
                continue;
            };
            let slot = active
                .blocks
                .iter()
                .position(|b| matches!(b, Block::Card(c) if c.id == card.id));
            if card.controls() == 0 {
                if let Some(i) = slot {
                    active.blocks.remove(i);
                    active.values.remove(&card.id);
                }
                self.blocks.push(Block::Card(card));
            } else if let Some(i) = slot {
                if let Some(values) = active.values.get_mut(&card.id) {
                    values.reconcile(&card);
                }
                active.blocks[i] = Block::Card(card);
            } else if active.blocks.len() < 12 {
                active.blocks.push(Block::Card(card));
            } else {
                self.blocks.push(Block::Card(card));
            }
        }
        active.selected = active.selected.min(active.controls().saturating_sub(1));
        active.focused = active.focused();
    }

    pub fn controls(&self) -> usize {
        self.blocks
            .iter()
            .map(|b| match b {
                Block::Card(c) => c.controls(),
                _ => 0,
            })
            .sum()
    }
    pub fn reset_values(&mut self) {
        self.values.clear();
    }

    pub fn focused(&self) -> bool {
        self.focused && self.controls() > 0
    }
    pub fn focus(&mut self) {
        self.focused = self.controls() > 0;
    }

    // A response can contain several independent cards. Keep the draft in
    // display order, omitting controls the user has never accepted.
    fn reply(&self) -> String {
        self.blocks
            .iter()
            .filter_map(|block| {
                let Block::Card(c) = block else { return None };
                let values = self.values.get(&c.id)?;
                values.drafted.then(|| c.reply(values))
            })
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

#[cfg(test)]
mod tests;
