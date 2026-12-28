//! Local, read-only snapshots of completed commands in this conversation.
mod geometry;
mod render;
#[cfg(test)]
mod tests;

use crate::input::{Key, Pointer};
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};
use tny_ui::single;

#[derive(Default)]
pub(super) struct Runs {
    entries: VecDeque<Arc<Run>>,
    bytes: usize,
}

struct Run {
    command: String,
    status: String,
    ok: bool,
    output: String,
}

impl Runs {
    pub fn record(&mut self, command: String, status: &str, output: &str, ok: bool) {
        let status = single(status);
        self.bytes += command.len() + output.len() + status.len();
        self.entries.push_back(Arc::new(Run {
            command,
            status,
            ok,
            output: output.to_owned(),
        }));
        while self.entries.len() > 64 || self.bytes > 4 << 20 {
            let old = self.entries.pop_front().unwrap();
            self.bytes -= old.command.len() + old.output.len() + old.status.len();
        }
    }

    pub fn repeated(&self) -> bool {
        let mut seen = std::collections::HashSet::new();
        self.entries
            .iter()
            .rev()
            .any(|run| !seen.insert(&run.command))
    }

    pub fn open(&self) -> Option<Table> {
        // Most recently completed command first. Freeze both the order and the
        // operands, even if a worker finishes another run while we inspect them.
        let mut groups: Vec<Vec<Arc<Run>>> = vec![];
        for run in self.entries.iter().rev() {
            if let Some(group) = groups.iter_mut().find(|g| g[0].command == run.command) {
                group.push(run.clone());
            } else {
                groups.push(vec![run.clone()]);
            }
        }
        groups.retain(|g| g.len() > 1);
        for group in &mut groups {
            group.reverse();
        }
        let right = groups.first()?.len() - 1;
        let mut table = Table {
            groups,
            group: 0,
            right,
            side: 1,
            folded: false,
            pairs: vec![],
            changes: vec![],
            blocks: vec![],
            compact: true,
            partial: false,
            map: render::Map::default(),
            focus: 0,
            offset: 0,
            width: 0,
            height: 0,
            layout: render::Layout::default(),
            wing_origin: None,
        };
        table.align();
        Some(table)
    }
}

pub(super) struct Table {
    groups: Vec<Vec<Arc<Run>>>,
    group: usize,
    right: usize,
    side: usize,
    folded: bool,
    pairs: Vec<Pair>,
    changes: Vec<usize>,
    blocks: Vec<usize>,
    compact: bool,
    partial: bool,
    map: render::Map,
    focus: usize,
    offset: isize,
    width: usize,
    height: usize,
    layout: render::Layout,
    wing_origin: Option<(usize, usize)>,
}

type Pair = [Option<String>; 2];

fn preview(text: &str) -> (Vec<String>, bool) {
    // A compiler's final diagnostic often matters more than its startup log.
    const BYTES: usize = 256 * 1024;
    const LINES: usize = 8192;
    let clean = |s: &str| single(&s.replace('\t', "    "));
    if text.len() <= BYTES && text.lines().nth(LINES).is_none() {
        return (text.lines().map(clean).collect(), false);
    }
    let (head, tail) = if text.len() > BYTES {
        (
            &text[..text.floor_char_boundary(BYTES / 2)],
            &text[text.ceil_char_boundary(text.len() - BYTES / 2)..],
        )
    } else {
        (text, text)
    };
    let mut rows: Vec<_> = head.lines().take(LINES / 2).map(clean).collect();
    rows.push("… middle omitted …".into());
    let after = rows.len();
    rows.extend(tail.lines().rev().take(LINES / 2).map(clean));
    rows[after..].reverse();
    (rows, true)
}

