use super::{Pair, Run, Table, geometry};
use tny_ui::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const COLORS: [&str; 2] = [LILAC, MINT];

#[derive(Default)]
pub(super) struct Map {
    widths: [[usize; 2]; 5],
    changed: [bool; 5],
    peak: usize,
}

impl Map {
    // Measure the full log once per comparison, never on a cursor move.
    pub(super) fn measure(table: &Table) -> Self {
        let mut map = Self {
            peak: 1,
            ..Self::default()
        };
        for band in 0..5 {
            for pair in &table.pairs[table.band(band)] {
                map.changed[band] |= pair[0] != pair[1];
                for (side, line) in pair.iter().enumerate() {
                    if let Some(line) = line {
                        let width = line.width();
                        map.widths[band][side] = map.widths[band][side].max(width);
                        map.peak = map.peak.max(width);
                    }
                }
            }
        }
        map
    }
}

struct Row {
    index: usize,
    lines: [String; 2],
    hidden: usize,
}

#[derive(Default)]
pub(super) struct Layout {
    width: usize,
    compact: bool,
    gaps: bool,
    rows: Vec<Row>,
    anchors: Vec<usize>,
}

impl Layout {
    fn reflow(&mut self, pairs: &[Pair], width: usize, compact: bool) {
        if self.width == width && self.compact == compact {
            return;
        }
        self.width = width;
        self.compact = compact;
        self.gaps = false;
        self.rows.clear();
        self.anchors.clear();
        // Retain two lines on either edge of a folded span. Every hidden
        // source line maps to its seam, so switching runs keeps a valid anchor.
        let mut end = 0;
        for group in pairs.chunk_by(|a, b| (a[0] == a[1]) == (b[0] == b[1])) {
            let start = end;
            end += group.len();
            let fold = group.len() >= 7 && group[0][0] == group[0][1] && group.len() != pairs.len();
            self.gaps |= fold;
            if fold && compact {
                self.append(&group[..2]);
                let hidden = group.len() - 4;
                self.anchors.resize(end - 2, self.rows.len());
                self.rows.push(Row {
                    index: start + 2,
                    lines: Default::default(),
                    hidden,
                });
                self.append(&group[group.len() - 2..]);
            } else {
                self.append(group);
            }
        }
    }

    fn append(&mut self, pairs: &[Pair]) {
        for pair in pairs {
            let (left, a) = pane(pair, 0, self.width);
            let (right, b) = pane(pair, 1, self.width);
            let index = self.anchors.len();
            self.anchors.push(self.rows.len() + a.or(b).unwrap_or(0));
            let mut left = left.into_iter();
            let mut right = right.into_iter();
            for _ in 0..left.len().max(right.len()) {
                self.rows.push(Row {
                    index,
                    hidden: 0,
                    lines: [
                        left.next().unwrap_or_default(),
                        right.next().unwrap_or_default(),
                    ],
                });
            }
        }
    }
}

fn status(run: &Run) -> String {
    let mark = if run.ok {
        format!("{MINT}✓")
    } else {
        format!("{ROSE}!")
    };
    format!("{mark} {}{CLEAR}", clip(&run.status, 10))
}

fn compact_status(a: &Run, b: &Run, width: usize) -> String {
    let mark = |run: &Run| if run.ok { '✓' } else { '!' };
    let (left, right) = a
        .status
        .strip_prefix("exit: ")
        .zip(b.status.strip_prefix("exit: "))
        .unwrap_or((&a.status, &b.status));
    let codes = left.width() + right.width();
    if codes + 5 <= width {
        format!("A{}{left} B{}{right}", mark(a), mark(b))
    } else if left != right && codes < width {
        format!("{left}→{right}")
    } else if a.ok != b.ok {
        format!("{}→{}", mark(a), mark(b))
    } else {
        "Δrc".into()
    }
}

// Keep individual measurements intact when only values changed. Unicode
// word boundaries keep decimal separators and attached units with the value.
fn measurements(text: &str, other: &str) -> Option<Vec<std::ops::Range<usize>>> {
    let mut spans = Vec::new();
    let mut peers = other.split_word_bounds();
    for (start, word) in text.split_word_bound_indices() {
        let peer = peers.next()?;
        if word == peer {
            continue;
        }
        if !word.starts_with(char::is_numeric) || !peer.starts_with(char::is_numeric) {
            return None;
        }
        spans.push(start..start + word.len());
    }
    peers.next().is_none().then_some(spans)
}

