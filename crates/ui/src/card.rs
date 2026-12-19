use super::*;
use serde::Deserialize;
use std::{borrow::Cow, collections::BTreeMap};

pub const GUIDE: &str = r#"When a comparison, decision or changing values are clearer visually, use a fenced tny-ui block. One JSON object per line. Reuse id for live updates. Use only the fields shown and omit unused ones. Put units in metric strings. Each bar is [short label, actual numeric value] in the same units. Never rescale the values.
~~~tny-ui
{"id":"build","title":"Builds","metrics":[["Tests","41/42"],["Time","8s"]],"trend":[3,2,7],"bars":[["Linux",9],["Mac",6]],"progress":75,"table":[["Name","Time"],["check","2s"]],"text":"One failing test","slider":{"name":"Workers","min":1,"max":8,"value":3},"choices":[["Retry","Retry the failed test"]]}
~~~
Choice values are plain draft replies, never commands. Keep ordinary answers in prose."#;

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
            && self.id.len() <= 64
            && self.title.len() <= 512
            && self.text.len() <= 2048
            && self.metrics.len() <= 8
            && self.units.len() <= 8
            && self.units.values().all(|s| s.len() <= 32)
            && self.trend.len() <= 1024
            && self.bars.len() <= 16
            && self.choices.len() <= 9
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
pub struct Canvas {
    blocks: Vec<Block>,
    values: BTreeMap<String, i32>,
    selected: usize,
    focused: bool,
}

pub enum Action {
    Next,
    Previous,
    Left,
    Right,
    Accept,
    Close,
}

fn bar(p: f64, width: usize) -> String {
    let lit = (p.clamp(0., 1.) * width as f64).round() as usize;
    let lit = lit.max(usize::from(p > 0. && width > 0));
    format!(
        "{MINT}{}{FAINT}{}{CLEAR}",
        "━".repeat(lit),
        "─".repeat(width - lit)
    )
}

fn spark(seq: &[Measure], width: usize) -> String {
    let low = seq.iter().map(|n| n.0).fold(f64::INFINITY, f64::min);
    let high = seq.iter().map(|n| n.0).fold(f64::NEG_INFINITY, f64::max);
    let n = seq.len().min(width);
    (0..n)
        .map(|i| {
            let j = i * (seq.len() - 1) / (n - 1).max(1);
            let level = if low == high {
                3
            } else {
                (7. * ((seq[j].0 - low) / (high - low))).round() as usize
            };
            ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'][level.min(7)]
        })
        .collect()
}

