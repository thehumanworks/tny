mod identity;
mod layout;
use identity::{Control, Item, Key, valid_id};
mod navigation;
mod reconcile;
mod records;
mod snapshot;
pub use reconcile::CardChange;
use reconcile::{Revision, Update};
pub(crate) use records::LiveFence;
pub mod tool;

use super::*;
pub(crate) use layout::bar;
pub use layout::{Hit, Layout};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

const MAX_CARDS: usize = 12;

pub const GUIDE: &str = concat!(
    "This chat renders interactive tny-ui cards. ",
    include_str!("card/guide.txt"),
    r#"Each tap prepares an editable draft. Only the user sends it. Use a fenced tny-ui block with one JSON object per line. Put the card id first, then the title and actionable controls early so people can interact as you continue. For a live update repeat the complete card with the same id and stable control ids. Omit only fields you intend to remove. Include only relevant fields.
~~~tny-ui
{"id":"time","title":"Build time · seconds","bars":[["Linux",9],["Mac",6]],"choices":[["Linux","Use Linux"],["Mac","Use Mac"]]}
{"id":"checks","title":"Build","accent":"mint","badge":"CI","metrics":[["Tests","41/42"]],"trend":[3,2,7],"progress":75,"steps":[["Compile","done"],["Test","active"],["Ship","pending"]],"text":"One failing test"}
{"id":"runs","title":"Recent runs","table":[["Name","Time"],["Test","2s"]]}
{"id":"setup","title":"Options","checks":[{"id":"lint","label":"Lint","checked":true},{"id":"test","label":"Tests","checked":false}],"slider":{"id":"jobs","name":"Workers","min":1,"max":8,"value":3},"choices":[{"id":"apply","label":"Use settings","reply":"Use these settings"}]}
~~~"#
);

#[derive(Debug, Deserialize, Serialize, Default, Copy, Clone)]
#[serde(rename_all = "lowercase")]
enum Accent {
    #[default]
    Sky,
    Mint,
    Lilac,
    Amber,
    Rose,
}

impl Accent {
    fn color(self) -> &'static str {
        match self {
            Self::Sky => SKY,
            Self::Mint => MINT,
            Self::Lilac => LILAC,
            Self::Amber => AMBER,
            Self::Rose => ROSE,
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Default)]
#[serde(rename_all = "lowercase")]
enum Density {
    #[default]
    Compact,
    Roomy,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Stage {
    Pending,
    Active,
    Done,
    Blocked,
}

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
    badge: String,
    accent: Accent,
    density: Density,
    steps: Vec<(String, Stage)>,
    text: String,
    metrics: Vec<(String, Cell)>,
    units: BTreeMap<String, String>,
    trend: Vec<Measure>,
    bars: Vec<(String, Measure)>,
    progress: Option<Measure>,
    table: Vec<Vec<Cell>>,
    slider: Option<Slider>,
    #[serde(alias = "checkboxes")]
    checks: Vec<Item<bool>>,
    choices: Vec<Item<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Slider {
    #[serde(skip)]
    track: Revision,
    #[serde(default, deserialize_with = "identity::explicit_id")]
    id: Option<String>,
    name: String,
    min: i32,
    max: i32,
    value: i32,
}

impl Card {
    fn validate(&self) -> anyhow::Result<()> {
        use anyhow::ensure;
        if let Some(Measure(p)) = self.progress {
            ensure!(document::valid_progress(p), "progress {p} is outside 0–100");
        }
        ensure!(
            self.controls() > 0
                || !self.title.trim().is_empty()
                || !self.text.trim().is_empty()
                || !self.metrics.is_empty()
                || !self.trend.is_empty()
                || !self.bars.is_empty()
                || !self.steps.is_empty()
                || self.progress.is_some()
                || !self.table.is_empty(),
            "a card needs visible content or controls"
        );
        ensure!(
            self.metrics
                .iter()
                .map(|(s, _)| s)
                .chain(self.bars.iter().map(|(s, _)| s))
                .all(|s| !s.trim().is_empty() && s.len() <= 512),
            "use short, nonempty labels"
        );
        ensure!(
            valid_id(&self.id)
                && self.title.len() <= 512
                && self.badge.len() <= 64
                && self.steps.len() <= 16
                && self
                    .steps
                    .iter()
                    .all(|(s, _)| !s.trim().is_empty() && s.len() <= 512)
                && self.text.len() <= 2048
                && self.metrics.len() <= 8
                && self.units.len() <= 8
                && self.units.values().all(|s| s.len() <= 32)
                && self.trend.len() <= 1024
                && self.bars.len() <= 16
                && self.choices.len() <= 9
                && self.checks.len() <= 16
                && self.unique()
                && self
                    .choices
                    .iter()
                    .all(|x| !x.value.trim().is_empty() && x.value.len() <= 512)
                && self.table.len() <= 24
                && self.table.iter().all(|r| (1..=8).contains(&r.len()))
                && self.slider.as_ref().is_none_or(|s| {
                    !s.name.trim().is_empty()
                        && s.name.len() <= 512
                        && s.min < s.max
                        && (s.min..=s.max).contains(&s.value)
                }),
            "card needs unique control IDs and labels, bounded fields and min ≤ value ≤ max with min < max"
        );
        Ok(())
    }
}

enum Block {
    Prose(String),
    Card(Box<Card>),
    #[cfg(feature = "terminal")]
    Preview(document::Document),
}

#[derive(Default)]
struct Values {
    // Keyboard arrows may preview a value before Enter puts it in the draft.
    slider: Option<i32>,
    draft_slider: Option<i32>,
    // Checks and choices commit on activation. An absent key is still a
    // model default and must never silently expand a human draft.
    checks: BTreeMap<Key, bool>,
    choice: Option<Key>,
}

impl Card {
    fn controls(&self) -> usize {
        self.choices.len() + self.checks.len() + usize::from(self.slider.is_some())
    }

