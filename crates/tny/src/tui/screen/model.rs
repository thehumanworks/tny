//! Terminal model for tests/formal/Screen.tla.
//!
//! The renderer's real bytes drive a small terminal that changes height like
//! Ghostty, which Rex uses, or like tmux. A phone keyboard changes only the
//! height. Width reflow stays with the PTY tests. Set TNY_SCREEN_TLA to a path
//! to write every reachable transition as the TLA+ module RustScreen.

use super::{Screen, WorkerId};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::mem::ManuallyDrop;

const WIDTH: usize = 12;
const SHORT: usize = 4;
const TALL: usize = 6;
// The intro, then two answers. The shell printed "S" before Tiny started.
const LINES: [&str; 3] = ["H", "1", "2"];
// The old layout pushes blank rows into history on every shrink. Bound its
// paths. The current layout must close its state space well within this.
const DEPTH: usize = 10;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Policy {
    Ghostty,
    Tmux,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Layout {
    Flow,
    Pinned,
}

#[derive(Clone, Copy)]
enum Event {
    Out,
    Resize,
    // Two resizes before Tiny redraws, as when a keyboard animates.
    Burst,
    Menu,
}

const EVENTS: [(Event, &str); 4] = [
    (Event::Out, "Out"),
    (Event::Resize, "Resize"),
    (Event::Burst, "Burst"),
    (Event::Menu, "Menu"),
];

struct Vt {
    policy: Policy,
    rows: Vec<Vec<char>>,
    history: Vec<String>,
    row: usize,
    col: usize,
    pending: bool,
    autowrap: bool,
    shown: bool,
    saved: (usize, usize),
}

fn text(row: &[char]) -> String {
    row.iter().collect::<String>().trim_end().to_owned()
}

impl Vt {
    fn new(policy: Policy, height: usize) -> Self {
        Self {
            policy,
            rows: vec![vec![' '; WIDTH]; height],
            history: Vec::new(),
            row: 0,
            col: 0,
            pending: false,
            autowrap: true,
            shown: true,
            saved: (0, 0),
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        let mut chars = std::str::from_utf8(bytes).unwrap().chars();
        while let Some(c) = chars.next() {
            match c {
                '\x1b' => match chars.next() {
                    Some('[') => {
                        let mut params = String::new();
                        let end = loop {
                            let c = chars.next().unwrap();
                            if ('@'..='~').contains(&c) {
                                break c;
                            }
                            params.push(c);
                        };
                        self.csi(&params, end);
                    }
                    Some('7') => self.saved = (self.row, self.col),
                    Some('8') => {
                        (self.row, self.col) = self.saved;
                        self.pending = false;
                    }
                    other => panic!("unmodelled escape {other:?}"),
                },
                '\r' => {
                    self.col = 0;
                    self.pending = false;
                }
                // The tty's ONLCR turns each newline into CR LF.
                '\n' => {
                    self.line_feed();
                    self.col = 0;
                }
                c if c >= ' ' => self.put(c),
                other => panic!("unmodelled control {other:?}"),
            }
        }
    }

    fn csi(&mut self, params: &str, end: char) {
        let private = params.starts_with('?');
        let n = |i: usize| -> usize {
            params
                .trim_start_matches('?')
                .split(';')
                .nth(i)
                .and_then(|p| p.parse().ok())
                .unwrap_or(0)
        };
        let last = self.rows.len() - 1;
        self.pending = false;
        match (private, end) {
            (false, 'A') => self.row = self.row.saturating_sub(n(0).max(1)),
            (false, 'C') => self.col = (self.col + n(0).max(1)).min(WIDTH - 1),
            (false, 'G') => self.col = (n(0).max(1) - 1).min(WIDTH - 1),
            (false, 'd') => self.row = (n(0).max(1) - 1).min(last),
            (false, 'H') => {
                self.row = (n(0).max(1) - 1).min(last);
                self.col = (n(1).max(1) - 1).min(WIDTH - 1);
            }
            (false, 'J') if n(0) == 0 => {
                self.rows[self.row][self.col..].fill(' ');
                for row in &mut self.rows[self.row + 1..] {
                    row.fill(' ');
                }
            }
            (false, 'K') if n(0) == 2 => self.rows[self.row].fill(' '),
            (true, 'h' | 'l') => match n(0) {
                25 => self.shown = end == 'h',
                7 => self.autowrap = end == 'h',
                // Synchronized output and mouse reporting don't move cells.
                2026 | 1000 | 1002 | 1006 => {}
                other => panic!("unmodelled mode {other}"),
            },
            (false, 'm') => {}
            _ => panic!("unmodelled CSI {params}{end}"),
        }
    }

    fn put(&mut self, c: char) {
        if self.pending {
            self.line_feed();
            self.col = 0;
            self.pending = false;
        }
        self.rows[self.row][self.col] = c;
        if self.col + 1 < WIDTH {
            self.col += 1;
        } else {
            self.pending = self.autowrap;
        }
    }

    fn line_feed(&mut self) {
        if self.row + 1 < self.rows.len() {
            self.row += 1;
        } else {
            self.history.push(text(&self.rows.remove(0)));
            self.rows.push(vec![' '; WIDTH]);
        }
    }

    // Ghostty first drops blank rows below the cursor. tmux drops any rows
    // below it. Both then move the top rows into history. When the pane grows,
    // tmux pulls history back. Ghostty does so only with the cursor on the
    // last row, and otherwise adds blank rows below.
    fn resize(&mut self, height: usize) {
        self.pending = false;
        let mut need = self.rows.len().abs_diff(height);
        if height < self.rows.len() {
            while need > 0
                && self.rows.len() - 1 > self.row
                && (self.policy == Policy::Tmux || text(self.rows.last().unwrap()).is_empty())
            {
                self.rows.pop();
                need -= 1;
            }
            for _ in 0..need {
                self.history.push(text(&self.rows.remove(0)));
                self.row = self.row.saturating_sub(1);
            }
            return;
        }
        if self.policy == Policy::Tmux || self.row + 1 == self.rows.len() {
            while need > 0
                && let Some(line) = self.history.pop()
            {
                let mut row: Vec<char> = line.chars().collect();
                row.resize(WIDTH, ' ');
                self.rows.insert(0, row);
                self.row += 1;
                need -= 1;
            }
        }
        self.rows.extend((0..need).map(|_| vec![' '; WIDTH]));
    }
}

// tny 1.1.0 without a card: controls pinned to the last rows and a hidden
// cursor parked after the transcript. Kept only as the TLC witness.
#[derive(Default)]
struct Legacy {
    started: bool,
    live: usize,
    output: String,
}

impl Legacy {
    fn frame(&mut self, rows: &[String], height: usize) -> Vec<u8> {
        let mut w = String::from("\x1b[?2026h\x1b[?25l");
        if self.live > 0 {
            w += "\r\x1b[2K\x1b[C\x1b[J\r";
        }
        if !self.started {
            w += &"\r\n".repeat(height - 1);
            w += "\x1b[H";
        }
        w += "\r\x1b[?7h";
        w += &std::mem::take(&mut self.output);
        self.started = true;
        let n = rows.len() - 1;
        w += &"\r\n".repeat(n);
        w += &format!("\x1b[{n}A\r\x1b7\x1b[?7l\x1b[9999d\x1b[{n}A");
        for (i, row) in rows.iter().enumerate() {
            if i > 0 {
                w += "\r\n";
            }
            w += "\r\x1b[2K";
            w += row;
        }
        self.live = rows.len();
        w += "\x1b8\x1b[?7h\x1b[?2026l";
        w.into_bytes()
    }
}

struct Run {
    layout: Layout,
    vt: Vt,
    // Dropping a Screen restores the real terminal on stdout.
    screen: ManuallyDrop<Screen>,
    legacy: Legacy,
    printed: usize,
    menu: bool,
}

impl Run {
    fn start(layout: Layout, policy: Policy, height: usize) -> Self {
        let mut vt = Vt::new(policy, height);
        vt.feed(b"S\n");
        let mut screen = ManuallyDrop::new(Screen::default());
        screen.fullscreen = true;
        screen.dims = (WIDTH, height);
        let mut run = Self {
            layout,
            vt,
            screen,
            legacy: Legacy::default(),
            printed: 0,
            menu: false,
        };
        run.print(LINES[0]);
        run.frame();
        run
    }

    fn print(&mut self, line: &str) {
        self.screen.print(line);
        self.legacy.output += line;
        self.legacy.output += "\n";
    }

    // The input box with a status rule above it and a hint below. A menu
    // adds a row between the input box and the hint.
    fn frame(&mut self) {
        let block: &[&str] = if self.menu {
            &["R", "C", "O", "F"]
        } else {
            &["R", "C", "F"]
        };
        let rows: Vec<String> = block.iter().map(|r| r.to_string()).collect();
        let height = self.vt.rows.len();
        let bytes = match self.layout {
            Layout::Flow => self.screen.frame(rows, 1, 0, WorkerId(0), vec![]).unwrap(),
            Layout::Pinned => self.legacy.frame(&rows, height),
        };
        self.vt.feed(&bytes);
    }

    fn apply(&mut self, event: Event) -> bool {
        match event {
            Event::Out if self.printed + 1 == LINES.len() => return false,
            Event::Out => {
                self.printed += 1;
                self.print(LINES[self.printed]);
            }
            Event::Resize | Event::Burst => {
                let height = self.vt.rows.len();
                let other = if height == SHORT { TALL } else { SHORT };
                self.vt.resize(other);
                if matches!(event, Event::Burst) {
                    self.vt.resize(height);
                }
                self.screen.dims = (WIDTH, self.vt.rows.len());
            }
            Event::Menu => self.menu = !self.menu,
        }
        self.frame();
        true
    }

    fn record(&self) -> String {
        let seq = |rows: &mut dyn Iterator<Item = String>| {
            let items: Vec<String> = rows.map(|r| format!("{r:?}")).collect();
            format!("<<{}>>", items.join(","))
        };
        format!(
            "[layout |-> \"{:?}\", policy |-> \"{:?}\", lines |-> {}, menu |-> {}, \
             rows |-> {}, hist |-> {}, cur |-> {}, shown |-> {}]",
            self.layout,
            self.vt.policy,
            self.printed,
            if self.menu { "TRUE" } else { "FALSE" },
            seq(&mut self.vt.rows.iter().map(|r| text(r))),
            seq(&mut self.vt.history.iter().cloned()),
            self.vt.row,
            if self.vt.shown { "TRUE" } else { "FALSE" },
        )
    }
}

fn replay(start: (Layout, Policy, usize), path: &[Event]) -> Option<Run> {
    let mut run = Run::start(start.0, start.1, start.2);
    for event in path {
        if !run.apply(*event) {
            return None;
        }
    }
    Some(run)
}

#[test]
fn screen_transitions() {
    let mut initial = BTreeSet::new();
    let mut steps = BTreeMap::new();
    let mut open = false;
    for layout in [Layout::Flow, Layout::Pinned] {
        for policy in [Policy::Ghostty, Policy::Tmux] {
            for height in [SHORT, TALL] {
                let start = (layout, policy, height);
                let first = Run::start(layout, policy, height).record();
                initial.insert(first.clone());
                let mut seen = BTreeSet::from([first]);
                let mut queue = VecDeque::from([(Vec::new(), 0)]);
                while let Some((path, depth)) = queue.pop_front() {
                    let from = replay(start, &path).unwrap().record();
                    for (event, name) in EVENTS {
                        let mut next = path.clone();
                        next.push(event);
                        let Some(run) = replay(start, &next) else {
                            continue;
                        };
                        let to = run.record();
                        steps.insert((from.clone(), name), to.clone());
                        if seen.insert(to) {
                            if depth + 1 < DEPTH {
                                queue.push_back((next, depth + 1));
                            } else {
                                open |= layout == Layout::Flow;
                            }
                        }
                    }
                }
            }
        }
    }
    if let Ok(path) = std::env::var("TNY_SCREEN_TLA") {
        write(&path, initial, &steps);
    }
    // Otherwise TLC would check only the first DEPTH events of each run.
    assert!(
        !open,
        "the current layout still adds new states after {DEPTH} events"
    );
}

fn write(path: &str, initial: BTreeSet<String>, steps: &BTreeMap<(String, &str), String>) {
    let mut out = String::from("------------------ MODULE RustScreen ------------------\n");
    out += "Initial == {\n  ";
    out += &initial.into_iter().collect::<Vec<_>>().join(",\n  ");
    out += "}\nStep(s, e) == CASE\n";
    for (i, ((from, event), to)) in steps.iter().enumerate() {
        let sep = if i == 0 { "  " } else { "[]" };
        out += &format!("{sep} s = {from} /\\ e = \"{event}\" ->\n     {to}\n");
    }
    out += "[] OTHER -> s\n=======================================================\n";
    std::fs::write(path, out).unwrap();
}
