use super::{
    display::ImageMode,
    terminal::{Screen, interruptible},
    transport::{receive, send},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{io, path::PathBuf, time::Duration};
use tny_ui::{
    input::{self, Key},
    panel::Panel,
    tool::Document,
    ui::{Session, Theme},
    *,
};
use tokio::{
    io::AsyncReadExt,
    net::{UnixListener, UnixStream},
    signal::unix::{SignalKind, signal},
    time::timeout,
};
use unicode_width::UnicodeWidthStr;

fn controls(interactive: bool, width: usize) -> &'static str {
    let hints: &[&str] = if interactive {
        &[
            "Tab move   ←→ change   Space toggle   Enter select   Esc cancel",
            "Tab move   Enter select   Esc cancel",
            "Tab move  Enter  Esc cancel",
            "Tab Enter Esc",
            "Tab Esc",
        ]
    } else {
        &[
            "PgUp/PgDn scroll   Esc close",
            "PgUp/PgDn  Esc",
            "Esc close",
        ]
    };
    hints
        .iter()
        .copied()
        .find(|hint| hint.width() <= width)
        .unwrap_or("Esc")
}

fn cancelled() -> Value {
    json!({"status":"cancelled"})
}

pub async fn review(
    session: Session,
    theme: Theme,
    mode: ImageMode,
    has_assets: bool,
    records: Option<&[&str]>,
) -> Result<Value> {
    interruptible(edit(session, theme, mode, has_assets, records), cancelled()).await
}

async fn edit(
    mut session: Session,
    theme: Theme,
    mode: ImageMode,
    has_assets: bool,
    records: Option<&[&str]>,
) -> Result<Value> {
    let mut resize = signal(SignalKind::window_change())?;
    let probe = has_assets && matches!(mode, ImageMode::Auto | ImageMode::Kitty);
    let (mut screen, mut input) = Screen::enter(probe)?;
    screen.set_theme(&theme);
    let mut notice = None;
    let mut detail = None;
    let mut offset: usize = 0;
    loop {
        let dims @ (width, height) = screen.size();
        let use_hint = height >= 4;
        let content = height - usize::from(use_hint);
        let mut copies = Vec::new();
        let (mut rows, cursor) = if let Some(line) = detail {
            let mut rows = wrap(line, width);
            offset = offset.min(rows.len().saturating_sub(content));
            (rows.drain(offset..).take(content).collect(), None)
        } else {
            let mut frame = session.render_copyable(width, content, &theme, screen.images(mode));
            copies = std::mem::take(&mut frame.copies);
            (
                if screen.colour() {
                    frame.ansi()
                } else {
                    frame.plain()
                },
                frame.cursor,
            )
        };
        if use_hint {
            let footer = if detail.is_some() {
                notice
                    .as_deref()
                    .unwrap_or("Enter back · ↑↓ scroll · Esc cancel")
            } else if records.is_some() && session.focus() == Some("sample") {
                notice
                    .as_deref()
                    .unwrap_or("Enter record · Tab submit · Esc cancel")
            } else {
                notice
                    .as_deref()
                    .unwrap_or_else(|| controls(session.interactive(), width))
            };
            rows.resize(content, String::new());
            if let Some(record) = detail
                && width >= 8
            {
                let column = width - CopyButton::LABEL.len() - 1;
                let hint = clip(footer, column - 1);
                let pad = " ".repeat(column - hint.width());
                rows.push(format!("{hint}{pad}{}", CopyButton::LABEL));
                copies.push(CopyButton {
                    row: content,
                    column,
                    text: record.into(),
                });
            } else {
                rows.push(clip(footer, width));
            }
        }
        screen.paint(dims, 0, rows, cursor)?;
        let first = tokio::select! {
            _ = resize.recv() => continue,
            byte = screen.next_byte(&mut input) => match byte? { Some(b) => b, None => return Ok(cancelled()) }
        };
        let key = input.decode(first).await?;
        if screen.consume(&key)? {
            continue;
        }
        if matches!(key, Key::Pointer(..)) && dims != screen.size() {
            continue;
        }
        if let Key::Pointer(input::Pointer::Down, x, y) = key
            && let Some(button) = copies.iter().find(|button| button.at(x, y))
        {
            notice = Some(screen.copy(&button.text).to_owned());
            continue;
        }
        if !session.interactive() && matches!(key, Key::Enter) {
            return Ok(json!({"status":"displayed"}));
        }
        let Some(event) = driver::event(&key) else {
            continue;
        };
        notice = None;
        if matches!(event, ui::Event::Blur) {
            detail = None;
        }
        if detail.is_some() && !matches!(event, ui::Event::Cancel | ui::Event::Focus) {
            match event {
                ui::Event::Activate => detail = None,
                ui::Event::Up => offset = offset.saturating_sub(1),
                ui::Event::Down => offset += 1,
                ui::Event::PageUp => offset = offset.saturating_sub(content),
                ui::Event::PageDown => offset += content,
                _ => {}
            }
            continue;
        }
        if let Some(records) = records
            && matches!(event, ui::Event::Activate)
            && session.focus() == Some("sample")
        {
            if let Some(index) = session.sample_index("sample") {
                detail = records.get(index).copied();
                offset = 0;
            } else {
                notice = Some("Select a sample first".into());
            }
            continue;
        }
        match session.handle(event) {
            Ok(Some(decision)) => {
                let mut result = json!(decision);
                if let Some(draft) = session.draft() {
                    result["draft"] = Value::String(draft);
                }
                return Ok(result);
            }
            Ok(None) => {}
            Err(error) => notice = Some(error),
        }
    }
}

