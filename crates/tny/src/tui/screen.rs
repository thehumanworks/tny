use super::{
    App, Destination, Key, WorkerId,
    editor::{Editor, Kind},
    history::{Entry, History, Reader},
    light_table::Table,
};
use crate::input::Pointer;
use std::io::{self, Write};
use tny_ui::*;
use unicode_width::UnicodeWidthStr;

pub use input::size;

#[cfg(test)]
mod cache;
#[cfg(test)]
mod model;

#[derive(Default)]
enum Buffer {
    #[default]
    Primary,
    CanSwitch,
    Borrowed,
    Overlay,
    OpeningCard,
    Card {
        visible: usize,
    },
    CardRefused,
}

#[derive(Default)]
struct Targets {
    copies: Vec<CopyButton>,
    owner: Option<WorkerId>,
    hits: Vec<Hit>,
    drag: input::Capture,
    dims: (usize, usize),
    top: Option<usize>,
    measuring: usize,
}

impl Targets {
    fn position(&mut self, row: usize) {
        if self.measuring > 0 {
            self.measuring -= 1;
            // A delayed reply for the first frame must not replace the
            // known origin after an alternate screen has been confirmed.
            if self.measuring == 0 && self.top.is_none() && row < self.dims.1 {
                self.top = Some(row);
            }
        }
    }

    // Reserving extra rows can only move the first control up to the last
    // start that fits. Changes below it need no terminal round trip.
    fn inline_origin(&mut self, last: usize, advanced: bool, grew: bool) -> bool {
        // Committed lines advance the cursor until the live rows reach the
        // bottom. From there only the transcript scrolls, even over SSH.
        if let Some(top) = self.top
            && (!advanced || top >= last)
        {
            if top > last {
                self.drag.clear();
                self.top = Some(last);
            }
            return false;
        }
        self.top = None;
        self.drag.clear();
        // An idle repaint must not outrun cursor reports on a slow connection.
        // A new placement supersedes any replies still in flight.
        if self.measuring == 0 || advanced || grew {
            self.measuring += 1;
            true
        } else {
            false
        }
    }
}

#[derive(Default)]
pub struct Screen {
    height: usize,
    above: Vec<usize>,
    column: usize,
    history: History,
    reader: Option<Reader>,
    table: Option<Table>,
    mouse: Option<u16>,
    targets: Targets,
    pub fullscreen: bool,
    buffer: Buffer,
    output: String,
    pub controls: String,
    started: bool,
    pub light: bool,
    pub dims: (usize, usize),
}

impl Screen {
    // Only isolate temporary views when we started on the primary screen.
    pub fn alternate(&mut self, active: bool) {
        if matches!(self.buffer, Buffer::OpeningCard) {
            self.buffer = if active {
                Buffer::Card { visible: 0 }
            } else {
                Buffer::CardRefused
            };
        } else if !active {
            self.buffer = match self.buffer {
                Buffer::Overlay => Buffer::Borrowed, // tmux alternate-screen off
                Buffer::Primary => Buffer::CanSwitch,
                _ => return,
            };
        }
    }

    fn close_card(&mut self) {
        if matches!(self.buffer, Buffer::CardRefused) {
            self.buffer = Buffer::CanSwitch;
        } else if matches!(self.buffer, Buffer::Card { .. } | Buffer::OpeningCard) {
            self.controls.push_str("\x1b[?1049l");
            self.buffer = Buffer::CanSwitch;
            self.height = 0;
            self.targets.owner = None;
        }
    }

    fn park_cursor(&self) -> bool {
        // tmux with alternate-screen off explicitly refused the switch.
        // Keep its resize anchor above the controls, or tmux will move
        // temporary rows to native history before delivering SIGWINCH.
        !self.fullscreen || matches!(self.buffer, Buffer::CardRefused)
    }

    pub fn reading(&self) -> bool {
        self.reader.is_some()
    }

    pub fn pending(&self) -> bool {
        !self.controls.is_empty() || self.reader.is_none() && !self.output.is_empty()
    }