// One patience-diff pass gives us stable landmarks even across large insertions.
// Keep the gaps bounded instead of recursively partitioning pathological logs.
fn anchors(a: &[String], b: &[String]) -> Vec<(usize, usize)> {
    fn unique(lines: &[String]) -> HashMap<&str, Option<usize>> {
        let mut positions = HashMap::new();
        for (i, line) in lines.iter().enumerate() {
            positions
                .entry(line.as_str())
                .and_modify(|pos| *pos = None)
                .or_insert(Some(i));
        }
        positions
    }
    let left = unique(a);
    let right = unique(b);
    // tails[k] ends the increasing chain of length k+1 with the lowest B index.
    let mut tails: Vec<(usize, usize)> = vec![];
    let mut previous = vec![None; a.len()];
    for (i, line) in a.iter().enumerate() {
        let Some(&Some(j)) = right.get(line.as_str()) else {
            continue;
        };
        if left[line.as_str()].is_none() {
            continue;
        }
        let k = tails.partition_point(|&(_, column)| column < j);
        if k > 0 {
            previous[i] = Some(tails[k - 1]);
        }
        if k == tails.len() {
            tails.push((i, j));
        } else {
            tails[k] = (i, j);
        }
    }
    let mut chain = Vec::with_capacity(tails.len());
    let mut end = tails.pop();
    while let Some(pair) = end {
        chain.push(pair);
        end = previous[pair.0];
    }
    chain.reverse();
    chain
}

fn align(a: &[String], b: &[String]) -> Vec<Pair> {
    let mut pairs = vec![];
    let (mut left, mut right) = (0, 0);
    for (i, j) in anchors(a, b) {
        gap(&mut pairs, &a[left..i], &b[right..j]);
        pairs.push([Some(a[i].clone()), Some(b[j].clone())]);
        left = i + 1;
        right = j + 1;
    }
    gap(&mut pairs, &a[left..], &b[right..]);
    pairs
}

// Match shared edges and nearby intact lines before pairing replacements.
fn gap(pairs: &mut Vec<Pair>, a: &[String], b: &[String]) {
    let suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (mut a, tail) = a.split_at(a.len() - suffix);
    let mut b = &b[..b.len() - suffix];
    while let ([left, ..], [right, ..]) = (a, b) {
        if left != right {
            let next = |rows: &[String], other: &[String]| {
                rows.iter()
                    .take(32)
                    .position(|line| line == &other[0])
                    // A long insertion can end in a repeated line with no
                    // unique anchor. Check its distance from the far edge too.
                    .or_else(|| {
                        let offset = rows.len().checked_sub(other.len())?;
                        (rows[offset] == other[0]).then_some(offset)
                    })
                    .unwrap_or(usize::MAX)
            };
            let skip_left = next(a, b);
            let skip_right = next(b, a);
            if skip_left < skip_right {
                pairs.push([Some(left.clone()), None]);
                a = &a[1..];
                continue;
            }
            if skip_right < skip_left {
                pairs.push([None, Some(right.clone())]);
                b = &b[1..];
                continue;
            }
        }
        pairs.push([Some(left.clone()), Some(right.clone())]);
        a = &a[1..];
        b = &b[1..];
    }
    pairs.extend(a.iter().map(|s| [Some(s.clone()), None]));
    pairs.extend(b.iter().map(|s| [None, Some(s.clone())]));
    pairs.extend(tail.iter().map(|s| [Some(s.clone()), Some(s.clone())]));
}

impl Table {
    fn runs(&self) -> &[Arc<Run>] {
        &self.groups[self.group]
    }

    fn align(&mut self) {
        let runs = self.runs();
        let (left, partial_left) = preview(&runs[0].output);
        let (right, partial_right) = preview(&runs[self.right].output);
        self.partial = partial_left || partial_right;
        self.pairs = align(&left, &right);
        self.changes.clear();
        self.blocks.clear();
        for (i, [a, b]) in self.pairs.iter().enumerate() {
            if a != b {
                if self.changes.last().is_none_or(|&last| last + 1 != i) {
                    self.blocks.push(i);
                }
                self.changes.push(i);
            }
        }
        self.map = render::Map::measure(self);
        self.side = 1;
        self.select(self.changes.first().copied().unwrap_or(0));
        self.layout = render::Layout::default();
        self.wing_origin = None;
    }

