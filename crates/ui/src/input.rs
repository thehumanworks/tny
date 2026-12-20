use anyhow::{Result, bail};
use std::{
    fs::File,
    io::{self, IsTerminal, Read, Write},
    os::fd::{AsFd, AsRawFd},
    thread,
};
use tokio::sync::mpsc;

pub struct Stdin {
    pub chunks: mpsc::Receiver<Vec<u8>>,
    stop: Option<io::PipeWriter>,
    reader: Option<thread::JoinHandle<()>>,
}

impl Drop for Stdin {
    fn drop(&mut self) {
        // Wake both a full channel and an idle terminal before returning to the shell.
        self.chunks.close();
        self.stop.take();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}
impl Stdin {
    pub fn open<const FRAME: usize>() -> io::Result<Self> {
        let (tx, chunks) = mpsc::channel(16);
        let (wake, stop) = io::pipe()?;
        let mut input = File::from(io::stdin().as_fd().try_clone_to_owned()?);
        let reader = thread::Builder::new().spawn(move || {
            let mut buf = [0; FRAME];
            let mut fds = [input.as_raw_fd(), wake.as_raw_fd()].map(|fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
            loop {
                // SAFETY: the slice has two entries and both files outlive the poll.
                if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, -1) } < 0 {
                    if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
                if fds[1].revents != 0 {
                    break;
                }
                match input.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) if tx.blocking_send(buf[..n].to_vec()).is_err() => break,
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        })?;
        Ok(Self {
            chunks,
            stop: Some(stop),
            reader: Some(reader),
        })
    }
}

pub struct Input {
    source: Stdin,
    bytes: std::vec::IntoIter<u8>,
    pending: Option<u8>,
    pub tty: bool,
}

impl Input {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            source: Stdin::open::<4096>()?,
            bytes: Vec::new().into_iter(),
            pending: None,
            tty: io::stdin().is_terminal(),
        })
    }
    pub async fn byte(&mut self) -> Option<u8> {
        if let Some(c) = self.pending.take() {
            return Some(c);
        }
        if self.bytes.len() == 0 {
            self.bytes = self.source.chunks.recv().await?.into_iter();
        }
        self.bytes.next()
    }
    pub async fn line(&mut self) -> Result<String> {
        let mut line = vec![];
        while let Some(c) = self.byte().await {
            match c {
                3 | 4 => break,
                b'\n' | b'\r' => return Ok(String::from_utf8(line)?.trim().to_owned()),
                8 | 127 => {
                    line.pop();
                }
                _ if line.len() < 16_384 => line.push(c),
                _ => bail!("input too long"),
            }
        }
        bail!("input cancelled")
    }
}
pub struct Mode {
    saved: libc::termios,
    editor: bool,
}
impl Mode {
    pub fn enter(editor: bool) -> io::Result<Self> {
        // SAFETY: tcgetattr initializes the whole structure on success.
        let saved = unsafe {
            let mut saved = std::mem::MaybeUninit::uninit();
            if libc::tcgetattr(0, saved.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
            saved.assume_init()
        };
        let mut raw = saved;
        raw.c_lflag &= !(libc::ECHO | libc::ICANON | libc::ISIG | libc::IEXTEN);
        raw.c_iflag &= !(libc::IXON | libc::ICRNL);
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        // SAFETY: raw was initialized from this terminal.
        if unsafe { libc::tcsetattr(0, libc::TCSANOW, &raw) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mode = Self { saved, editor };
        if editor {
            write!(
                io::stdout(),
                "\x1b[?1049$p\x1b[?2004h\x1b[>1u\x1b[?1004h\x1b[?2031h{}",
                crate::palette::QUERY
            )?;
            io::stdout().flush()?;
        }
        Ok(mode)
    }
}
impl Drop for Mode {
    fn drop(&mut self) {
        // SAFETY: restore the mode captured by enter, including during unwinding.
        while unsafe { libc::tcsetattr(0, libc::TCSANOW, &self.saved) } != 0 {
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                break;
            }
        }
        // On Darwin, switching ICANON back on sets PENDIN until the first
        // input check. Resolve it before handing back the tty, keeping typeahead.
        #[cfg(target_os = "macos")]
        if self.saved.c_lflag & (libc::ICANON | libc::PENDIN) == libc::ICANON {
            let mut available: libc::c_int = 0;
            // SAFETY: FIONREAD writes one integer without consuming the input.
            unsafe { libc::ioctl(0, libc::FIONREAD, &mut available) };
        }
        if self.editor {
            let mut w = io::stdout().lock();
            let _ = write!(
                w,
                "\x1b[?2031l\x1b[?1004l\x1b[<u\x1b[?2004l\x1b[?7h\x1b[0m\x1b[?25h"
            );
            let _ = w.flush();
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pointer {
    Down,
    Drag,
    Up,
}

#[derive(Debug, PartialEq)]
pub enum Key {
    Text(String),
    Ctrl(char),
    Enter,
    Newline,
    Backspace,
    Delete,
    Escape,
    Tab,
    BackTab,
    Up,
    Down,
    PageUp,
    PageDown,
    WheelUp,
    WheelDown,
    Pointer(Pointer, usize, usize),
    Cursor(usize),
    Left,
    Right,
    Home,
    End,
    Paste(Vec<u8>),
    Osc(String),
    Graphics,
    Focus(bool),
    Palette,
    Alternate(bool),
    Ignore,
}

fn ascii(n: u8) -> Key {
    match n {
        9 => Key::Tab,
        10 | 13 => Key::Enter,
        27 => Key::Escape,
        127 | 8 => Key::Backspace,
        1..=26 => Key::Ctrl((n + 96) as char),
        32..=126 => Key::Text((n as char).to_string()),
        _ => Key::Ignore,
    }
}

fn coordinate(raw: &str) -> Option<usize> {
    usize::from(raw.parse::<u16>().ok()?).checked_sub(1)
}

fn pointer(s: &str) -> Option<Key> {
    let (args, end) = s.split_at_checked(s.len().checked_sub(1)?)?;
    let mut fields = args.split(';');
    let button = fields.next()?.parse::<u16>().ok()?;
    let x = coordinate(fields.next()?)?;
    let y = coordinate(fields.next()?)?;
    if fields.next().is_some() {
        return None;
    }
    Some(match (button, end) {
        (0, "M") => Key::Pointer(Pointer::Down, x, y),
        (32, "M") => Key::Pointer(Pointer::Drag, x, y),
        (0, "m") => Key::Pointer(Pointer::Up, x, y),
        (_, "M") if button & !28 == 64 => Key::WheelUp,
        (_, "M") if button & !28 == 65 => Key::WheelDown,
        _ => return None,
    })
}

fn csi(s: &str) -> Key {
    // tmux forwards both legacy xterm keys and CSI-u extended keys.
    if let Some(mouse) = s.strip_prefix('<') {
        return pointer(mouse).unwrap_or(Key::Ignore);
    }
    if let Some((row, col)) = s.strip_suffix('R').and_then(|s| s.split_once(';'))
        && coordinate(col).is_some()
        && let Some(y) = coordinate(row)
    {
        return Key::Cursor(y);
    }
    if let Some(args) = s.strip_prefix("27;").and_then(|s| s.strip_suffix('~'))
        && let Some((modifiers, code)) = args.split_once(';')
    {
        return csi(&format!("{code};{modifiers}u"));
    }
    if let Some(args) = s.strip_suffix('~') {
        match args.split(';').next() {
            Some("5") => return Key::PageUp,
            Some("6") => return Key::PageDown,
            _ => {}
        }
    }
    match s {
        "A" | "1;2A" => Key::Up,
        "B" | "1;2B" => Key::Down,
        "C" => Key::Right,
        "D" => Key::Left,
        "H" | "1~" | "7~" | "1;5H" => Key::Home,
        "F" | "4~" | "8~" | "1;5F" => Key::End,
        "3~" => Key::Delete,
        "Z" => Key::BackTab,
        "?997;1n" | "?997;2n" => Key::Palette,
        "?1049;1$y" => Key::Alternate(true),
        "?1049;2$y" => Key::Alternate(false),
        "I" => Key::Focus(true),
        "O" => Key::Focus(false),
        _ if s.ends_with('u') => {
            if s.split(';')
                .nth(1)
                .is_some_and(|n| n.trim_end_matches('u').ends_with(":3"))
            {
                return Key::Ignore; // release, not a second press
            }
            let mut args = s[..s.len() - 1].split(';').map(|n| {
                n.split(':')
                    .next()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0)
            });
            let code = args.next().unwrap_or(0);
            let mods = args.next().unwrap_or(1).saturating_sub(1);
            match code {
                13 if mods & 7 != 0 => Key::Newline,
                9 if mods & 1 != 0 => Key::BackTab,
                65..=90 | 97..=122 if mods & 4 != 0 => {
                    Key::Ctrl((code as u8 as char).to_ascii_lowercase())
                }
                57354 => Key::PageUp,
                57355 => Key::PageDown,
                57356 => Key::Home,
                57357 => Key::End,
                0..=127 if mods & 6 == 0 => ascii(code as u8),
                _ => Key::Ignore,
            }
        }
        _ => Key::Ignore,
    }
}

impl Input {
    pub fn discard(&mut self) {
        self.bytes = Vec::new().into_iter();
        self.pending = None;
        while self.source.chunks.try_recv().is_ok() {}
    }
    pub fn queued(&self) -> bool {
        self.pending.is_some() || self.bytes.len() != 0 || !self.source.chunks.is_empty()
    }
    async fn packet(&mut self, end: &[u8], limit: usize) -> Result<Vec<u8>> {
        let mut raw = Vec::new();
        loop {
            let Some(c) = self.byte().await else {
                bail!("terminal closed")
            };
            if end == b"\x1b\\" && c == 7 {
                return Ok(raw);
            }
            raw.push(c);
            if raw.ends_with(end) {
                raw.truncate(raw.len() - end.len());
                return Ok(raw);
            }
            if raw.len() > limit {
                bail!("oversize terminal input");
            }
        }
    }
    pub async fn decode(&mut self, first: u8) -> Result<Key> {
        use tokio::time::{Duration, timeout};
        if first >= 128 {
            let n = match first {
                194..=223 => 2,
                224..=239 => 3,
                240..=244 => 4,
                _ => return Ok(Key::Ignore),
            };
            let mut data = vec![first];
            for _ in 1..n {
                if let Some(c) = self.byte().await {
                    data.push(c);
                }
            }
            return Ok(match String::from_utf8(data) {
                Ok(s) => Key::Text(s),
                _ => Key::Ignore,
            });
        }
        if (32..=126).contains(&first) {
            // One terminal read often contains a whole completion query.
            let mut run = String::from(first as char);
            while let Some(&c @ 32..=126) = self.bytes.as_slice().first() {
                run.push(c as char);
                self.bytes.next();
            }
            return Ok(Key::Text(run));
        }
        if first != 27 {
            return Ok(ascii(first));
        }
        let Ok(Some(next)) = timeout(Duration::from_millis(45), self.byte()).await else {
            return Ok(Key::Escape);
        };
        Ok(match next {
            b'[' | b'O' => {
                let mut buf = String::new();
                while let Some(c) = self.byte().await {
                    if buf.len() > 96 {
                        bail!("invalid key sequence");
                    }
                    buf.push(c as char);
                    if (64..=126).contains(&c) {
                        break;
                    }
                }
                if buf == "200~" {
                    Key::Paste(self.packet(b"\x1b[201~", 32 << 20).await?)
                } else {
                    csi(&buf)
                }
            }
            b']' | b'_' | b'P' => {
                let packet = self.packet(b"\x1b\\", 1 << 20).await?;
                let s = String::from_utf8_lossy(&packet);
                if next == b']' {
                    Key::Osc(s.into_owned())
                } else if next == b'_' && s.starts_with("Gi=31;OK") {
                    Key::Graphics
                } else {
                    Key::Ignore
                }
            }
            b'\r' | b'\n' => Key::Newline,
            _ => {
                // tmux can coalesce a literal Escape and the following keystroke.
                self.pending = Some(next);
                Key::Escape
            }
        })
    }
}

#[test]
fn kitty_modifiers_and_newline() {
    assert_eq!(csi("13;2u"), Key::Newline);
    assert_eq!(csi("118;5u"), Key::Ctrl('v'));
    assert_eq!(csi("9;2u"), Key::BackTab);
    assert_eq!(csi("5;2~"), Key::PageUp);
    assert_eq!(csi("6~"), Key::PageDown);
    assert_eq!(csi("<64;14;3M"), Key::WheelUp);
    assert_eq!(csi("<65;19;4M"), Key::WheelDown);
    assert_eq!(csi("<0;19;4M"), Key::Pointer(Pointer::Down, 18, 3));
    assert_eq!(csi("<32;19;4M"), Key::Pointer(Pointer::Drag, 18, 3));
    assert_eq!(csi("<0;19;4m"), Key::Pointer(Pointer::Up, 18, 3));
    assert_eq!(csi("15;2R"), Key::Cursor(14));
    for invalid in [
        "<0;0;20M",
        "<0;1;M",
        "<0;1;2;3M",
        "<0;1;2x",
        "<0;65536;3M",
        "<1;2;3M",
        "<2;3;4M",
        "<4;1;2M",
        "<35;3;2M",
        "0;3R",
    ] {
        assert_eq!(csi(invalid), Key::Ignore);
    }
    assert_eq!(csi("27;5;102~"), Key::Ctrl('f'));
    assert_eq!(csi("102:70;5:1u"), Key::Ctrl('f'));
    assert_eq!(csi("102:70;5:3u"), Key::Ignore);
    assert_eq!(csi("27;2;13~"), Key::Newline);
    assert_eq!(csi("97;1u"), Key::Text("a".into()));
    assert_eq!(csi("27u"), Key::Escape);
}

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

impl Key {
    pub fn card_action(&self) -> Option<crate::Action> {
        use crate::Action;
        Some(match self {
            Self::Tab | Self::Down => Action::Next,
            Self::BackTab | Self::Up => Action::Previous,
            Self::Home => Action::First,
            Self::End => Action::Last,
            Self::Left => Action::Left,
            Self::Right => Action::Right,
            Self::Text(s) if s == " " => Action::Toggle,
            Self::Enter => Action::Accept,
            Self::Escape | Self::Ctrl('c' | 'g') => Action::Close,
            _ => return None,
        })
    }
}

/// Capture only slider tracks. A release never activates the button under it.
#[derive(Default)]
pub struct Capture(Option<(crate::Hit, usize)>);

impl Capture {
    pub fn active(&self) -> bool {
        self.0.is_some()
    }
    pub fn clear(&mut self) {
        self.0 = None;
    }

    /// A live update can move a track without resizing the terminal. Captured
    /// drags only survive while the same track occupies the same cells.
    pub fn reconcile(&mut self, hits: &[crate::Hit]) {
        if let Some((old, x)) = self.0 {
            self.0 = hits.iter().find(|h| old.same_track(**h)).map(|h| (*h, x));
        }
    }

    pub fn pointer(
        &mut self,
        event: Pointer,
        x: usize,
        target: Option<crate::Hit>,
    ) -> Option<(crate::Hit, bool)> {
        if event == Pointer::Down {
            self.0 = target.filter(|hit| hit.draggable(x)).map(|hit| (hit, x));
            return target.map(|hit| (hit, false));
        }
        let (hit, last) = self.0.take()?;
        if event == Pointer::Drag {
            self.0 = Some((hit, x));
        }
        (x != last).then_some((hit, true))
    }
}