    pub async fn navigation(
        &mut self,
        key: &Key,
        agent: &super::Worker,
        tail: Option<Vec<String>>,
    ) -> bool {
        let (width, height) = self.dims;
        if self.reader.is_none() {
            if !matches!(
                key,
                Key::PageUp | Key::WheelUp | Key::WheelDown | Key::Ctrl('y')
            ) {
                return matches!(key, Key::PageDown);
            }
            let card = &agent.streaming.card;
            let interactive = card.controls() > 0;
            if !interactive && *key == Key::WheelDown {
                return true;
            }
            if !interactive
                && tail.as_ref().is_none_or(Vec::is_empty)
                && self.output.is_empty()
                && !matches!(key, Key::Ctrl('y'))
                && !self.history.has_buttons(16384)
                && super::terminal::tmux_history(*key == Key::WheelUp).await
            {
                return true;
            }
            let visible = match self.buffer {
                Buffer::Card { visible } => visible,
                _ => height.saturating_sub(self.height),
            };
            let mut reader = self.history.reader(width, visible);
            let opened = if matches!(key, Key::Ctrl('y')) {
                reader.latest()
            } else if interactive {
                let (mut view, start) = card.transcript(width - 1, &self.targets.hits);
                view.rows.extend(tail.unwrap_or_default());
                if let Some(label) = &agent.card_stats {
                    view.rows.extend(stats(label, width));
                }
                reader.include_card(view, start);
                reader.navigate(key, height)
            } else if let Some(tail) = tail {
                reader.include_stream(tail, height);
                true
            } else {
                reader.navigate(key, height)
            };
            if opened {
                self.reader = Some(reader);
            }
            return true;
        }
        if self.reader.as_mut().unwrap().navigate(key, height) {
            return true;
        }
        self.resume();
        // A request that arrived out of sight must be shown before it can be answered.
        agent.confirm.is_some()
            || matches!(
                key,
                Key::PageUp
                    | Key::PageDown
                    | Key::Ctrl('y')
                    | Key::Up
                    | Key::Down
                    | Key::WheelUp
                    | Key::WheelDown
                    | Key::End
                    | Key::Escape
                    | Key::Ctrl('c')
            )
    }
    pub(super) fn compare(&mut self, table: Table) {
        let (width, height) = self.dims;
        let visible = match self.buffer {
            Buffer::Card { visible } => visible,
            _ => height.saturating_sub(self.height),
        };
        self.reader = Some(self.history.reader(width, visible));
        self.table = Some(table);
    }

    pub(super) fn compare_key(&mut self, key: &Key) -> bool {
        let Some(table) = &mut self.table else {
            return false;
        };
        if matches!(key, Key::Escape | Key::Ctrl('l' | 'c')) {
            self.resume();
        } else {
            table.navigate(key);
        }
        true
    }

    fn resume(&mut self) {
        self.table = None;
        if let Some(reader) = self.reader.take() {
            match self.buffer {
                Buffer::Overlay => {
                    self.controls.push_str("\x1b[?1049l");
                    self.buffer = Buffer::CanSwitch;
                    self.height = 0;
                }
                Buffer::Borrowed => {
                    reader.restore(&mut self.output);
                    self.buffer = Buffer::Primary;
                }
                _ => {} // closed before the first draw
            }
        }
    }
    fn mouse(&mut self, w: &mut impl Write, mode: Option<u16>) -> io::Result<()> {
        if mode != self.mouse {
            if let Some(old) = self.mouse {
                write!(w, "\x1b[?{old}l\x1b[?1006l")?;
            }
            if let Some(new) = mode {
                write!(w, "\x1b[?{new}h\x1b[?1006h")?;
            }
            self.mouse = mode;
        }
        Ok(())
    }

    pub(super) fn position(&mut self, row: usize) {
        self.targets.position(row);
    }

    pub(super) fn cancel_drag(&mut self) {
        self.targets.drag.clear();
    }

    pub(super) fn frame_click(
        &mut self,
        owner: WorkerId,
        x: usize,
        y: usize,
    ) -> Option<std::sync::Arc<str>> {
        self.cancel_drag();
        let t = &self.targets;
        if t.dims != self.dims || self.dims != size() || x >= self.dims.0 || y >= self.dims.1 {
            return None;
        }
        if let Some(reader) = &mut self.reader {
            if y >= self.dims.1 - 1 {
                return None;
            }
            let open = reader.expanded();
            let copy = reader.click(x, y, None);
            if open && !reader.expanded() {
                self.resume();
            }
            return copy;
        }
        if t.owner != Some(owner) || !self.output.is_empty() {
            return None;
        }
        let origin = t.top?;
        if let Some(row) = y.checked_sub(origin)
            && let Some(button) = t.copies.iter().find(|b| b.at(x, row))
        {
            return Some(button.text.clone());
        }
        let bottom = match self.buffer {
            Buffer::Card { visible } => visible,
            _ => origin,
        };
        if y >= bottom {
            return None;
        }
        let mut reader = self.history.reader(self.dims.0, bottom);
        let copy = reader.click(x, y, Some(bottom));
        if reader.expanded() {
            self.reader = Some(reader);
        }
        copy
    }

    pub(super) fn copied(&mut self, message: &'static str) {
        if let Some(reader) = &mut self.reader {
            reader.notice = Some(message);
        }
    }