fn render_card(
    c: &Card,
    width: usize,
    value: Option<i32>,
    index: &mut usize,
    focus: Option<usize>,
) -> Vec<String> {
    let inner = width.saturating_sub(4).max(8);
    let title = clip(&c.title, inner - 1);
    let mut rows = vec![format!(
        "{FAINT}╭─ {SKY}{BOLD}{title}{CLEAR} {FAINT}{}╮{CLEAR}",
        "─".repeat(inner - title.width() - 1)
    )];
    let mut line = |s: String| {
        let space = " ".repeat(inner.saturating_sub(cells(&s)));
        rows.push(format!("{FAINT}│ {CLEAR}{s}{CLEAR}{space} {FAINT}│{CLEAR}"));
    };
    if focus.is_none() {
        if !c.metrics.is_empty() {
            let columns = (inner / 15).clamp(1, c.metrics.len());
            let w = inner / columns;
            for group in c.metrics.chunks(columns) {
                line(format!(
                    "{SOFT}{}",
                    group.iter().map(|(s, _)| pad(s, w)).collect::<String>()
                ));
                line(format!(
                    "{BOLD}{INK}{}",
                    group
                        .iter()
                        .map(|(name, v)| pad(&v.label(c.units.get(name)), w))
                        .collect::<String>()
                ));
            }
        }
        if !c.trend.is_empty() {
            line(format!("{LILAC}{}", spark(&c.trend, inner)));
        }
        if let Some(Measure(n)) = c.progress {
            let p = n.clamp(0., 100.);
            line(format!("{} {MINT}{p:>3.0}%", bar(p / 100., inner - 5)));
        }
        let max = c
            .bars
            .iter()
            .map(|(_, Measure(n))| n.abs())
            .fold(0f64, f64::max);
        let value_width = c
            .bars
            .iter()
            .map(|(_, Measure(n))| n.to_string().len())
            .max()
            .unwrap_or(0)
            .min((inner / 3).min(12));
        let w = c
            .bars
            .iter()
            .map(|(name, _)| name.width())
            .max()
            .unwrap_or(0)
            .min((inner / 3).min(18));
        for (name, Measure(n)) in &c.bars {
            let label = pad(name, w);
            let num = clip(&n.to_string(), value_width);
            line(format!(
                "{SOFT}{label} {} {INK}{num:>value_width$}",
                bar(
                    if max > 0. { n.abs() / max } else { 0. },
                    inner - w - value_width - 2
                )
            ));
        }
        let columns = c.table.iter().map(|r| r.len()).max().unwrap_or(0);
        if let Some(max) = (inner + 2).checked_div(columns) {
            for (i, row) in c.table.iter().enumerate() {
                let data: Vec<_> = row.iter().map(|s| s.label(None)).collect();
                let cells = if max < 6 {
                    clip(&data.join(" · "), inner)
                } else {
                    data.iter()
                        .map(|s| pad(s, max - 2))
                        .collect::<Vec<_>>()
                        .join("  ")
                };
                line(format!("{}{cells}", if i == 0 { SKY } else { INK }));
            }
        }
        if !c.text.is_empty() {
            for row in wrap(&c.text, inner) {
                line(row);
            }
        }
    }
    if let Some(s) = &c.slider {
        let v = value.unwrap_or(s.value);
        let f = (f64::from(v) - f64::from(s.min)) / (f64::from(s.max) - f64::from(s.min));
        let label = clip(&format!("{}  ‹ {v} ›", s.name), inner - 1);
        let color = if Some(*index) == focus { FOCUS } else { "" };
        line(format!(
            "{color}{AMBER}{label} {CLEAR}{}",
            bar(f, inner.saturating_sub(label.width() + 1))
        ));
        *index += 1;
    }
    for (label, _) in &c.choices {
        let mark = if Some(*index) == focus {
            format!("{FOCUS}{MINT}›")
        } else {
            format!("{PANEL}{SKY}○")
        };
        line(format!("{mark} {} ", clip(label, inner - 3)));
        *index += 1;
    }
    rows.push(format!("{FAINT}╰{}╯{CLEAR}", "─".repeat(inner + 2)));
    rows
}

impl Canvas {
    pub fn update(&mut self, source: &str, complete: bool) {
        let mut blocks = Vec::new();
        let mut ids = BTreeMap::new();
        let mut prose = String::new();
        let mut inside = false;
        let flush = |text: &mut String, blocks: &mut Vec<Block>| {
            if !text.is_empty() {
                blocks.push(Block::Prose(std::mem::take(text)));
            }
        };
        for raw in source.split_inclusive('\n') {
            let line = raw.trim();
            if matches!(line, "~~~tny-ui" | "```tny-ui") {
                inside = true;
                flush(&mut prose, &mut blocks);
                continue;
            }
            if inside && matches!(line, "~~~" | "```") {
                inside = false;
                flush(&mut prose, &mut blocks);
                continue;
            }
            if inside && (complete || raw.ends_with('\n')) {
                if raw.len() <= 32768
                    && let Ok(c) = serde_json::from_str::<Card>(line)
                    && c.valid()
                    && (ids.len() < 12 || ids.contains_key(&c.id))
                {
                    if let Some(s) = &c.slider
                        && let Some(v) = self.values.get_mut(&c.id)
                    {
                        *v = (*v).clamp(s.min, s.max);
                    }
                    flush(&mut prose, &mut blocks);
                    let i = ids.entry(c.id.clone()).or_insert(blocks.len());
                    if *i == blocks.len() {
                        blocks.push(Block::Card(Box::new(c)));
                    } else {
                        blocks[*i] = Block::Card(Box::new(c));
                    }
                } else {
                    prose.push_str(raw);
                }
            } else if !inside {
                prose.push_str(raw);
            }
        }
        flush(&mut prose, &mut blocks);
        self.blocks = blocks;
        self.selected = self.selected.min(self.controls().saturating_sub(1));
    }

