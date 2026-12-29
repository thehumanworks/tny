use crate::input::Key;
use std::{collections::VecDeque, sync::Arc};
use tny_ui::{CLEAR, CopyButton, Layout, MINT, SOFT, Section, cells, clip};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Entry {
    pub text: String,
    pub copies: Vec<CopyButton>,
    pub section: Option<Section>,
}

impl Entry {
    pub fn bytes(&self) -> usize {
        self.text.len() + self.copies.iter().map(|b| b.text.len()).sum::<usize>()
    }
}

#[derive(Clone)]
struct Line {
    text: Arc<str>,
    copies: Vec<CopyButton>,
    section: Option<Section>,
}

// The terminal keeps its own scrollback. This bounded copy supports keys that
// tmux or a terminal forwards to Tiny instead of scrolling its own history.
#[derive(Default)]
pub struct History {
    lines: VecDeque<Line>,
    bytes: usize,
}

impl History {
    pub fn push(&mut self, text: &str, mut copies: Vec<CopyButton>, section: Option<Section>) {
        // A Kitty transmission must never be replayed as a control sequence.
        let text = if text.starts_with("\x1b_G") {
            " ◈ image"
        } else {
            text
        };
        // Side-by-side components are placed in column order.
        copies.sort_by_key(|button| button.row);
        let mut copies = copies.into_iter().peekable();
        for (row, line) in text.split('\n').enumerate() {
            let mut buttons = Vec::new();
            while let Some(button) = copies.next_if(|b| b.row == row) {
                self.bytes += button.text.len();
                buttons.push(button);
            }
            self.bytes += line.len();
            self.lines.push_back(Line {
                text: Arc::from(line),
                copies: buttons,
                section: section.clone(),
            });
            while self.bytes > 8 << 20 || self.lines.len() > 16384 {
                let old = self.lines.pop_front().unwrap();
                self.bytes -=
                    old.text.len() + old.copies.iter().map(|b| b.text.len()).sum::<usize>();
            }
        }
    }

    pub fn has_buttons(&self, height: usize) -> bool {
        self.lines
            .iter()
            .rev()
            .take(height)
            .any(|line| !line.copies.is_empty())
    }

    fn layout(&self, width: usize, visible: usize, skip: usize) -> Reader {
        let mut reader = Reader {
            source: self.lines.iter().skip(skip).cloned().collect(),
            width: 0,
            lines: Vec::new(),
            top: 0,
            live: 0,
            restore: String::new(),
            expanded: None,
            notice: None,
        };
        reader.layout(width);
        reader.top = reader.lines.len().saturating_sub(visible);
        reader.live = reader.top;
        reader
    }

    // A fullscreen card needs at most one pane of preceding context. Each
    // source line occupies at least one row, even after reflow.
    pub fn tail(&self, width: usize, visible: usize) -> Vec<String> {
        let reader = self.layout(width, visible, self.lines.len().saturating_sub(visible));
        reader.lines[reader.top..]
            .iter()
            .map(|(_, line)| line.to_string())
            .collect()
    }

    pub fn reader(&self, width: usize, visible: usize) -> Reader {
        let mut reader = self.layout(width, visible, 0);
        for (_, line) in &reader.lines[reader.top..] {
            reader.restore.push_str(line);
            reader.restore.push_str(CLEAR);
            reader.restore.push_str("\r\n");
        }
        reader
    }
}

pub struct Reader {
    source: VecDeque<Line>,
    width: usize,
    lines: Vec<(usize, Arc<str>)>,
    top: usize,
    // The live page can be in the middle of an answer. Crossing its first
    // row from either direction returns to that page and the draft.
    live: usize,
    restore: String,
    expanded: Option<usize>,
    pub notice: Option<&'static str>,
}

impl Reader {
    // Only the reader owns this suffix. Restoration replays committed rows
    // alone, then the live renderer redraws the latest version of the suffix.
    pub fn include_card(&mut self, view: Layout, start: usize) {
        self.top += start.min(view.rows.len());
        self.live = self.top;
        let mut copies = view.copies.into_iter().peekable();
        for (row, text) in view.rows.into_iter().enumerate() {
            let id = self.source.len();
            let text: Arc<str> = text.into();
            self.lines.push((id, text.clone()));
            let mut buttons = Vec::new();
            while let Some(button) = copies.next_if(|b| b.row == row) {
                buttons.push(button);
            }
            self.source.push_back(Line {
                text,
                copies: buttons,
                section: None,
            });
        }
    }

    pub fn include_stream(&mut self, rows: Vec<String>, height: usize) {
        self.include_card(
            Layout {
                rows,
                ..Layout::default()
            },
            0,
        );
        self.top = self.lines.len().saturating_sub(height - 1);
        self.live = self.top;
    }

    pub fn toggle(&mut self, id: usize) {
        self.expanded = (self.expanded != Some(id)).then_some(id);
        let width = std::mem::take(&mut self.width);
        self.layout(width);
        self.top = self.lines.partition_point(|(index, _)| *index < id);
    }

    pub fn latest(&mut self) -> bool {
        let Some(id) = self.source.iter().rposition(|line| line.section.is_some()) else {
            return false;
        };
        self.toggle(id);
        true
    }

    pub fn expanded(&self) -> bool {
        self.expanded.is_some()
    }