    pub(super) fn page_card(&mut self, owner: WorkerId, card: &mut Canvas, forward: bool) -> bool {
        let t = &mut self.targets;
        if t.owner == Some(owner) && t.dims == self.dims && card.page(&t.hits, forward) {
            t.drag.clear();
            return true;
        }
        false
    }

    pub(super) fn pointer(
        &mut self,
        owner: WorkerId,
        event: Pointer,
        x: usize,
        y: usize,
    ) -> Option<(Hit, bool)> {
        let t = &mut self.targets;
        if t.owner != Some(owner) || t.dims != self.dims || self.dims != size() {
            t.drag.clear();
            return None;
        }
        let target = t
            .top
            .and_then(|top| y.checked_sub(top))
            .filter(|_| x > 0 && x < self.dims.0.saturating_sub(2))
            .and_then(|row| t.hits.iter().find(|h| h.row == row).copied());
        t.drag.pointer(event, x, target)
    }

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
        // Avoid ED at 1,1, which can enter tmux history.
        write!(w, "\r\x1b[2K\x1b[C\x1b[J\r")
    }
    pub fn print(&mut self, s: impl AsRef<str>) {
        self.write_entry(s.as_ref(), Vec::new(), None);
    }

    pub(super) fn entry(&mut self, entry: Entry) {
        self.write_entry(&entry.text, entry.copies, entry.section);
    }

    fn write_entry(&mut self, s: &str, copies: Vec<CopyButton>, section: Option<Section>) {
        self.history.push(s, copies, section);
        self.output.push_str(s);
        if s.contains('\x1b') {
            self.output.push_str(CLEAR);
        }
        self.output.push('\n');
    }
    pub fn suspend(&mut self) -> io::Result<()> {
        self.resume();
        self.close_card();
        let mut w = io::stdout().lock();
        w.write_all(self.controls.as_bytes())?;
        self.controls.clear();
        self.mouse(&mut w, None)?;
        self.targets = Targets::default();
        self.clear(&mut w)?;
        write!(w, "\r\x1b[?7h{}{}", CLEAR, self.output)?;
        self.output.clear();
        self.started = false;
        self.height = 0;
        self.above.clear();
        self.column = 0;
        w.flush()
    }

    fn draw(
        &mut self,
        rows: Vec<String>,
        cursor: usize,
        col: usize,
        owner: WorkerId,
        hits: Vec<Hit>,
    ) -> io::Result<()> {
        let w = self.frame(rows, cursor, col, owner, hits)?;
        let mut out = io::stdout().lock();
        if self.light {
            out.write_all(&palette::on_light(&w))?;
        } else {
            out.write_all(&w)?;
        }
        out.flush()
    }

    // On the primary screen live rows follow the transcript. Blank rows sit
    // below the input box, where a shorter terminal removes them first.
    // Fullscreen cards can use the entire alternate screen instead.
    fn frame(
        &mut self,
        mut rows: Vec<String>,
        cursor: usize,
        col: usize,
        owner: WorkerId,
        mut hits: Vec<Hit>,
    ) -> io::Result<Vec<u8>> {
        let (width, height) = self.dims;
        let mut cursor = cursor;
        let mut col = col;
        let reading = self.reader.is_some();
        if let Some(reader) = &mut self.reader {
            if let Some(table) = &mut self.table {
                rows = table.rows(width - 1, height);
                if let Some(message) = reader.notice {
                    rows[height - 1] = format!("{AMBER}{}", clip(message, width - 1));
                }
            } else {
                rows = reader.rows(width, height);
            }
            // Keep the hidden cursor at the top. On a height reduction tmux can
            // then discard the bottom of this temporary view without saving it.
            cursor = 0;
            col = 0;
        }
        let cut = rows.len().saturating_sub(height);
        rows.drain(..cut);
        self.targets.copies.retain_mut(|button| {
            if reading || button.row < cut {
                return false;
            }
            button.row -= cut;
            true
        });
        let cursor = cursor.saturating_sub(cut);
        hits.retain_mut(|h| {
            if h.row < cut {
                return false;
            }
            h.row -= cut;
            true
        });
        let pointer = !reading && !hits.is_empty();
        let clickable = !reading
            && (pointer
                || !self.targets.copies.is_empty()
                || self.history.has_buttons(height.saturating_sub(rows.len())));
        let fullscreen_card = self.fullscreen && pointer;
        if !fullscreen_card || (!self.output.is_empty() && !self.park_cursor()) {
            self.close_card();
        }
        let mut w = Vec::new();
        write!(w, "\x1b[?2026h\x1b[?25l")?;
        w.write_all(self.controls.as_bytes())?;
        self.controls.clear();
        let mode = if pointer {
            Some(1002)
        } else if self.fullscreen || reading || clickable {
            Some(1000)
        } else {
            None
        };
        self.mouse(&mut w, mode)?;
        let t = &mut self.targets;
        let changed = t.dims != self.dims || t.owner != Some(owner);
        if !clickable || changed {
            t.drag.clear();
            t.top = None;
        }
        let measure = if matches!(self.buffer, Buffer::Card { .. }) {
            // Hits in the temporary pane already use screen coordinates.
            t.top = Some(0);
            false
        } else {
            clickable
                && t.inline_origin(
                    height - rows.len(),
                    changed || !self.output.is_empty(),
                    rows.len() > self.height,
                )
        };
        t.drag.reconcile(&hits);
        // A wheel burst can cross the live page before the next live paint.
        // Keep its page offset. Clearing the owner still disables all taps.
        if !reading {
            t.hits = hits;
        }
        t.dims = self.dims;
        t.owner = clickable.then_some(owner);
        if reading {
            match self.buffer {
                Buffer::CanSwitch => {
                    self.clear(&mut w)?;
                    write!(w, "\x1b[?1049h\x1b[?1049$p")?;
                    self.buffer = Buffer::Overlay;
                }
                Buffer::Primary => self.buffer = Buffer::Borrowed,
                _ => {}
            }
            write!(w, "\x1b[H")?;
        } else if matches!(self.buffer, Buffer::Card { .. }) {
            write!(w, "\x1b[H")?;
        } else {
            self.clear(&mut w)?;
        }
        if self.fullscreen && !reading && !self.started {
            // The entire primary pane is ours. Scroll any old shell text into
            // history and start the transcript at the top.
            write!(w, "{}\x1b[H", "\r\n".repeat(height - 1))?;
        }
        if !reading {
            write!(w, "\r\x1b[?7h{}", self.output)?;
            self.output.clear();
        }
        self.started = true;
        if fullscreen_card && matches!(self.buffer, Buffer::CanSwitch) {
            // Shrinking the primary screen under a tall card would push stale
            // controls into scrollback. Wait for confirmation before using
            // absolute coordinates (tmux can disable the alternate screen).
            write!(w, "\x1b[?1049h\x1b[?1049$p")?;
            self.buffer = Buffer::OpeningCard;
        }
        let parked = pointer && self.park_cursor();
        if measure || parked {
            // Measure the origin here, before moving to the draft. Phones
            // with an overlay keyboard follow the real terminal cursor.
            let n = rows.len().saturating_sub(1);
            if n > 0 {
                write!(w, "{}\x1b[{n}A", "\r\n".repeat(n))?;
            }
            if measure && !parked {
                write!(w, "\r\x1b[6n")?;
            }
            if parked {
                write!(w, "\r\x1b7")?;
            }
        }
        write!(w, "\x1b[?7l")?;
        for (i, row) in rows.iter().enumerate() {
            if i != 0 {
                write!(w, "\r\n")?;
            }
            write!(w, "\r\x1b[2K{row}{CLEAR}")?;
        }
        self.height = rows.len();
        self.above.clear();
        self.column = 0;
        if parked {
            write!(w, "\x1b8")?;
        } else if reading {
            write!(w, "\x1b[H")?;
        } else {
            self.above
                .extend(rows.iter().take(cursor).map(|s| cells(s).min(width)));
            self.column = col.min(width - 1);
            let back = self.height.saturating_sub(cursor + 1);
            if back > 0 {
                write!(w, "\x1b[{back}A")?;
            }
            write!(w, "\r\x1b[{}G\x1b[?25h", self.column + 1)?;
        }
        write!(w, "\x1b[?7h\x1b[?2026l")?;
        if measure && parked {
            write!(w, "\x1b[6n")?;
        }
        Ok(w)
    }
}
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.suspend();
    }
}

