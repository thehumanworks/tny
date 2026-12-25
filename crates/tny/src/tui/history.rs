use crate::input::Key;
use std::{collections::VecDeque, sync::Arc};
use tny_ui::{CLEAR, MINT, SOFT, cells, clip};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

// The terminal keeps its own scrollback. This bounded copy supports keys that
// tmux or a terminal forwards to Tiny instead of scrolling its own history.
#[derive(Default)]
pub struct History {
    lines: VecDeque<Arc<str>>,
    bytes: usize,
}

impl History {
    pub fn push(&mut self, text: &str) {
        // A Kitty transmission must never be replayed as a control sequence.
        let text = if text.starts_with("\x1b_G") {
            " ◈ image"
        } else {
            text
        };
        for line in text.split('\n') {
            self.bytes += line.len();
            self.lines.push_back(Arc::from(line));
            while self.bytes > 8 << 20 || self.lines.len() > 16384 {
                self.bytes -= self.lines.pop_front().unwrap().len();
            }
        }
    }

    fn layout(&self, width: usize, visible: usize, skip: usize) -> Reader {
        let mut reader = Reader {
            source: self.lines.iter().skip(skip).cloned().collect(),
            width: 0,
            lines: Vec::new(),
            top: 0,
            visible,
            restore: String::new(),
        };
        reader.layout(width);
        reader.top = reader.lines.len().saturating_sub(visible);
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

    pub fn reader(&self, width: usize, visible: usize) -> Option<Reader> {
        let mut reader = self.layout(width, visible, 0);
        if reader.top == 0 {
            return None;
        }
        for (_, line) in &reader.lines[reader.top..] {
            reader.restore.push_str(line);
            reader.restore.push_str(CLEAR);
            reader.restore.push_str("\r\n");
        }
        Some(reader)
    }
}

pub struct Reader {
    source: VecDeque<Arc<str>>,
    width: usize,
    lines: Vec<(usize, Arc<str>)>,
    top: usize,
    visible: usize,
    restore: String,
}

impl Reader {
    fn layout(&mut self, width: usize) {
        if width == self.width {
            return;
        }
        // Anchor the first visible source line when the terminal reflows.
        let anchor = self.lines.get(self.top).map_or(0, |(id, _)| *id);
        self.width = width;
        let lines = &mut self.lines;
        lines.clear();
        for (i, line) in self.source.iter().enumerate() {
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
    }

    pub fn navigate(&mut self, key: &Key, height: usize) -> bool {
        let page = height.saturating_sub(3).max(1);
        self.top = match key {
            Key::PageUp => self.top.saturating_sub(page),
            Key::PageDown => self.top + page,
            Key::Home => 0,
            Key::Up => self.top.saturating_sub(1),
            Key::Down => self.top + 1,
            Key::WheelUp => self.top.saturating_sub(3),
            Key::WheelDown => self.top + 3,
            _ => return false,
        };
        self.top < self.lines.len().saturating_sub(self.visible)
    }

    pub fn rows(&mut self, width: usize, height: usize) -> Vec<String> {
        self.layout(width);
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
        rows.push(format!(" {MINT}↑ {SOFT}{}{CLEAR}", clip(&label, width - 4)));
        rows
    }

    pub fn restore(self, output: &mut String) {
        output.insert_str(0, &self.restore);
    }
}
