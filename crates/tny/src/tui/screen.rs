use super::{
    App,
    editor::{Editor, Kind},
};
use std::io::{self, Write};
use tny_ui::*;
use unicode_width::UnicodeWidthStr;

pub fn size() -> (usize, usize) {
    // SAFETY: ioctl writes a winsize into a valid, initialized structure.
    let mut ws = libc::winsize {
        ws_col: 0,
        ws_row: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    if unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &mut ws) } == 0 && ws.ws_col > 0 && ws.ws_row > 0 {
        (
            (ws.ws_col as usize).clamp(12, 4096),
            (ws.ws_row as usize).clamp(3, 1024),
        )
    } else {
        (96, 24)
    }
}

#[derive(Default)]
pub struct Screen {
    height: usize,
    above: Vec<usize>,
    column: usize,
    pub output: String,
    pub light: bool,
    pub dims: (usize, usize),
}

impl Screen {
    fn clear(&self, w: &mut impl Write) -> io::Result<()> {
        if self.height == 0 {
            return Ok(());
        }
        // Terminals reflow the old transient lines before sending SIGWINCH.
        let (width, height) = self.dims;
        let up = self
            .above
            .iter()
            .map(|n| n.div_ceil(width).max(1))
            .sum::<usize>()
            + self.column / width;
        if up > 0 {
            write!(w, "\x1b[{}A", up.min(height.saturating_sub(1)))?;
        }
        // Clear only the transient rows. Avoid ED at 1,1, which can enter tmux history.
        write!(w, "\r\x1b[2K\x1b[C\x1b[J\r")
    }
    pub fn print(&mut self, s: impl AsRef<str>) {
        self.output.push_str(s.as_ref());
        if s.as_ref().contains('\x1b') {
            self.output.push_str(CLEAR);
        }
        self.output.push('\n');
    }
    pub fn suspend(&mut self) -> io::Result<()> {
        let mut w = io::stdout().lock();
        self.clear(&mut w)?;
        write!(w, "\r\x1b[?7h{}{}", CLEAR, self.output)?;
        self.output.clear();
        self.height = 0;
        self.above.clear();
        self.column = 0;
        w.flush()
    }

    pub fn draw(&mut self, mut rows: Vec<String>, cursor: usize, col: usize) -> io::Result<()> {
        let (width, height) = self.dims;
        let cut = rows.len().saturating_sub(height);
        rows.drain(..cut);
        let cursor = cursor.saturating_sub(cut);
        let mut w = Vec::new();
        write!(w, "\x1b[?2026h\x1b[?25l")?;
        self.clear(&mut w)?;
        write!(w, "\r\x1b[?7h{}", self.output)?;
        self.output.clear();
        write!(w, "\x1b[?7l")?;
        for (i, row) in rows.iter().enumerate() {
            if i != 0 {
                write!(w, "\r\n")?;
            }
            write!(w, "\r\x1b[2K{row}{CLEAR}")?;
        }
        self.height = rows.len();
        self.above.clear();
        self.above
            .extend(rows.iter().take(cursor).map(|s| cells(s).min(width)));
        self.column = col.min(width - 1);
        let back = self.height.saturating_sub(cursor + 1);
        if back > 0 {
            write!(w, "\x1b[{back}A")?;
        }
        write!(
            w,
            "\r\x1b[{}G\x1b[?7h\x1b[?25h\x1b[?2026l",
            (col + 1).min(width)
        )?;
        let mut out = io::stdout().lock();
        if self.light {
            out.write_all(&palette::on_light(&w))?;
        } else {
            out.write_all(&w)?;
        }
        out.flush()
    }
}
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.suspend();
    }
}

fn menu(e: &Editor, width: usize, height: usize) -> (Vec<String>, String) {
    let m = &e.menu;
    let mut rows = Vec::new();
    let n = m.items.len();
    let mut footer = String::new();
    let visible = (height.saturating_sub(3) / 3).clamp(1, 6);
    if m.kind != Kind::None {
        if m.waiting {
            footer = if e.queued.is_some() {
                "Tab queued"
            } else {
                "looking up…"
            }
            .into();
        } else if let Some(error) = &m.error {
            footer = error.to_owned();
        } else if n == 0 {
            footer = "no matches".into();
        } else {
            let start = m.index.saturating_sub(visible - 1);
            for (i, (name, help)) in m.items.iter().enumerate().skip(start).take(visible) {
                let label = if help.is_empty() {
                    name.clone()
                } else {
                    format!("{name}  ·  {help}")
                };
                let text = clip(&label, width.saturating_sub(5));
                if i == m.index {
                    rows.push(format!(" {FOCUS}{MINT} › {text} {CLEAR}"));
                } else {
                    rows.push(format!(" {SOFT}   {text}{CLEAR}"));
                }
            }
            footer = format!(
                "{}/{} · ↑↓  enter apply  ·  tab fill  ·  esc close",
                m.index + 1,
                n
            );
        }
    }
    (rows, footer)
}

fn draft(e: &Editor, width: usize) -> (Vec<String>, usize, usize) {
    use unicode_segmentation::UnicodeSegmentation;
    let limit = width.saturating_sub(5);
    let mut rows = vec![String::new()];
    let mut col = 0;
    let mut cursor = None;
    for (offset, g) in e.text.grapheme_indices(true) {
        let cells = g.width();
        if col + cells > limit && g != "\n" {
            rows.push(String::new());
            col = 0;
        }
        if offset == e.at {
            cursor = Some((rows.len() - 1, col));
        }
        if g == "\n" {
            rows.push(String::new());
            col = 0;
        } else {
            rows.last_mut().unwrap().push_str(g);
            col += cells;
        }
    }
    let (y, x) = cursor.unwrap_or((rows.len() - 1, col));
    let start = y.saturating_sub(4);
    let visible = rows
        .into_iter()
        .enumerate()
        .skip(start)
        .take(6)
        .map(|(i, line)| {
            let marker = if i == 0 { "> " } else { "  " };
            format!(
                "{PANEL}{MINT} {marker}{INK}{} {CLEAR}",
                pad(&line, width - 4)
            )
        })
        .collect();
    (visible, y - start, x + 3)
}