pub(super) fn stats(label: &str, width: usize) -> Vec<String> {
    let mut label = label.to_owned();
    if label.len() >= width
        && let Some(i) = label.find(" in ").or_else(|| label.find("tokens n/a"))
        && let Some(j) = label[..i].rfind(" · ")
    {
        label.replace_range(j..j + " · ".len(), "\n");
    }
    wrap(&label, width - 1)
        .into_iter()
        .map(|row| format!(" {SOFT}{row}{CLEAR}"))
        .collect()
}

fn card_space(
    (width, height): (usize, usize),
    room: usize,
    busy: bool,
    usage: Option<&str>,
) -> (usize, Vec<String>) {
    // Stats can arrive one frame before Finish. Showing them alongside the
    // live transcript would briefly shorten the page between two keystrokes.
    if busy {
        // Leave at least a header, two content rows and a page control.
        let context = (height / 5).clamp(1, 6).min(room.saturating_sub(4));
        return (room - context, Vec::new());
    }
    let mut info = usage.map(|label| stats(label, width)).unwrap_or_default();
    if room < info.len() + 3 {
        info.clear();
    }
    (room - info.len(), info)
}

// Keep shortcuts whole. In particular a clipped key can suggest a different
// action. Alerts and free-form status messages still use ordinary clipping.
fn shortcuts(text: &str, width: usize) -> String {
    let mut row = String::new();
    let mut left = width;
    for action in text.split(" · ").map(str::trim) {
        let gap = if row.is_empty() { 0 } else { 3 };
        let needed = gap + action.width();
        if needed > left {
            if row.is_empty() {
                return format!("{SOFT}{}", clip(action, width));
            }
            break;
        }
        if gap > 0 {
            row.push_str(&format!("{FAINT} · "));
        }
        if row.is_empty() {
            row.push_str(SKY);
            row.push_str(action);
        } else if let Some((key, label)) = action.split_once(' ') {
            row.push_str(&format!("{INK}{key} {SOFT}{label}"));
        } else {
            row.push_str(SOFT);
            row.push_str(action);
        }
        left -= needed;
    }
    row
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
            let page = &m.items[start..(start + visible).min(n)];
            let available = width.saturating_sub(6);
            let column = page.iter().map(|(name, _)| name.width()).max().unwrap_or(0);
            let align = column + 10 <= available;
            let span = page
                .iter()
                .map(|(name, help)| {
                    let label = if align { column } else { name.width() };
                    label + if help.is_empty() { 0 } else { 2 + help.width() }
                })
                .max()
                .unwrap_or(0)
                .min(available);
            for (i, (name, help)) in page.iter().enumerate() {
                let (bg, marker, color) = if start + i == m.index {
                    (FOCUS, "›", MINT)
                } else {
                    ("", " ", INK)
                };
                if m.kind != Kind::Command {
                    let label = if help.is_empty() {
                        name.clone()
                    } else {
                        format!("{name}  ·  {help}")
                    };
                    let text = clip(&label, width.saturating_sub(5));
                    rows.push(format!(" {bg}{color} {marker} {text} {CLEAR}"));
                    continue;
                }
                let name = pad(
                    name,
                    if align {
                        column
                    } else {
                        name.width().min(span)
                    },
                );
                let room = span - name.width();
                let description = if room > 2 {
                    format!("  {}", pad(help, room - 2))
                } else {
                    " ".repeat(room)
                };
                rows.push(format!(
                    " {bg}{color} {marker} {BOLD}{name}{CLEAR}{bg}{SOFT}{description} {CLEAR}"
                ));
            }
            let keys = match m.kind {
                Kind::File | Kind::Skill if e.destination != Destination::Here => {
                    "tab insert · enter insert"
                }
                Kind::File | Kind::Skill => "tab insert · enter send",
                Kind::Command => "↑↓ choose · enter select · tab fill",
                _ => "↑↓  enter apply · tab fill",
            };
            footer = format!("{}/{n} · {keys} · esc close", m.index + 1);
        }
    }
    (rows, footer)
}