    fn select(&mut self, index: usize) {
        self.focus = index;
        self.offset = 0;
        if let Some(pair) = self.pairs.get(index)
            && pair[self.side].is_none()
        {
            self.side ^= 1;
        }
    }

    fn jump(&mut self, by_block: bool, forward: bool) {
        let stops = if by_block {
            &self.blocks
        } else {
            &self.changes
        };
        if stops.is_empty() {
            return;
        }
        let next = if forward {
            stops.partition_point(|&i| i <= self.focus) % stops.len()
        } else {
            let before = stops.partition_point(|&i| i < self.focus);
            before.checked_sub(1).unwrap_or(stops.len() - 1)
        };
        self.select(stops[next]);
    }

    fn split(&self) -> bool {
        self.width >= 83 && !self.folded
    }

    pub fn navigate(&mut self, key: &Key) {
        match key {
            Key::Pointer(Pointer::Down, x, y) => {
                if let Some((left, top)) = self.wing_origin
                    && (left..left + 33).contains(x)
                    && (top..top + 5).contains(y)
                    && tny_ui::input::size() == (self.width + 1, self.height)
                {
                    let band = self.band(y - top);
                    if let Some(index) = band
                        .into_iter()
                        .find(|&i| self.pairs[i][0] != self.pairs[i][1])
                    {
                        self.select(index);
                    }
                }
            }
            Key::Tab | Key::BackTab => {
                let count = self.groups.len();
                self.group = (self.group + if *key == Key::Tab { 1 } else { count - 1 }) % count;
                self.right = self.runs().len() - 1;
                self.align();
            }
            Key::Left | Key::Right => {
                let next = if *key == Key::Right {
                    (self.right + 1).min(self.runs().len() - 1)
                } else {
                    self.right.saturating_sub(1).max(1)
                };
                if next != self.right {
                    // Remember both the A line and the offset into an insertion
                    // after it. A leading insertion has no preceding A line.
                    let selected = self.pairs.iter().take(self.focus + 1);
                    let baseline = selected.clone().filter(|pair| pair[0].is_some()).count();
                    let inserted = selected.rev().take_while(|pair| pair[0].is_none()).count();
                    self.right = next;
                    self.align();
                    if baseline > 0 || inserted > 0 {
                        let start = self
                            .pairs
                            .iter()
                            .enumerate()
                            .filter(|(_, pair)| pair[0].is_some())
                            .take(baseline)
                            .last()
                            .map_or(0, |(i, _)| i + 1);
                        let available = self.pairs[start..]
                            .iter()
                            .take(inserted)
                            .take_while(|pair| pair[0].is_none())
                            .count();
                        self.select((start + available).saturating_sub(1));
                    }
                }
            }
            Key::Text(s) if s == " " => {
                self.side ^= 1;
                self.folded = true;
            }
            Key::Enter => self.folded = false,
            Key::Down | Key::Up => self.jump(false, *key == Key::Down),
            Key::Text(s) if s == "[" || s == "]" => self.jump(true, s == "]"),
            Key::Text(s) if s == "f" => {
                self.compact = !self.compact;
                self.offset = 0;
            }
            Key::Home => self.select(0),
            Key::End => self.select(self.pairs.len().saturating_sub(1)),
            Key::WheelDown | Key::PageDown => self.offset = self.offset.saturating_add(3),
            Key::WheelUp | Key::PageUp => self.offset = self.offset.saturating_sub(3),
            _ => {}
        }
    }

    fn band(&self, i: usize) -> std::ops::Range<usize> {
        let count = self.pairs.len();
        geometry::boundary(i, count)..geometry::boundary(i + 1, count)
    }
}
