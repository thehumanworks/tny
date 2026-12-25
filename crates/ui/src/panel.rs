//! Standalone interaction policy. Tiny uses the same Canvas in its editable composer.
use crate::{
    input::{Capture, Key, Pointer},
    tool::Document,
    *,
};
use serde_json::{Value, json};

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Submitted(Vec<Value>),
    Cancelled,
}

impl Outcome {
    pub fn json(&self) -> Value {
        match self {
            Self::Submitted(answers) => json!({"status":"submitted","answers":answers}),
            Self::Cancelled => json!({"status":"cancelled"}),
        }
    }
}

/// Coordinates are zero-based terminal cells. Redraw after each event or resize.
pub struct Panel {
    document: Document,
    capture: Capture,
    layout: Layout,
    width: usize,
    height: usize,
    top: usize,
    finished: bool,
    needs_draw: bool,
    notice: Option<&'static str>,
}

impl Panel {
    pub fn new(document: Document) -> Self {
        Self {
            document,
            capture: Capture::default(),
            layout: Layout::default(),
            width: 0,
            height: 0,
            top: 0,
            finished: false,
            needs_draw: false,
            notice: None,
        }
    }

    /// Install a new document from a streaming host. Until the new frame is
    /// drawn, no input from the old geometry can edit or submit it.
    pub fn update(&mut self, arguments: Value) -> anyhow::Result<()> {
        anyhow::ensure!(!self.finished, "panel is closed");
        let change = self.document.update(arguments)?;
        self.notice = change.notice.or(self.notice);
        self.needs_draw = true;
        Ok(())
    }

    pub fn canvas(&self) -> &Canvas {
        &self.document.canvas
    }

    pub fn dragging(&self) -> bool {
        self.capture.active()
    }

    pub fn interactive(&self) -> bool {
        self.document.canvas.controls() != 0
    }

    pub fn draw(&mut self, width: usize, height: usize, graphics: bool) -> Vec<String> {
        self.draw_images(
            width,
            height,
            if graphics {
                ui::Images::Kitty
            } else {
                ui::Images::Text
            },
        )
    }

    /// Explicit image capabilities for embedders. Keep the original boolean
    /// API intact for hosts that implement their own fallback.
    pub fn draw_images(&mut self, width: usize, height: usize, mode: ui::Images) -> Vec<String> {
        let width = width.clamp(12, 4096);
        let height = height.clamp(3, 1024);
        let mut rows = Vec::new();
        if let Some((alt, image)) = &self.document.image
            && height >= 7
        {
            if mode != ui::Images::Text && height >= 10 {
                rows.extend(
                    ui::preview(image, width, height / 3, mode, &ui::Theme::default()).ansi(),
                );
            }
            rows.push(format!("{SOFT} {}{CLEAR}", clip(alt, width - 2)));
        }
        if (width, height, rows.len()) != (self.width, self.height, self.top) {
            self.capture.clear();
        }
        self.width = width;
        self.height = height;
        self.top = rows.len();
        let hint = height >= 7 && (self.interactive() || self.notice.is_some());
        let room = height - self.top - 1 - usize::from(hint);
        self.layout = self.document.canvas.panel(width, room);
        self.document.canvas.keep_page(&self.layout);
        self.capture.reconcile(&self.layout.hits);
        self.needs_draw = false;
        rows.append(&mut self.layout.rows);
        rows.resize(height - 1 - usize::from(hint), String::new());
        if hint {
            let keys = if width >= 60 {
                "Tab / ↑↓ move   ←→ adjust   Space toggle   PgUp/PgDn page"
            } else {
                "↑↓ move  ←→ adjust  Space toggle"
            };
            let (color, hint) = self.notice.map_or((SOFT, keys), |s| (AMBER, s));
            rows.push(format!("{color} {}{CLEAR}", clip(hint, width - 2)));
        }
        let labels = match (self.interactive(), width) {
            (false, _) => format!("{PANEL}{SKY}{}", centered("Close", width)),
            (true, 32..) => format!(
                "{PANEL}{SOFT}{}{FOCUS}{BOLD}{MINT}{}",
                centered("Cancel  Esc", width / 2),
                centered("Submit  Ctrl-S", width - width / 2)
            ),
            (true, _) => format!(
                "{PANEL}{SOFT}{}{FOCUS}{BOLD}{MINT}{}",
                centered("Cancel", width / 2),
                centered("Submit", width - width / 2)
            ),
        };
        rows.push(format!("{labels}{CLEAR}"));
        rows
    }

    /// Resolve a host copy action against the last painted panel, including the image inset.
    pub fn copy_at(&self, x: usize, y: usize) -> Option<&str> {
        if self.finished || self.needs_draw {
            return None;
        }
        let row = y.checked_sub(self.top)?;
        self.layout
            .copies
            .iter()
            .find(|button| button.at(x, row))
            .map(|b| b.text.as_ref())
    }

    pub fn copy_notice(&mut self, notice: &'static str) {
        self.capture.clear();
        self.notice = Some(notice);
    }

    /// Only an explicit submit can release a snapshot. No later event can repeat it.
    pub fn event(&mut self, key: &Key) -> Option<Outcome> {
        if self.finished || self.height == 0 {
            return None;
        }
        if self.needs_draw && !matches!(key, Key::Escape | Key::Ctrl('c' | 'd')) {
            self.capture.clear();
            return None;
        }
        let canvas = &mut self.document.canvas;
        let submit = match key {
            Key::Focus(false) => {
                self.capture.clear();
                return None;
            }
            Key::Enter if canvas.controls() == 0 => false,
            Key::Escape | Key::Ctrl('c' | 'd') => false,
            Key::Ctrl('s') if canvas.controls() > 0 => true,
            Key::Pointer(Pointer::Down, x, y) if *y == self.height - 1 && *x < self.width => {
                canvas.controls() > 0 && *x >= self.width / 2
            }
            Key::Pointer(event, x, y) => {
                let target = y
                    .checked_sub(self.top)
                    .filter(|_| *x < self.width)
                    .and_then(|row| self.layout.hits.iter().find(|h| h.row == row).copied());
                if let Some((hit, drag)) = self.capture.pointer(*event, *x, target)
                    && canvas.touch(hit, *x, drag).is_some()
                {
                    self.notice = None;
                }
                return None;
            }
            Key::Down | Key::Up if canvas.controls() == 0 => {
                canvas.page(&self.layout.hits, matches!(key, Key::Down));
                return None;
            }
            Key::PageUp | Key::WheelUp | Key::PageDown | Key::WheelDown => {
                self.capture.clear();
                canvas.page(
                    &self.layout.hits,
                    matches!(key, Key::PageDown | Key::WheelDown),
                );
                return None;
            }
            _ => {
                let mut action = key.card_action()?;
                self.capture.clear();
                if canvas.focus_lost()
                    && matches!(
                        action,
                        Action::Accept | Action::Toggle | Action::Left | Action::Right
                    )
                {
                    return None;
                }
                if !canvas.focused() {
                    canvas.focus();
                    if action == Action::Next {
                        action = Action::First;
                    }
                    if action == Action::Previous {
                        action = Action::Last;
                    }
                }
                if action == Action::Accept {
                    action = Action::Toggle;
                }
                if canvas.action(action).is_some() {
                    self.notice = None;
                }
                return None;
            }
        };
        self.capture.clear();
        self.finished = true;
        Some(if submit {
            Outcome::Submitted(canvas.answers())
        } else {
            Outcome::Cancelled
        })
    }
}

fn centered(text: &str, width: usize) -> String {
    format!("{text:^width$}")
}