    pub fn controls(&self) -> usize {
        self.blocks
            .iter()
            .map(|b| match b {
                Block::Card(c) => c.choices.len() + usize::from(c.slider.is_some()),
                _ => 0,
            })
            .sum()
    }
    pub fn focused(&self) -> bool {
        self.focused && self.controls() > 0
    }
    pub fn focus(&mut self) {
        self.focused = self.controls() > 0;
    }
    pub fn action(&mut self, action: Action) -> Option<String> {
        let n = self.controls();
        if n == 0 {
            return None;
        }
        match action {
            Action::Close => self.focused = false,
            Action::Next => self.selected = (self.selected + 1) % n,
            Action::Previous => self.selected = (self.selected + n - 1) % n,
            _ => {
                let mut idx = self.selected;
                for block in &self.blocks {
                    let Block::Card(c) = block else {
                        continue;
                    };
                    let mut context = String::new();
                    if let Some(s) = &c.slider {
                        let v = self.values.entry(c.id.clone()).or_insert(s.value);
                        if idx == 0 {
                            match action {
                                Action::Left => *v = v.saturating_sub(1).max(s.min),
                                Action::Right => *v = v.saturating_add(1).min(s.max),
                                Action::Accept => {
                                    self.focused = false;
                                    return Some(format!("{} = {v}", single(&s.name)));
                                }
                                _ => {}
                            }
                            return None;
                        }
                        context = format!(" ({} = {v})", single(&s.name));
                        idx -= 1;
                    }
                    if let Some((_, text)) = c.choices.get(idx) {
                        if matches!(action, Action::Accept) {
                            self.focused = false;
                            return Some(format!("{}{context}", single(text)));
                        }
                        break;
                    }
                    idx -= c.choices.len();
                }
            }
        }
        None
    }
    pub fn render(&self, width: usize) -> Vec<String> {
        self.viewport(width, usize::MAX)
    }