fn span(text: &str, other: &str) -> std::ops::Range<usize> {
    let common = text
        .graphemes(true)
        .zip(other.graphemes(true))
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len())
        .sum::<usize>();
    let tail = text[common..]
        .graphemes(true)
        .rev()
        .zip(other[common..].graphemes(true).rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len())
        .sum::<usize>();
    common..text.len() - tail
}

fn pane(pair: &Pair, side: usize, width: usize) -> (Vec<String>, Option<usize>) {
    let Some(line) = &pair[side] else {
        return (vec![format!("{FAINT}·{CLEAR}")], None);
    };
    let color = COLORS[side];
    let changed = pair[0] != pair[1];
    let mut ranges = if changed {
        let other = pair[1 - side].as_deref().unwrap_or_default();
        measurements(line, other).unwrap_or_else(|| std::iter::once(span(line, other)).collect())
    } else {
        Vec::new()
    }
    .into_iter()
    .peekable();
    let normal = if changed { INK } else { SOFT };
    let mut row = normal.to_owned();
    let mut used = 0;
    let mut rows = vec![];
    let mut highlighted = false;
    let mut anchor = None;
    for (i, cluster) in line.grapheme_indices(true) {
        let len = cluster.width();
        if used + len > width {
            row.push_str(CLEAR);
            rows.push(row);
            row = normal.to_owned();
            used = 0;
            highlighted = false;
        }
        while ranges.next_if(|range| range.end <= i).is_some() {}
        if ranges.peek().is_some_and(|range| range.contains(&i)) != highlighted {
            highlighted = !highlighted;
            if highlighted {
                anchor.get_or_insert(rows.len());
                row.push_str(&format!("{color}{BOLD}\x1b[7m"));
            } else {
                row.push_str(CLEAR);
                row.push_str(normal);
            }
        }
        row.push_str(cluster);
        used += len;
    }
    row.push_str(CLEAR);
    rows.push(row);
    (rows, anchor)
}

fn center(text: &str, width: usize) -> String {
    let gap = width.saturating_sub(cells(text));
    format!("{}{text}{}", " ".repeat(gap / 2), " ".repeat(gap - gap / 2))
}

fn folio(run: usize, side: usize, status: String) -> Vec<String> {
    let digits = [
        ["▛▀▜", "▌ ▐", "▙▄▟"],
        [" ▟ ", " ▐ ", "▄▟▄"],
        ["▀▀▜", "▛▀▀", "▙▄▄"],
        ["▀▀▜", " ▀▜", "▄▄▟"],
        ["▌ ▐", "▙▄▟", "  ▐"],
        ["▛▀▀", "▀▀▜", "▄▄▟"],
        ["▛▀▀", "▛▀▜", "▙▄▟"],
        ["▀▀▜", "  ▐", "  ▐"],
        ["▛▀▜", "▛▀▜", "▙▄▟"],
        ["▛▀▜", "▀▀▜", "▄▄▟"],
    ];
    let mut rows = vec![String::new()];
    for (a, b) in digits[run / 10].into_iter().zip(digits[run % 10]) {
        rows.push(format!("{}{a} {b}{CLEAR}", COLORS[side]));
    }
    let name = if side == 0 { "A" } else { "B" };
    rows.push(format!("{}{name}  {status}", COLORS[side]));
    rows
}

impl Table {
    // The five veins partition the aligned output. An eyespot marks a changed
    // band, a diamond the current line. Its position encodes relative line width.
    fn wings(&self) -> Vec<String> {
        let left = [
            " ▄▟█████▄▄    ╲",
            " ▜██░░░░░▀█▄   ",
            "  ▀██▄▄░░░░▀██▄",
            "     ▄█░░░░▄█▀ ",
            "    ▀█▀▀▀▀     ",
        ];
        let right = [
            "╱    ▄▄█████▙▄ ",
            "   ▄█▀░░░░░██▛ ",
            "▄██▀░░░░▄▄██▀  ",
            " ▀█▄░░░░█▄     ",
            "     ▀▀▀▀█▀    ",
        ];
        let body = ["   ", "╲●╱", "▐█▌", " ▉ ", " ▀ "];
        (0..5)
            .map(|i| {
                let selected = self.band(i).contains(&self.focus);
                let changed = self.map.changed[i];
                let wing = |side: usize, outline: &str| {
                    let width = self.map.widths[i][side];
                    let ink = COLORS[side];
                    let outer = if changed { ink } else { FAINT };
                    let mut result = format!("{outer}{outline}");
                    if changed {
                        let spot = if selected { "◆" } else { "●" };
                        let (inner, outer_edge) = [(7, 11), (5, 11), (2, 10), (4, 8), (6, 9)][i];
                        let pos = inner + width * (outer_edge - inner) / self.map.peak;
                        let at = if side == 0 { 14 - pos } else { pos };
                        let mut indexes = outline.char_indices().skip(at);
                        let start = indexes.next().unwrap().0;
                        let end = indexes.next().unwrap().0;
                        result.replace_range(
                            outer.len() + start..outer.len() + end,
                            &format!("{AMBER}{spot}{outer}"),
                        );
                    }
                    result
                };
                let spine = if selected { AMBER } else { SKY };
                format!(
                    "{}{spine}{}{}{CLEAR}",
                    wing(0, left[i]),
                    body[i],
                    wing(1, right[i])
                )
            })
            .collect()
    }