    /// A live click counts back from the measured composer. In scrollback
    /// the same source rows are addressed from the top of the viewport.
    pub fn click(&mut self, x: usize, y: usize, bottom: Option<usize>) -> Option<Arc<str>> {
        self.notice = None;
        let row = match bottom {
            Some(end) => self.lines.len().checked_sub(end.checked_sub(y)?)?,
            None => self.top + y,
        };
        let (id, line) = self.lines.get(row)?;
        let source = &self.source[*id];
        let first = self.lines.partition_point(|(index, _)| index < id);
        if self.expanded == Some(*id) {
            if row != first {
                return None;
            }
            let section = source.section.as_ref()?;
            let (_, button) = section.header(self.width - 1, true);
            if button.at(x, 0) {
                return Some(button.text);
            }
        } else {
            // A wide grapheme can wrap early and leave the last cell empty.
            if x >= cells(line) {
                return None;
            }
            let col = x + self.lines[first..row]
                .iter()
                .map(|(_, part)| cells(part))
                .sum::<usize>();
            if let Some(button) = source.copies.iter().find(|b| b.at(col, b.row)) {
                return Some(button.text.clone());
            }
        }
        if source.section.is_some() && x < cells(line) {
            self.toggle(*id);
        }
        None
    }

    fn layout(&mut self, width: usize) {
        if width == self.width {
            return;
        }
        // Anchor the first visible source line when the terminal reflows.
        let anchor = self.lines.get(self.top).map_or(0, |(id, _)| *id);
        let live = self
            .lines
            .get(self.live)
            .map_or(self.source.len(), |(id, _)| *id);
        self.width = width;
        let lines = &mut self.lines;
        lines.clear();
        for (i, source) in self.source.iter().enumerate() {
            if self.expanded == Some(i)
                && let Some(section) = &source.section
            {
                let (header, _) = section.header(width - 1, true);
                lines.push((i, header.into()));
                lines.extend(section.body(width - 1).into_iter().map(|s| (i, s.into())));
                continue;
            }
            let line = &source.text;
            if cells(line) <= width && !line.contains('\t') {
                lines.push((i, line.clone()));
                continue;
            }
            // Hard wraps from a resized pane may cut through SGR spans. Keep
            // every grapheme and don't carry the old style across a page edge.
            let mut row = String::new();
            let mut col = 0;
            for (span, segment) in line.split('\x1b').enumerate() {
                let plain = if span == 0 {
                    segment
                } else {
                    segment.split_once('m').map_or("", |(_, s)| s)
                };
                for g in plain.graphemes(true) {
                    let size = if g == "\t" { 8 - col % 8 } else { g.width() };
                    if col + size > width {
                        lines.push((i, std::mem::take(&mut row).into()));
                        col = 0;
                    }
                    if g == "\t" {
                        row.push_str(&" ".repeat(size));
                    } else {
                        row.push_str(g);
                    }
                    col += size;
                }
            }
            lines.push((i, row.into()));
        }
        self.top = lines.partition_point(|(id, _)| *id < anchor);
        self.live = lines.partition_point(|(id, _)| *id < live);
    }

    pub fn navigate(&mut self, key: &Key, height: usize) -> bool {
        self.notice = None;
        let page = height.saturating_sub(3).max(1);
        let next = match key {
            Key::PageUp => self.top.saturating_sub(page),
            Key::PageDown => self.top + page,
            Key::Home => 0,
            Key::Up => self.top.saturating_sub(1),
            Key::Down => self.top + 1,
            Key::WheelUp => self.top.saturating_sub(3),
            Key::WheelDown => self.top + 3,
            _ => return false,
        };
        let last = self.lines.len().saturating_sub(height - 1);
        let previous = self.top;
        self.top = next.min(last);
        if self.expanded.is_some() || *key == Key::Home {
            return true;
        }
        // A reader has more room than the composer. At the end of the
        // transcript fill it from above, even when the live page is shorter.
        match previous.cmp(&self.live) {
            std::cmp::Ordering::Less => next < previous || next < self.live.min(last),
            std::cmp::Ordering::Greater => next > self.live,
            std::cmp::Ordering::Equal => next < previous || self.top > previous,
        }
    }

    pub fn rows(&mut self, width: usize, height: usize) -> Vec<String> {
        self.layout(width);
        self.top = self.top.min(self.lines.len().saturating_sub(height - 1));
        let end = (self.top + height - 1).min(self.lines.len());
        let mut rows: Vec<_> = self.lines[self.top..end]
            .iter()
            .map(|(_, line)| line.to_string())
            .collect();
        rows.resize(height - 1, String::new());
        let label = format!(
            "scrollback  {}–{} / {}   ↑↓ lines · pgup/pgdn · end or esc live",
            self.top + 1,
            end,
            self.lines.len()
        );
        let hint = if self.expanded() {
            "Tap ▾ to collapse · ↑↓ scroll · Esc live"
        } else {
            &label
        };
        rows.push(format!(
            " {MINT}↑ {SOFT}{}{CLEAR}",
            clip(self.notice.unwrap_or(hint), width - 4)
        ));
        rows
    }

    pub fn restore(self, output: &mut String) {
        output.insert_str(0, &self.restore);
    }
}
