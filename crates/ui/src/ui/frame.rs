use super::{
    Hit, Theme,
    theme::{Palette, Rgb},
};
use crate::document::safe_text;
use serde::Serialize;
use std::fmt::Write;
use unicode_width::UnicodeWidthStr;

/// The host supplies a confirmed image mode. Layout never probes a device.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Images {
    Kitty,
    Unicode,
    Text,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Placement {
    pub name: String,
    pub alt: String,
    pub mode: Images,
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
    #[serde(skip)]
    pub(super) packet: Option<std::sync::Arc<str>>,
}

impl Placement {
    pub(super) fn description(name: &str, alt: &str) -> Self {
        Self {
            name: name.into(),
            alt: alt.into(),
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            mode: Images::Text,
            packet: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Ink,
    Muted,
    Border,
    Accent,
    Primary,
    Focus,
    Image,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Span {
    pub text: String,
    pub role: Role,
    pub bold: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fg: Option<Rgb>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bg: Option<Rgb>,
}

impl Span {
    pub(super) fn new(text: impl Into<String>, role: Role) -> Self {
        Self {
            text: text.into(),
            role,
            bold: false,
            fg: None,
            bg: None,
        }
    }

    pub(super) fn bold(mut self, bold: bool) -> Self {
        self.bold = bold;
        self
    }

    fn shown(&self) -> &str {
        if safe_text(&self.text) {
            &self.text
        } else {
            "�"
        }
    }

    fn ansi(&self, line: &mut String, palette: Palette) {
        let (fg, bg) = match self.role {
            Role::Muted => (palette.muted, palette.canvas),
            Role::Border => (palette.border, palette.canvas),
            Role::Accent => (palette.accent, palette.canvas),
            Role::Primary | Role::Focus => (palette.on_accent, palette.accent),
            _ => (palette.ink, palette.canvas),
        };
        let [r, g, b] = self.fg.unwrap_or(fg);
        let [u, v, w] = self.bg.unwrap_or(bg);
        let weight = if self.bold { ";1" } else { "" };
        let _ = write!(
            line,
            "\x1b[0{weight};38;2;{r};{g};{b};48;2;{u};{v};{w}m{}",
            self.shown()
        );
    }
}

impl Theme {
    /// Ordinary text and canvas colors, as an ANSI style prefix. A terminal
    /// host can apply this before clearing a screen or row that it owns.
    pub fn base_ansi(&self) -> String {
        let mut style = String::new();
        Span::new("", Role::Ink).ansi(&mut style, self.palette);
        style
    }
}

/// Semantic rows and zero-based coordinates relative to the visible viewport.
/// Serialized frames contain no terminal escape sequences. Identical frames
/// compare equal so a host can suppress redundant writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Frame {
    #[serde(skip)]
    pub copies: Vec<crate::CopyButton>,
    pub rows: Vec<Vec<Span>>,
    pub hits: Vec<Hit>,
    pub focus: Option<String>,
    pub cursor: Option<(usize, usize)>,
    pub images: Vec<Placement>,
    pub top: usize,
    pub total: usize,
    #[serde(skip)]
    pub(super) palette: Palette,
}

impl Frame {
    /// Text-only projection. Use Images::Text when preparing a transcript.
    pub fn plain(&self) -> Vec<String> {
        self.rows
            .iter()
            .map(|row| {
                let mut line = String::new();
                for span in row {
                    if span.role == Role::Image {
                        line.extend(std::iter::repeat_n(' ', span.text.width()));
                    } else {
                        line.push_str(span.shown());
                    }
                }
                line
            })
            .collect()
    }

    /// Select only on a capable terminal. Each row resets its own styling.
    pub fn ansi(&self) -> Vec<String> {
        self.rows
            .iter()
            .enumerate()
            .map(|(y, row)| {
                let mut line = String::new();
                let mut x = 0;
                for (i, span) in row.iter().enumerate() {
                    let width = span.text.width();
                    if span.role == Role::Image && span.fg.is_none() {
                        // Draw only placements fully visible in this frame. The
                        // trusted C=1 packet leaves the cursor at the origin.
                        if let Some(packet) = self
                            .images
                            .iter()
                            .find(|p| p.x == x && p.y == y)
                            .and_then(|p| p.packet.as_deref())
                        {
                            line.push_str(packet);
                        }
                        if i + 1 < row.len() {
                            let _ = write!(line, "\x1b[{width}C");
                        }
                    } else {
                        span.ansi(&mut line, self.palette);
                    }
                    x += width;
                }
                if !line.is_empty() {
                    line.push_str(crate::CLEAR);
                }
                line
            })
            .collect()
    }
}

#[derive(Default)]
pub(super) struct Block {
    pub copies: Vec<crate::CopyButton>,
    pub rows: Vec<Vec<Span>>,
    pub hits: Vec<Hit>,
    pub cursor: Option<(usize, usize)>,
    pub anchor: Option<usize>,
    pub focus_rows: Option<std::ops::Range<usize>>,
    pub images: Vec<Placement>,
}

pub(super) fn cells(row: &[Span]) -> usize {
    row.iter().map(|s| s.text.width()).sum()
}

impl Block {
    pub fn line(&mut self, span: Span) {
        self.rows.push(vec![span]);
    }

    // Place children in reading order, translating the whole coordinate system
    // exactly once at each composition boundary, including nested rows and boxes.
    pub fn place(&mut self, child: Self, x: usize, y: usize) {
        if child.rows.is_empty() {
            return;
        }
        if let Some((cx, cy)) = child.cursor {
            self.cursor = Some((x + cx, y + cy));
        }
        if let Some(anchor) = child.anchor {
            self.anchor = Some(y + anchor);
        }
        if let Some(rows) = child.focus_rows {
            self.focus_rows = Some(y + rows.start..y + rows.end);
        }
        for mut hit in child.hits {
            hit.x += x;
            hit.y += y;
            self.hits.push(hit);
        }
        for mut button in child.copies {
            button.column += x;
            button.row += y;
            self.copies.push(button);
        }
        for mut image in child.images {
            image.x += x;
            image.y += y;
            self.images.push(image);
        }
        if x == 0 && self.rows.len() <= y {
            self.rows.resize_with(y, Vec::new);
            self.rows.extend(child.rows);
            return;
        }
        let end = y + child.rows.len();
        if self.rows.len() < end {
            self.rows.resize_with(end, Vec::new);
        }
        for (row, source) in self.rows[y..].iter_mut().zip(child.rows) {
            let gap = x.saturating_sub(cells(row));
            if gap > 0 {
                row.push(Span::new(" ".repeat(gap), Role::Ink));
            }
            row.extend(source);
        }
    }

    pub fn viewport(
        mut self,
        theme: &Theme,
        top: usize,
        height: usize,
        focus: Option<String>,
    ) -> Frame {
        let total = self.rows.len();
        let height = height.min(total);
        let mut top = top.min(total - height);
        if height > 0
            && let Some(rows) = self.focus_rows
            && let Some(active) = self.cursor.map(|p| p.1).or(self.anchor)
        {
            // Keep the question, current value and any review notice together.
            // A long option list can extend below a visible selection.
            // When even its question does not fit, center the active row.
            top = if rows.len() <= height {
                top.clamp(rows.end.saturating_sub(height), rows.start)
            } else if active - rows.start < height {
                rows.start
            } else {
                active
                    .saturating_sub(height / 2)
                    .clamp(rows.start, rows.end - height)
            };
        }
        let visible = top..top + height;
        self.copies.retain_mut(|button| {
            if !visible.contains(&button.row) {
                return false;
            }
            button.row -= top;
            true
        });
        self.hits.retain_mut(|hit| {
            if !visible.contains(&hit.y) {
                return false;
            }
            hit.y -= top;
            true
        });
        self.images.retain_mut(|image| {
            if !visible.contains(&image.y) || image.y + image.height > visible.end {
                return false;
            }
            image.y -= top;
            true
        });
        Frame {
            copies: self.copies,
            rows: self.rows.drain(visible.clone()).collect(),
            hits: self.hits,
            cursor: self
                .cursor
                .filter(|p| visible.contains(&p.1))
                .map(|(x, y)| (x, y - top)),
            images: self.images,
            focus,
            top,
            total,
            palette: theme.palette,
        }
    }
}