    fn heading(&self, height: usize) -> Vec<String> {
        let width = self.width;
        let runs = self.runs();
        let changes = self.changes.len();
        let status_changed =
            runs[0].status != runs[self.right].status || runs[0].ok != runs[self.right].ok;
        let hidden = changes == 0 && !status_changed && runs[0].output != runs[self.right].output;
        let compact = height < 6 || width < 32;
        let summary = width >= 32 && height >= 10;
        let both = "partial · hidden diff";
        let mut warning = match (self.partial, hidden && !summary) {
            (true, true) if width >= both.width() => both,
            (true, true) => "partial ≠",
            (true, false) => "partial",
            (false, true) => "hidden diff",
            (false, false) => "",
        }
        .to_owned();
        if compact && status_changed {
            if !warning.is_empty() {
                warning.push(' ');
            }
            let available = width.saturating_sub(warning.width());
            warning.push_str(&compact_status(&runs[0], &runs[self.right], available));
        }
        let title = if width >= 56 {
            format!("{MINT}▞{SKY}▚ {INK}{BOLD}Light Table{CLEAR}   ")
        } else {
            String::new()
        };
        let note = if warning.is_empty() {
            String::new()
        } else {
            format!("  {AMBER}{warning}{CLEAR}")
        };
        let space = width.saturating_sub(4 + cells(&title) + cells(&note));
        let heading = if space < 2 {
            center(&format!("{AMBER}{}{CLEAR}", clip(&warning, width)), width)
        } else {
            let command = clip(&runs[0].command, space);
            format!(" {title}{SKY}›{CLEAR} {BOLD}{command}{CLEAR}{note}")
        };
        let mut rows = vec![heading];
        if compact {
            return rows;
        }
        let mut label = match changes {
            0 if status_changed => "Status changed".to_string(),
            0 if hidden => "Hidden difference".to_string(),
            0 => "Same preview".to_string(),
            1 => "1 changed line".to_string(),
            n => format!("{n} changed lines"),
        };
        let right = self.right + 1;
        let first = status(&runs[0]);
        let last = status(&runs[self.right]);
        if width >= 67 && height >= 16 {
            if self.blocks.len() > 1 && width >= 82 {
                let current = self.blocks.partition_point(|&i| i <= self.focus);
                if current > 0 {
                    label.push_str(&format!("  ·  block {current}/{}", self.blocks.len()));
                }
            }
            let map = self.wings();
            let margin = (width - cells(&map[0])) / 2;
            let left = folio(1, 0, first);
            let right = folio(right, 1, last);
            for (i, line) in map.iter().enumerate() {
                rows.push(format!(
                    "{}{line}{}",
                    center(&left[i], margin),
                    center(&right[i], margin)
                ));
            }
            let mut strip = String::new();
            if runs.len() * 3 + 16 + cells(&label) <= width {
                for (i, run) in runs.iter().enumerate() {
                    if i > 0 {
                        strip.push_str(&format!("{FAINT}──"));
                    }
                    strip.push_str(if run.ok { MINT } else { ROSE });
                    strip.push(if i == self.right { '◆' } else { '●' });
                }
            }
            rows.push(center(
                &format!(
                    "{strip}  {SOFT}{} runs  {FAINT}·{CLEAR}  {SKY}{label}{CLEAR}",
                    runs.len()
                ),
                width,
            ));
        } else {
            rows.push(center(
                &format!("{LILAC}A{CLEAR} {first}   {MINT}B{CLEAR} {last}"),
                width,
            ));
            if height >= 15 && width >= 33 {
                rows.extend(self.wings().iter().map(|line| center(line, width)));
            }
            if summary {
                rows.push(center(
                    &format!("{SOFT}{right}/{}  ·  {label}{CLEAR}", runs.len()),
                    width,
                ));
            }
        }
        rows
    }