fn draw(screen: &mut Screen, panel: Option<&mut Panel>, dims: (usize, usize)) -> io::Result<()> {
    let (w, h) = dims;
    let width = w.min(88);
    let left = (w - width) / 2;
    let rows = if let Some(panel) = panel {
        panel.draw_images(width, h, screen.images(ImageMode::Auto))
    } else {
        vec![
            format!(" {MINT}▞{SKY}▚  {BOLD}tny-ui{CLEAR}"),
            format!(
                " {SOFT}{}{CLEAR}",
                clip("Waiting for a card · Esc to exit", width - 1)
            ),
        ]
    };
    screen.paint(dims, left, rows, None)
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
    interruptible(run(Some(server), None), cancelled()).await?;
    Ok(())
}

pub async fn view(doc: Document) -> Result<()> {
    let result = interruptible(run(None, Some(Panel::new(doc))), cancelled()).await?;
    super::output(&result.to_string())?;
    Ok(())
}

async fn run(server: Option<UnixListener>, mut panel: Option<Panel>) -> Result<Value> {
    let mut resize = signal(SignalKind::window_change())?;
    let (mut screen, mut input) = Screen::enter(true)?;
    let mut peer: Option<UnixStream> = None;
    let cancelled = json!({"status":"cancelled"});
    loop {
        let dims = screen.size();
        draw(&mut screen, panel.as_mut(), dims)?;
        let first = tokio::select! {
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
                        screen.invalidate();
                        draw(&mut screen, Some(&mut next), dims)?;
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
            byte = screen.next_byte(&mut input) => match byte? {Some(b) => b, None => return Ok(cancelled)}
        };
        let mut key = input.decode(first).await?;
        if screen.consume(&key)? {
            continue;
        }
        match &mut key {
            Key::Ctrl('c' | 'd') => {
                if let Some(mut stream) = peer.take() {
                    let _ = send(&mut stream, &cancelled).await;
                }
                return Ok(cancelled);
            }
            Key::Escape if panel.is_none() => return Ok(cancelled),
            Key::Pointer(event, x, _) => {
                let left = dims.0.saturating_sub(88) / 2;
                if screen.size() != dims || *event == input::Pointer::Down && *x < left {
                    continue;
                }
                *x = x.saturating_sub(left);
            }
            _ => {}
        }
        if let Key::Pointer(input::Pointer::Down, x, y) = key
            && let Some(panel) = &mut panel
            && let Some(text) = panel.copy_at(x, y)
        {
            let notice = screen.copy(text);
            panel.copy_notice(notice);
            continue;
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