    fn reply(&self, values: &Values) -> String {
        let mut parts = Vec::new();
        if let Some((slider, value)) = self.slider.as_ref().zip(values.draft_slider) {
            parts.push(format!("{} = {}", single(&slider.name), value));
        }
        if !self.checks.is_empty() {
            let labels = self
                .checks
                .iter()
                .filter(|x| values.checks.get(&x.key) == Some(&true))
                .map(|x| single(&x.label))
                .collect::<Vec<_>>();
            if !labels.is_empty() {
                parts.push(labels.join(", "));
            }
        }
        let detail = parts.join(" · ");
        if let Some(x) = self
            .choices
            .iter()
            .find(|x| values.choice.as_ref() == Some(&x.key))
        {
            let mut reply = single(&x.value);
            if !detail.is_empty() {
                reply.push_str(&format!(" ({detail})"));
            }
            reply
        } else {
            detail
        }
    }
}

// A tap or Enter remembers the target without capturing keyboard input.
// Lost is distinct from a fresh form: activation stays disarmed until the
// user explicitly navigates or taps a fresh target.
#[derive(Default, PartialEq, Eq)]
enum Focus {
    #[default]
    Initial,
    Active,
    Remembered,
    Lost,
}

#[derive(Default)]
pub struct Canvas {
    blocks: Vec<Block>,
    values: BTreeMap<String, Values>,
    selected: usize,
    focus: Focus,
    page: usize,
    revision: Revision,
    change: CardChange,
    provisional: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Next,
    Previous,
    First,
    Last,
    Left,
    Right,
    Accept,
    Toggle,
    Close,
}

impl Canvas {
    /// Install a full Markdown snapshot. While the source is incomplete, do
    /// not infer a deletion from a card which has yet to arrive. For append-only
    /// deltas use Stream instead, so previously parsed records are not replayed.
    pub fn update(&mut self, source: &str, complete: bool) {
        let mut blocks = Vec::new();
        let mut ids = BTreeMap::new();
        let mut prose = String::new();
        let mut provisional = None;
        let mut open: Option<(&str, bool)> = None;
        let mut object = String::new();
        let flush = |text: &mut String, blocks: &mut Vec<Block>| {
            if !text.is_empty() {
                blocks.push(Block::Prose(std::mem::take(text)));
            }
        };
        let mut lines = source.split_inclusive('\n').peekable();
        while let Some(raw) = lines.next() {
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
            if raw.trim().is_empty() {
                continue;
            }
            object.push_str(raw);
            if object.trim_end_matches(['\n', '\r']).len() <= records::LIMIT {
                let candidate = match Card::decode(&object) {
                    Ok(c) => {
                        if let Err(reason) = c.validate() {
                            if ids.contains_key(&c.id) {
                                self.change.notice = Some("Invalid card update ignored");
                            } else if self.slot(&c.id).is_some()
                                && self.provisional.as_ref() != Some(&c.id)
                            {
                                self.change.notice = Some("Invalid card update ignored");
                                return;
                            } else {
                                prose.push_str(&format!("Invalid card · {reason}\n"));
                            }
                            object.clear();
                            continue;
                        }
                        Some(c)
                    }
                    Err(e) if e.is_eof() => {
                        if !complete && lines.peek().is_none() {
                            records::prefix(&object, 0).filter(|c| {
                                if ids.contains_key(&c.id)
                                    || self.slot(&c.id).is_some()
                                        && self.provisional.as_ref() != Some(&c.id)
                                {
                                    return false;
                                }
                                provisional = Some(c.id.clone());
                                true
                            })
                        } else {
                            continue;
                        }
                    }
                    _ => None,
                };
                if let Some(c) = candidate
                    && (ids.len() < MAX_CARDS || ids.contains_key(&c.id))
                {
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
            }
            if !complete && !raw.ends_with('\n') {
                break;
            }
            prose.push_str(&object);
            object.clear();
        }
        if complete {
            prose.push_str(&object);
        }
        flush(&mut prose, &mut blocks);
        self.revise(
            blocks,
            if complete {
                Update::Snapshot
            } else {
                Update::Partial
            },
        );
        self.provisional = provisional;
    }

    fn retire(&mut self, id: &str) {
        self.revise(
            vec![Block::Card(Box::new(Card {
                id: id.into(),
                ..Card::default()
            }))],
            Update::Withdraw,
        );
    }

    pub(crate) fn has_blocks(&self) -> bool {
        !self.blocks.is_empty()
    }

    pub(crate) fn take_display(&mut self, other: &mut Self) {
        debug_assert!(self.blocks.is_empty() && other.controls() == 0);
        self.blocks = std::mem::take(&mut other.blocks);
    }

    fn card_count(&self) -> usize {
        self.blocks
            .iter()
            .filter(|b| matches!(b, Block::Card(_)))
            .count()
    }

    // Once a card is live, later prose cannot be committed to terminal
    // scrollback ahead of it. Keep source for reflow at the next width.
    pub(crate) fn append_prose(&mut self, source: &str) {
        if let Some(Block::Prose(text)) = self.blocks.last_mut() {
            text.push_str(source);
        } else {
            self.blocks.push(Block::Prose(source.to_owned()));
        }
    }

    #[cfg(feature = "terminal")]
    pub(crate) fn preview(&mut self, document: document::Document) {
        self.blocks.push(Block::Preview(document));
    }

    pub(crate) fn task(&mut self, label: &str, checked: bool, append: bool) -> bool {
        let label = inline::Text::parse(label).plain().to_owned();
        if label.trim().is_empty() || label.len() > 512 {
            return false;
        }
        if append
            && let Some(Block::Card(c)) = self.blocks.last_mut()
            && c.id.starts_with('\0')
            && c.checks.len() < 16
            && !c.checks.iter().any(|x| x.label == label)
        {
            c.checks.push(Item::compact(label, checked));
            return true;
        }
        if self.card_count() >= MAX_CARDS {
            return false;
        }
        // Earlier interactive cards may have retired. A vector index is no
        // longer guaranteed to be unique among the remaining task lists.
        let Some(id) = (0..MAX_CARDS)
            .map(|i| format!("\0{i}"))
            .find(|id| self.slot(id).is_none())
        else {
            return false;
        };
        self.blocks.push(Block::Card(Box::new(Card {
            id,
            title: "Checklist".into(),
            checks: vec![Item::compact(label, checked)],
            ..Card::default()
        })));
        true
    }

    pub(crate) fn control_ids(&self) -> impl Iterator<Item = &str> {
        self.blocks.iter().filter_map(|b| match b {
            Block::Card(c) if c.controls() > 0 => Some(c.id.as_str()),
            _ => None,
        })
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
        self.focus == Focus::Active && self.controls() > 0
    }
    /// A removed control cannot pass its next keystroke to its successor.
    pub fn focus_lost(&self) -> bool {
        self.focus == Focus::Lost
    }

    pub fn focus(&mut self) {
        if self.controls() > 0 {
            self.focus = Focus::Active;
        }
    }

    fn blur(&mut self) {
        if self.focus == Focus::Active {
            self.focus = Focus::Remembered;
        }
    }

    // A response can contain several independent cards. Keep the draft in
    // display order, omitting controls the user has never accepted.
    fn reply(&self) -> String {
        self.blocks
            .iter()
            .filter_map(|block| {
                let Block::Card(c) = block else { return None };
                self.values.get(&c.id).map(|values| c.reply(values))
            })
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

#[cfg(test)]
mod tests;
