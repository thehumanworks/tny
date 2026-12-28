//! Local, read-only snapshots of completed commands in this conversation.
mod geometry;
mod render;
#[cfg(test)]
mod tests;

use crate::input::{Key, Pointer};
use std::{collections::VecDeque, sync::Arc};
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
        self.bytes += command.len() + output.len();
        self.entries.push_back(Arc::new(Run {
            command,
            status: single(status),
            ok,
            output: output.to_owned(),
        }));
        while self.entries.len() > 64 || self.bytes > 4 << 20 {
            let old = self.entries.pop_front().unwrap();
            self.bytes -= old.command.len() + old.output.len();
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
    focus: usize,
    offset: isize,
    width: usize,
    height: usize,
    layout: render::Layout,
    wing_origin: Option<(usize, usize)>,
}

type Pair = [Option<String>; 2];

fn lines(text: &str) -> Vec<String> {
    // Avoid allocating a separate string for every newline of pathological logs.
    let end = text.floor_char_boundary(256 * 1024);
    let mut lines = text[..end].lines();
    let mut rows: Vec<_> = lines
        .by_ref()
        .take(8192)
        .map(|s| single(&s.replace('\t', "    ")))
        .collect();
    if lines.next().is_some() || end < text.len() {
        rows.push("… preview truncated".into());
    }
    rows
}

// Bounded resynchronization. Match nearby intact lines before pairing replacements.
// Every input line appears once and in order, including repeated and empty lines.
fn align(mut a: &[String], mut b: &[String]) -> Vec<Pair> {
    let mut pairs = vec![];
    while let ([left, ..], [right, ..]) = (a, b) {
        if left != right {
            let next = |rows: &[String], target: &str| {
                rows.iter()
                    .take(32)
                    .position(|line| line == target)
                    .unwrap_or(usize::MAX)
            };
            let skip_left = next(a, right);
            let skip_right = next(b, left);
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
    pairs
}

impl Table {
    fn runs(&self) -> &[Arc<Run>] {
        &self.groups[self.group]
    }

    fn align(&mut self) {
        let runs = self.runs();
        let left = lines(&runs[0].output);
        self.pairs = align(&left, &lines(&runs[self.right].output));
        self.focus = self.pairs.iter().position(|[a, b]| a != b).unwrap_or(0);
        self.offset = 0;
        self.side = 1;
        self.layout = render::Layout::default();
        self.wing_origin = None;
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
                        self.focus = index;
                        self.offset = 0;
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
                    let baseline = self
                        .pairs
                        .iter()
                        .take(self.focus + 1)
                        .filter(|pair| pair[0].is_some())
                        .count();
                    self.right = next;
                    self.align();
                    if baseline > 0
                        && let Some((i, _)) = self
                            .pairs
                            .iter()
                            .enumerate()
                            .filter(|(_, pair)| pair[0].is_some())
                            .nth(baseline - 1)
                    {
                        self.focus = i;
                    }
                }
            }
            Key::Text(s) if s == " " => {
                self.side ^= 1;
                self.folded = true;
            }
            Key::Enter => self.folded = false,
            Key::Down | Key::Up => {
                let n = self.pairs.len();
                for step in 1..=n {
                    let delta = if *key == Key::Down { step } else { n - step };
                    let i = (self.focus + delta) % n;
                    if self.pairs[i][0] != self.pairs[i][1] {
                        self.focus = i;
                        self.offset = 0;
                        break;
                    }
                }
            }
            Key::Home => {
                self.focus = 0;
                self.offset = 0;
            }
            Key::End => {
                self.focus = self.pairs.len().saturating_sub(1);
                self.offset = 0;
            }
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