    pub fn rows(&mut self, width: usize, height: usize) -> Vec<String> {
        if self.width != width || self.height != height {
            self.offset = 0;
        }
        self.width = width;
        self.height = height;
        self.wing_origin = if width >= 67 && height >= 16 {
            Some(((width - 33) / 2, 1))
        } else if width >= 33 && height >= 15 {
            Some(((width - 33) / 2, 2))
        } else {
            None
        };
        let split = self.split();
        let mut rows = self.heading(height);
        let gutter = if split { 5 } else { 3 };
        let pane_width = if split { (width - 3) / 2 } else { width };
        let text_width = pane_width - gutter;
        if height >= 8 {
            let rule = format!("{FAINT}{}{CLEAR}", "─".repeat(pane_width));
            rows.push(if split {
                format!("{rule}{FAINT}─┬─{CLEAR}{rule}")
            } else {
                let name = if self.side == 0 { " A " } else { " B " };
                format!(
                    "{}{BOLD}{name}{CLEAR}{FAINT}{}{CLEAR}",
                    COLORS[self.side],
                    "─".repeat(width - 3)
                )
            });
        }
        let visible = height - rows.len() - 1;
        self.layout.reflow(&self.pairs, text_width, self.compact);
        let body = &self.layout.rows;
        let anchor = self
            .layout
            .anchors
            .get(self.focus)
            .copied()
            .unwrap_or_default();
        let start = geometry::origin(anchor, visible, body.len().max(1));
        let top = start
            .saturating_add_signed(self.offset)
            .min(body.len().saturating_sub(visible));
        self.offset = top as isize - start as isize;
        for (row, item) in body.iter().enumerate().skip(top).take(visible) {
            if item.hidden > 0 {
                let text = clip(&format!("⋯  {} unchanged  ·  f expand", item.hidden), width);
                rows.push(center(&format!("{SOFT}{text}{CLEAR}"), width));
                continue;
            }
            let pair = &self.pairs[item.index];
            let continued = row > 0 && body[row - 1].index == item.index;
            let column = |side: usize| {
                let text = &item.lines[side];
                let marker =
                    if pair[side].is_none() || pair[0] == pair[1] || (continued && row != anchor) {
                        " "
                    } else if side == 0 {
                        "−"
                    } else {
                        "+"
                    };
                let color = if row == anchor { AMBER } else { COLORS[side] };
                let prefix = if split {
                    let pointer = if row == anchor && pair[0] != pair[1] {
                        "›"
                    } else {
                        " "
                    };
                    format!("{color}{pointer} {marker}{CLEAR}  ")
                } else {
                    format!(" {color}{marker}{CLEAR} ")
                };
                format!("{prefix}{text}")
            };
            if split {
                let left = column(0);
                let gap = " ".repeat(pane_width.saturating_sub(cells(&left)));
                rows.push(format!("{left}{gap} {FAINT}│{CLEAR} {}", column(1)));
            } else {
                rows.push(column(self.side));
            }
        }
        rows.resize(height - 1, String::new());
        let mut hints = if width < 44 && self.blocks.len() > 1 {
            vec!["space flip", "↑↓", "esc"]
        } else {
            vec!["space flip", "↑↓ change", "esc"]
        };
        if self.blocks.len() > 1 {
            hints.push("[] block");
        }
        if self.layout.gaps {
            hints.push(if self.compact { "f expand" } else { "f fold" });
        }
        if self.runs().len() > 2 {
            hints.push("←→ run");
        }
        if self.groups.len() > 1 {
            hints.push("tab command");
        }
        if self.folded && width >= 83 {
            hints.push("enter split");
        }
        hints.push("pgup/dn scroll");
        let mut hint = String::new();
        for key in hints {
            if cells(&hint) + key.width() + 4 <= width {
                if !hint.is_empty() {
                    hint.push_str(" · ");
                }
                hint.push_str(key);
            }
        }
        rows.push(format!(" {SOFT}{hint}{CLEAR}"));
        rows
    }
}
