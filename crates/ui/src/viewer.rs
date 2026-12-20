use super::{receive, send};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
    time::Duration,
};
use tny_ui::{
    input::{self, Input, Key, Mode},
    kitty, palette,
    panel::Panel,
    tool::Document,
    *,
};
use tokio::{
    io::AsyncReadExt,
    net::{UnixListener, UnixStream},
    signal::unix::{SignalKind, signal},
    time::timeout,
};

pub fn graphics() -> bool {
    std::env::var_os("KITTY_WINDOW_ID").is_some()
        || std::env::var_os("REX_SESSION_ID").is_some()
        || std::env::var("TERM").is_ok_and(|s| s.contains("kitty"))
        || std::env::var("TERM_PROGRAM").is_ok_and(|s| {
            matches!(
                s.to_ascii_lowercase().as_str(),
                "kitty" | "rex" | "ghostty" | "wezterm"
            )
        })
}

struct Screen {
    _mode: Mode,
    light: bool,
    graphics: bool,
    previous: Vec<String>,
    dims: (usize, usize),
}

impl Screen {
    fn enter() -> Result<Self> {
        ensure!(
            io::stdin().is_terminal() && io::stdout().is_terminal(),
            "open a terminal for the viewer or use render"
        );
        let screen = Self {
            _mode: Mode::enter(true)?,
            light: false,
            graphics: graphics(),
            previous: Vec::new(),
            dims: (0, 0),
        };
        let mut out = io::stdout().lock();
        write!(
            out,
            "\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[?1002h\x1b[?1006h{}",
            kitty::QUERY
        )?;
        out.flush()?;
        Ok(screen)
    }

    fn draw(&mut self, panel: Option<&mut Panel>, size: (usize, usize)) -> io::Result<()> {
        let (w, h) = size;
        let width = w.min(88);
        let left = (w - width) / 2;
        let rows = if let Some(panel) = panel {
            panel.draw(width, h, self.graphics)
        } else {
            vec![
                format!(" {MINT}▞{SKY}▚  {BOLD}tny-ui{CLEAR}"),
                format!(
                    " {SOFT}{}{CLEAR}",
                    clip("Waiting for a card · Esc to exit", width - 1)
                ),
            ]
        };
        // Slow links should carry only changed rows during a drag. A full redraw
        // also retires an old Kitty placement when switching documents.
        let clear = self.dims != size || self.previous.len() != rows.len();
        let mut frame = String::new();
        if clear {
            frame.push_str("\x1b[2J");
        }
        for (i, row) in rows.iter().enumerate() {
            if !clear && self.previous[i] == *row {
                continue;
            }
            if !row.is_empty() || !clear {
                frame.push_str(&format!("\x1b[{};{}H\x1b[2K{row}{CLEAR}", i + 1, left + 1));
            }
        }
        self.previous = rows;
        self.dims = size;
        if frame.is_empty() {
            return Ok(());
        }
        frame.insert_str(0, "\x1b[?2026h");
        frame.push_str("\x1b[H\x1b[?2026l");
        let mut out = io::stdout().lock();
        if self.light {
            out.write_all(&palette::on_light(frame.as_bytes()))?;
        } else {
            out.write_all(frame.as_bytes())?;
        }
        out.flush()
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let mut out = io::stdout().lock();
        let _ = write!(out, "\x1b[?2026l\x1b[?1002l\x1b[?1006l\x1b[?1049l");
        let _ = out.flush();
    }
}

struct Socket(PathBuf);
impl Drop for Socket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub async fn listen(path: PathBuf) -> Result<()> {
    let server = UnixListener::bind(&path)?;
    let _cleanup = Socket(path);
    run(Some(server), None).await?;
    Ok(())
}

pub async fn view(doc: Document) -> Result<()> {
    let result = run(None, Some(Panel::new(doc))).await?;
    super::output(&result.to_string())?;
    Ok(())
}

async fn run(server: Option<UnixListener>, mut panel: Option<Panel>) -> Result<Value> {
    let mut stop = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let mut resize = signal(SignalKind::window_change())?;
    let mut screen = Screen::enter()?;
    let mut input = Input::new()?;
    let mut peer: Option<UnixStream> = None;
    let cancelled = json!({"status":"cancelled"});
    loop {
        let dims = input::size();
        screen.draw(panel.as_mut(), dims)?;
        let first = tokio::select! {
            _ = stop.recv() => return Ok(cancelled),
            _ = hangup.recv() => return Ok(cancelled),
            _ = resize.recv() => continue,
            _ = async {peer.as_mut().unwrap().read_u8().await}, if peer.is_some() => {
                // EOF from a cancelled call. Discard its edits and all hit targets.
                panel = None;
                peer = None;
                continue;
            }
            incoming = async {server.as_ref().unwrap().accept().await}, if server.is_some() => {
                let (mut stream,_) = incoming?;
                if peer.is_some() {
                    let _ = send(&mut stream, &json!({"error":"viewer busy"})).await;
                    continue;
                }
                let Ok(Ok(data)) = timeout(Duration::from_secs(3), receive(&mut stream)).await else { continue };
                match Document::parse(data) {
                    Ok(doc) => {
                        let mut next = Panel::new(doc);
                        screen.previous.clear();
                        screen.draw(Some(&mut next), dims)?;
                        if next.interactive() {
                            peer = Some(stream);
                        } else {
                            let _ = send(&mut stream, &json!({"status":"displayed"})).await;
                        }
                        panel = Some(next);
                    }
                    Err(e) => { let _ = send(&mut stream, &json!({"error":single(&format!("{e:#}"))})).await; }
                }
                continue;
            }
            byte = input.byte() => match byte {Some(b) => b, None => return Ok(cancelled)}
        };
        let mut key = input.decode(first).await?;
        match &mut key {
            Key::Graphics => {
                screen.graphics = true;
                screen.previous.clear();
            }
            Key::Palette => {
                write!(io::stdout(), "{}", palette::QUERY)?;
                io::stdout().flush()?;
            }
            Key::Osc(s) => {
                if let Some(light) = palette::light_background(s) {
                    screen.light = light;
                    screen.previous.clear();
                }
            }
            Key::Ctrl('c' | 'd') => {
                if let Some(mut stream) = peer.take() {
                    let _ = send(&mut stream, &cancelled).await;
                }
                return Ok(cancelled);
            }
            Key::Escape if panel.is_none() => return Ok(cancelled),
            Key::Pointer(event, x, _) => {
                let left = dims.0.saturating_sub(88) / 2;
                if input::size() != dims || *event == input::Pointer::Down && *x < left {
                    continue;
                }
                *x = x.saturating_sub(left);
            }
            _ => {}
        }
        if let Some(outcome) = panel.as_mut().and_then(|p| p.event(&key)) {
            let result = outcome.json();
            if server.is_none() {
                return Ok(result);
            }
            if let Some(mut stream) = peer.take() {
                let _ = send(&mut stream, &result).await;
            }
            panel = None;
        }
    }
}