    pub fn viewport(&self, width: usize, height: usize) -> Vec<String> {
        let width = width.clamp(12, 4096);
        let mut cursor = 0usize;
        let mut rows = Vec::new();
        let mut i = 0;
        for b in &self.blocks {
            match b {
                Block::Prose(s) if !self.focused() => rows.extend(markdown(s, width)),
                Block::Card(c) => {
                    let begin = i;
                    let n = c.choices.len() + usize::from(c.slider.is_some());
                    if self.focused() && !(i..i + n).contains(&self.selected) {
                        i += n;
                        continue;
                    }
                    rows.extend(render_card(
                        c,
                        width,
                        self.values.get(&c.id).copied(),
                        &mut i,
                        self.focused().then_some(self.selected),
                    ));
                    if self.focused() {
                        cursor = 1 + self.selected - begin;
                    }
                }
                _ => {}
            }
        }
        if rows.len() > height {
            let start = cursor.saturating_sub(height / 2).min(rows.len() - height);
            rows.drain(..start);
            rows.truncate(height);
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_short_viewport_tracks_the_selected_control_and_stays_in_bounds() {
        let mut ui = Canvas::default();
        ui.update("~~~tny-ui\n{\"id\":\"one\",\"title\":\"Results\",\"metrics\":[[\"all\",\"6\"]],\"bars\":[[\"a\",0.1],[\"b\",202]],\"choices\":[[\"first\",\"one\"],[\"next\",\"two\"],[\"last\",\"three\"]]}\n~~~",true);
        for width in [12, 24, 81] {
            for row in ui.render(width) {
                assert_eq!(cells(&row), width, "{row}");
            }
        }
        ui.focus();
        ui.action(Action::Previous);
        let view = ui.viewport(24, 2);
        assert_eq!(view.len(), 2);
        assert!(view.join("").contains("last"));
        assert_eq!(ui.action(Action::Accept).as_deref(), Some("three"));
    }

    #[test]
    fn preserves_control_values_while_reconciling_stream() {
        let widget = r#"{"id":"x","title":"bad\u001b[2J","slider":{"name":"Jobs","min":1,"max":8,"value":2},"choices":[["Use","Continue"]]}"#;
        let mut ui = Canvas::default();
        let start = format!("Before\n~~~tny-ui\n{widget}\n");
        ui.update(&start, false);
        ui.focus();
        ui.action(Action::Right);
        ui.update(
            &format!("{start}{}\n~~~\nAfter", widget.replace("bad", "new")),
            true,
        );
        let view = ui.render(32).join("\n");
        assert!(view.contains("new?[2J") && !view.contains("bad") && !view.contains("\x1b[2J"));
        ui.action(Action::Next);
        assert_eq!(ui.action(Action::Accept).unwrap(), "Continue (Jobs = 3)");
        assert!(ui.render(60).join("\n").contains("After"));
    }
    #[test]
    fn quoted_chart_values_keep_the_controls_usable() {
        let mut ui = Canvas::default();
        let chart = r#"~~~tny-ui
{"id":"latency","title":"Latency on 50k files","metrics":[["Cold","37.96 ms"],["Cached median","0.09 ms"]],"bars":[["Cold","37.96"],["Cached median","0.09"],["Cached p95",0.12]],"progress":"100","trend":["3",2,1],"slider":{"name":"Workers","min":1,"max":6,"value":3},"choices":[["Rerun","Rerun test"]]}
~~~"#;
        ui.update(chart, true);
        let view = ui.render(72).join("\n");
        assert!(view.contains("╭─") && view.contains("100%") && view.contains("█▅▁"));
        assert_eq!(ui.controls(), 2);
        ui.focus();
        ui.action(Action::Right);
        ui.action(Action::Next);
        assert_eq!(
            ui.action(Action::Accept).as_deref(),
            Some("Rerun test (Workers = 4)")
        );
        for invalid in ["NaN", "inf", "1e9999", "37.96 ms", ""] {
            ui.update(
                &chart.replace(r#""37.96""#, &format!("\"{invalid}\"")),
                true,
            );
            assert_eq!(ui.controls(), 0);
        }
    }

    #[test]
    fn numeric_cells_keep_units_and_never_turn_into_actions() {
        let mut ui = Canvas::default();
        let chart = r#"~~~tny-ui
{"id":"search","metrics":[["Cold",39.92],["Warm",0.1],["P95","0.21 ms"]],"units":{"Cold":"ms","Warm":"ms","P95":"ms"},"table":[["Runs","First"],[6,39.92]],"bars":[["Cold","39.92"],["Warm","0.10"],["P95","0.21"]],"choices":[["Inspect","Inspect the run"]]}
~~~"#;
        ui.update(chart, true);
        let view = ui.render(80);
        let text = view.join("\n");
        for value in ["39.92 ms", "0.1 ms", "0.21 ms", "Runs", "First"] {
            assert!(text.contains(value), "{text}");
        }
        assert!(!text.contains("ms ms"));
        let lengths: Vec<_> = view
            .iter()
            .map(|s| s.matches('━').count())
            .filter(|n| *n > 0)
            .collect();
        assert_eq!(lengths.len(), 3);
        assert!(lengths[0] > lengths[1] && lengths[1] > 0);
        assert_eq!(
            ui.action(Action::Accept).as_deref(),
            Some("Inspect the run")
        );
        for invalid in [
            r#""run":"echo""#,
            r#""units":{"Warm":{"action":"run"}}"#,
            r#""metrics":[["Cold",false]]"#,
        ] {
            ui.update(
                &format!("~~~tny-ui\n{{\"id\":\"x\",{invalid},\"choices\":[[\"A\",\"B\"]]}}\n~~~"),
                true,
            );
            assert_eq!(ui.controls(), 0);
        }
    }

    #[test]
    fn unfinished_widgets_stay_hidden_and_invalid_data_falls_back_to_text() {
        let mut ui = Canvas::default();
        let s = "~~~tny-ui\n{\"id\":\"demo\",\"run\":\"echo\"}";
        ui.update(s, false);
        assert!(ui.render(80).is_empty());
        ui.update(s, true);
        assert!(ui.render(80)[0].contains("echo"));
        assert_eq!(ui.controls(), 0);
    }
}