fn destination(agent: &super::Worker, width: usize) -> (String, String) {
    let active = agent.editor.destination;
    let (label, context, verb) = match active {
        Destination::Parallel => ("Parallel", "new agent · same workspace", "spawn"),
        Destination::Next if agent.busy() => ("Next turn", "same conversation", "queue"),
        _ => ("Send now", "same conversation", "send"),
    };
    let selected = format!("{FOCUS}{LILAC}{BOLD} › {} {CLEAR}", clip(label, width - 9));
    let mut row = format!(" {LILAC}╭─ {selected}");
    if width >= 48 && agent.can_spawn_draft() && agent.busy() {
        let (next, parallel) = if active == Destination::Next {
            (selected, format!("{SOFT}  Parallel"))
        } else {
            (format!("{SOFT}   Next turn "), selected)
        };
        row = format!(" {LILAC}╭─ {SOFT}Now   {next} {parallel}");
    }
    if cells(&row) + context.len() + 5 <= width {
        row.push_str(&format!("   {SOFT}{context}"));
    }
    let hints = if active == Destination::Parallel && !agent.can_spawn_draft() {
        "esc reset · attachments need this agent".into()
    } else {
        format!("enter {verb} · tab change · esc reset")
    };
    (format!("{row}{CLEAR}"), hints)
}