impl App {
    pub(super) fn draw(&mut self) -> io::Result<()> {
        self.screen.dims = size();
        let (w, h) = self.screen.dims;
        let mut rows = vec![];
        let index = self.active;
        if self.work[index].editor.menu.kind == Kind::Agent {
            let selected = self.work[index].editor.menu.index;
            self.refresh();
            let m = &mut self.work[index].editor.menu;
            m.index = selected.min(m.items.len().saturating_sub(1));
        }
        let agent = &mut self.work[index];
        let mut tail = Vec::new();
        if !agent.streaming.is_empty() {
            let (rows, editable) = agent.streaming.frame(w - 1);
            for row in rows {
                self.screen.print(row);
            }
            tail = editable;
        }
        let cfg = &self.work[index].cfg;
        let agent = &self.work[index];
        let e = &agent.editor;
        if self.work.len() > 1 && h >= 7 {
            let mut tabs = String::new();
            let mut room = w - 1;
            let cap = ((w - 1) / self.work.len()).clamp(9, 26);
            let start = index.saturating_sub((w / cap).saturating_sub(1));
            for (i, a) in self.work.iter().enumerate().skip(start) {
                if room < cap {
                    break;
                }
                let color = if a.confirm.is_some() {
                    AMBER
                } else if a.failed {
                    ROSE
                } else if i == index {
                    MINT
                } else if a.unread {
                    LILAC
                } else {
                    SOFT
                };
                let mark = if a.confirm.is_some() {
                    "!"
                } else if a.busy() {
                    "◌"
                } else if a.failed {
                    "×"
                } else if a.unread {
                    "◆"
                } else {
                    "·"
                };
                let text = format!("{}{} {}", i + 1, mark, a.title);
                let bg = if i == index { FOCUS } else { "" };
                tabs.push_str(&format!("{bg}{color} {}{CLEAR}", pad(&text, cap - 1)));
                room -= cap;
            }
            rows.push(tabs);
        }
        let (options, mut footer) = menu(e, w, h);
        let (draft, dy, dx) = draft(e, w);
        let budget = h.saturating_sub(rows.len() + draft.len() + options.len() + 2);
        if let Some((command, _)) = &agent.confirm
            && agent.draft.is_none()
        {
            rows.push(format!(
                " {AMBER}{}{}",
                clip(&format!("Allow?  {command}"), w - 2),
                CLEAR
            ));
            footer = "y allow · n deny · ctrl-c stop".into();
        } else if agent.card.focused() {
            rows.extend(agent.card.viewport(w - 1, budget.max(1)));
            footer = "↑↓ choose · ←→ adjust · enter draft · esc close".into();
        } else if agent.busy() && e.menu.kind != Kind::Agent {
            let spinner = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"][self.frame % 10];
            let start = tail.len().saturating_sub(budget.saturating_sub(1));
            rows.extend(tail.into_iter().skip(start));
            if budget > 0 {
                rows.push(format!(
                    " {MINT}{spinner} {SOFT}{}{CLEAR}",
                    clip(&agent.status, w - 4)
                ));
            }
            if footer.is_empty() {
                footer = "ctrl-c interrupt · ctrl-t agents · /spawn in parallel".into();
            }
        }
        if let Some(form) = &e.form {
            let field = format!(
                "{}  {}/{}",
                form.names[form.values.len()],
                form.values.len() + 1,
                form.names.len()
            );
            rows.push(format!(" {LILAC}{}{CLEAR}", clip(&field, w - 2)));
        }
        if h >= 7 && options.is_empty() && !agent.busy() && !agent.card.focused() {
            let badge = if agent.media.is_empty() {
                String::new()
            } else {
                format!("  ◈ {}", agent.media.len())
            };
            let label = format!(
                "{}  ·  {}{}",
                cfg.model,
                cfg.effort.as_deref().unwrap_or("default"),
                badge
            );
            let text = clip(&label, w.saturating_sub(8));
            let rule = "─".repeat(w.saturating_sub(text.width() + 6));
            rows.push(format!(" {FAINT}╭─ {SOFT}{text} {FAINT}{rule}{CLEAR}"));
        }
        let cursor = rows.len() + dy;
        rows.extend(draft);
        rows.extend(options);
        if footer.is_empty() {
            if agent.attached.is_some() {
                footer = "shell output attached · /clear discards it · @ files".into();
            } else if agent.voice.is_some() {
                footer = "◉ listening · ctrl-r stop · @ files".into();
            } else {
                let hint = if self.work.iter().any(|w| w.voice.is_some()) {
                    "◉ live mic · ctrl-r stop"
                } else if agent.card.controls() > 0 {
                    "ctrl-g card"
                } else {
                    "ctrl-r voice"
                };
                footer =
                    format!("@ files  ·  $ skills  ·  / commands  ·  ctrl-t agents  ·  {hint}");
            }
        }
        let style = if self.alert.is_some() { AMBER } else { SOFT };
        let footer = self.alert.as_deref().unwrap_or(&footer);
        rows.push(format!(" {style}{}{CLEAR}", clip(footer, w - 2)));
        self.screen.draw(rows, cursor, dx)
    }
}