fn draft(e: &Editor, width: usize, parked: bool) -> (Vec<String>, usize, usize) {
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
            // Only paint occupied cells. Padding and even a colored erase
            // can reflow into scrollback before the resize event arrives.
            let mut body = clip(&line, width - 4);
            if parked && i == y {
                // The real cursor rests above live controls. Paint a block
                // cursor over the whole displayed grapheme instead.
                if x == body.width() {
                    body.push(' ');
                }
                let mut at = 0;
                for (byte, g) in body.grapheme_indices(true) {
                    if at == x {
                        body.insert_str(byte + g.len(), "\x1b[27m");
                        body.insert_str(byte, "\x1b[7m");
                        break;
                    }
                    at += g.width();
                }
            }
            format!("{PANEL}{MINT} {marker}{INK}{body}{CLEAR}")
        })
        .collect();
    (visible, y - start, x + 3)
}

impl App {
    // Navigation can arrive between the last delta and the next timed paint.
    pub(super) fn stream_frame(&mut self) -> Option<Vec<String>> {
        let agent = &mut self.work[self.active];
        if agent.streaming.is_empty() {
            return None;
        }
        let (rows, tail) = agent.streaming.marked_frame(self.screen.dims.0 - 1);
        if !rows.is_empty() {
            self.screen.entry(Entry {
                text: rows.join("\n"),
                copies: agent.streaming.take_copies(),
                section: None,
            });
        }
        agent.sync_card();
        Some(tail)
    }

    pub(super) fn draw(&mut self) -> io::Result<()> {
        self.screen.dims = size();
        self.screen.targets.copies.clear();
        if self.screen.reading() {
            if self.screen.table.is_some() {
                self.screen.reader.as_mut().unwrap().notice = self.work[self.active]
                    .confirm
                    .as_ref()
                    .map(|_| "Approval waiting · esc to review");
            }
            return self
                .screen
                .draw(Vec::new(), 0, 0, self.work[self.active].key, vec![]);
        }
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
        if let Some(form) = &mut agent.reviews.active {
            let preset = if self.screen.light {
                "cobalt"
            } else {
                "spruce"
            };
            let theme = ui::Theme::preset(preset).expect("built-in review theme");
            let frame = form.render_copyable(w - 1, h - 1, &theme, ui::Images::Text);
            let (x, y) = frame.cursor.unwrap_or_default();
            let mut rows = frame.ansi();
            self.screen.targets.copies = frame.copies;
            let hint = self
                .alert
                .as_deref()
                .unwrap_or("esc cancel · tab move · space toggle · enter select");
            rows.push(format!(" {SOFT}{}{CLEAR}", clip(hint, w - 2)));
            return self.screen.draw(rows, y, x, agent.key, vec![]);
        }
        if !self.input.queued() {
            agent.reviews.returning = false;
        }
        let tail = self.stream_frame().unwrap_or_default();
        let cfg = &self.work[index].cfg;
        let agent = &self.work[index];
        let e = &agent.editor;
        let card = &agent.streaming.card;
        let interactive = card.controls() > 0;
        let mut hits = Vec::new();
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
        let showing = interactive
            && agent.confirm.is_none()
            && agent.draft.is_none()
            && e.form.is_none()
            && e.menu.kind == Kind::None;
        let (mut draft, dy, dx) = draft(e, w, showing && self.screen.park_cursor());
        if e.text.is_empty()
            && !agent.busy()
            && !interactive
            && agent.session.is_none()
            && agent.attached.is_none()
            && agent.media.is_empty()
            && agent.voice.is_none()
            && agent.draft.is_none()
            && e.form.is_none()
            && agent.reviews.ready.is_empty()
            && w >= 34
            && h >= 8
        {
            draft[0].push_str(&format!("{SOFT} What would you like to change?{CLEAR}"));
        }
        let budget = h.saturating_sub(rows.len() + draft.len() + options.len() + 2);
        if let Some((command, _)) = &agent.confirm
            && agent.draft.is_none()
        {
            rows.push(format!(
                " {PANEL}{AMBER}{BOLD} Allow? {CLEAR} {INK}{}{CLEAR}",
                clip(command, w - 11)
            ));
            footer = "y allow · n deny · ctrl-c stop".into();
        } else if card.focused() {
            footer = card.focus_hint().into();
        } else if agent.busy() && e.menu.kind != Kind::Agent {
            if budget > 0 && agent.streaming.is_empty() {
                let status = match agent.waiting_since {
                    Some(t) => format!("Waiting for model · {}s", t.elapsed().as_secs()),
                    None => agent.status.clone(),
                };
                rows.push(format!(" {MINT}◌  {SOFT}{}{CLEAR}", clip(&status, w - 5)));
            }
            if footer.is_empty() {
                footer = if showing && w < 54 {
                    "tap · ctrl-g card · ctrl-c stop"
                } else if showing {
                    "tap to draft · ctrl-g card · ctrl-c interrupt"
                } else if agent.next_destination().is_some() {
                    "tab route · enter send · ctrl-c clear"
                } else if agent.account.is_some() {
                    "enter steer · ctrl-c interrupt · ctrl-t agents · /queue for later"
                } else {
                    "ctrl-c interrupt · ctrl-t agents · /spawn in parallel"
                }
                .into();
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
        let routing = e.destination != Destination::Here
            && e.menu.kind == Kind::None
            && agent.confirm.is_none()
            && !card.focused();
        if routing {
            let (row, hints) = destination(agent, w);
            rows.push(row);
            footer = hints;
        } else if h >= 7 && options.is_empty() && !agent.busy() && !card.focused() {
            let badge = if agent.media.is_empty() {
                String::new()
            } else {
                format!("  ◈ {}", agent.media.len())
            };
            let mode = if cfg.confirm { "ask first" } else { "auto" };
            let effort = cfg.effort.as_deref().unwrap_or("default");
            let available = w - 6;
            let mut details = format!("  ·  {mode}{badge}");
            if cfg.model.width() + details.width() + effort.width() + 5 <= available {
                details.insert_str(0, &format!("  ·  {effort}"));
            } else if details.width() + 5 > available {
                details = badge;
            }
            let model = clip(&cfg.model, available.saturating_sub(details.width()));
            rows.push(format!(
                " {MINT}╭─ {INK}{BOLD}{model}{CLEAR}{SOFT}{}{CLEAR}",
                single(&details)
            ));
        }
        let room = h.saturating_sub(rows.len() + draft.len() + options.len() + 1);
        let (height, info) = if showing {
            let usage = agent.card_stats.as_deref().filter(|_| !card.focused());
            card_space((w, h), room, agent.busy(), usage)
        } else {
            (0, Vec::new())
        };
        // Keep committed controls at the same coordinates as new prose
        // arrives. The editable line follows the latest complete line.
        let mut chat = if interactive {
            let following = room.saturating_sub(height + info.len() + tail.len());
            let view = card.chat_copyable(w - 1, height, following);
            self.screen.targets.copies = view.copies;
            hits = view.hits;
            view.rows
        } else {
            Vec::new()
        };
        let skip = tail.len().saturating_sub(room - chat.len() - info.len());
        chat.extend(tail.into_iter().skip(skip));
        if !hits.is_empty()
            && self.screen.fullscreen
            && let Buffer::Card { visible } = &mut self.screen.buffer
            && self.screen.output.is_empty()
        {
            // Reflow the visible transcript above the controls. Give unused
            // rows to the gap before the footer, keeping taps and draft stable.
            let available = room - info.len();
            let prior = self.screen.history.tail(w, available - chat.len());
            *visible = prior.len();
            for button in &mut self.screen.targets.copies {
                button.row += prior.len();
            }
            for hit in &mut hits {
                hit.row += prior.len();
            }
            chat.splice(0..0, prior);
            chat.resize(available, String::new());
        }
        chat.extend(info);
        rows.splice(0..0, chat);
        let cursor = rows.len() + dy;
        rows.extend(draft);
        rows.extend(options);
        if footer.is_empty() {
            if !agent.reviews.ready.is_empty() && e.form.is_none() {
                footer = "ctrl-g form · enter send".into();
            } else if agent.attached.is_some() {
                footer = "shell output attached · /clear discards it · @ files".into();
                if agent.runs.repeated() {
                    footer = "shell output attached · ctrl-l compare · /clear discards it".into();
                }
            } else if agent.voice.is_some() {
                footer = "◉ listening · ctrl-r stop · @ files".into();
            } else {
                let live_mic = self.work.iter().any(|w| w.voice.is_some());
                let hint = if live_mic {
                    "◉ live mic · ctrl-r stop"
                } else {
                    "ctrl-r voice"
                };
                footer = if showing {
                    if w >= 72 {
                        format!(
                            "tap or drag · ctrl-g card · enter send · @ files · / commands · {hint}"
                        )
                    } else if w >= 41 {
                        "tap to draft · enter send · ctrl-g card".into()
                    } else {
                        "tap · ctrl-g card · enter send".into()
                    }
                } else if !e.text.is_empty() && !live_mic {
                    // While editing, keep the hint short enough to avoid
                    // pushing the draft into scrollback on mobile resizes.
                    let action = if agent.next_destination().is_some() {
                        "tab route · enter send"
                    } else {
                        "/ commands"
                    };
                    let extra = if self.screen.fullscreen {
                        "ctrl-f inline"
                    } else {
                        "$ skills"
                    };
                    format!("@ files · {action} · {extra}")
                } else if agent.runs.repeated() && !live_mic {
                    let mode = if self.screen.fullscreen {
                        "inline"
                    } else {
                        "fullscreen"
                    };
                    format!("ctrl-l compare · @ files · / commands · ctrl-t agents · ctrl-f {mode}")
                } else if self.screen.fullscreen {
                    format!(
                        "@ files · $ skills · / commands · ctrl-f inline · {hint} · pgup history · ctrl-t agents"
                    )
                } else {
                    format!("@ files  ·  $ skills  ·  / commands  ·  ctrl-t agents  ·  {hint}")
                };
            }
        }
        let review = e
            .review
            .filter(|_| agent.confirm.is_none() && e.menu.kind == Kind::None);
        let waiting = agent
            .waiting()
            .filter(|_| {
                e.text.is_empty()
                    && !card.focused()
                    && agent.confirm.is_none()
                    && e.menu.kind == Kind::None
            })
            .map(|label| format!("{label} · ctrl-c stops and clears"));
        let notice = self
            .alert
            .as_deref()
            .or(review)
            .or(waiting.as_deref())
            .or(e.menu.error.as_deref());
        let hint = match notice {
            Some(message) => format!("{AMBER}{}", clip(message, w - 2)),
            None => shortcuts(&footer, w - 2),
        };
        rows.push(format!(" {hint}{CLEAR}"));
        self.screen.draw(rows, cursor, dx, agent.key, hits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composer_background_is_not_text_and_parked_cursor_keeps_a_cell() {
        let mut editor = Editor::default();
        editor.set("A界");
        let (rows, y, x) = draft(&editor, 120, false);
        assert_eq!((y, x, cells(&rows[0])), (0, 6, 6));
        let mut screen = std::mem::ManuallyDrop::new(Screen::default());
        screen.dims = (120, 24);
        let bytes = screen.frame(rows, y, x, WorkerId(0), vec![]).unwrap();
        let wire = String::from_utf8(bytes).unwrap();
        assert!(wire.contains(&format!("\r\x1b[2K{PANEL}{MINT} > ")));
        let (rows, _, _) = draft(&editor, 120, true);
        assert!(rows[0].contains("A界\x1b[7m \x1b[27m"));
        editor.at = 1;
        let (rows, _, _) = draft(&editor, 120, true);
        assert!(rows[0].contains("A\x1b[7m界\x1b[27m"));
    }

    #[test]
    fn page_up_undoes_page_down_when_stats_arrive_before_finish() {
        let mut card = Canvas::default();
        let checks: Vec<_> = (0..12).map(|i| (format!("Task {i}"), false)).collect();
        let form = serde_json::json!({"id":"tasks","density":"roomy","checks":checks});
        card.update(&format!("~~~tny-ui\n{form}\n~~~"), true);
        let usage = Some("n/a tok/s · first 2098ms · total 2.42s · tokens n/a · cache n/a");
        let space = |busy, stats| card_space((35, 16), 13, busy, stats);
        let (live, _) = space(true, None);
        assert!(card.page(&card.layout(34, live).hits, true));
        let (pending, pending_info) = space(true, usage);
        assert!(card.page(&card.layout(34, pending).hits, false));
        let (finished, info) = space(false, usage);
        assert_eq!(info.len(), 3);
        assert!(card.layout(34, finished).rows[1].contains("☐ Task 0"));
        assert_eq!(pending, live);
        assert!(pending_info.is_empty());
    }

    #[test]
    fn late_origin_reply_cannot_shift_fullscreen_card_taps() {
        let mut targets = Targets {
            dims: (46, 37),
            ..Targets::default()
        };
        assert!(targets.inline_origin(12, true, false));
        targets.top = Some(0);
        targets.position(12);
        assert_eq!(targets.top, Some(0));
        assert_eq!(targets.measuring, 0);
    }

    #[test]
    fn a_slow_cursor_reply_survives_idle_redraws_but_not_new_output() {
        let mut targets = Targets {
            dims: (48, 25),
            ..Targets::default()
        };
        assert!(targets.inline_origin(12, true, false));
        for _ in 0..100 {
            assert!(!targets.inline_origin(12, false, false));
        }
        assert_eq!(targets.measuring, 1);
        assert!(targets.inline_origin(12, true, false));
        targets.position(3);
        assert_eq!(targets.top, None);
        targets.position(7);
        assert_eq!(targets.top, Some(7));
        // A larger footer fits first, then pushes the whole card up.
        assert!(!targets.inline_origin(10, false, true));
        assert_eq!(targets.top, Some(7));
        assert!(!targets.inline_origin(5, false, true));
        assert_eq!(targets.top, Some(5));
        assert!(!targets.inline_origin(5, true, false));
        assert!(!targets.inline_origin(12, false, false));
        assert_eq!(targets.top, Some(5));
        assert!(targets.inline_origin(12, true, false));
        assert_eq!(targets.top, None);
    }
}
