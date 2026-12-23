//! Helpers for hosts that already own their terminal. These functions do
//! not read from a descriptor, probe capabilities, or write to stdout.
use crate::{
    document::Document,
    input::{Key, Pointer},
    ui::{Event, Images, Session, Theme},
};

/// Styled, read-only rendering for a transcript. An empty owner leaves this
/// session inactive, with no focus or actionable hit targets.
pub fn preview(document: &Document, width: usize) -> Vec<String> {
    Session::new(document.clone(), "", 0)
        .render(width, usize::MAX, &Theme::default(), Images::Text)
        .ansi()
}

/// Bracketed paste is always data. Only a physical keypress can activate a
/// control. Pass pointer coordinates relative to the most recent frame.
pub fn event(key: &Key) -> Option<Event> {
    Some(match key {
        Key::Ctrl('c' | 'g' | 'd') | Key::Escape => Event::Cancel,
        Key::Tab => Event::Next,
        Key::BackTab => Event::Prev,
        Key::Up => Event::Up,
        Key::Down => Event::Down,
        Key::Left => Event::Left,
        Key::Right => Event::Right,
        Key::Home => Event::Home,
        Key::End => Event::End,
        Key::PageUp | Key::WheelUp => Event::PageUp,
        Key::PageDown | Key::WheelDown => Event::PageDown,
        Key::Backspace => Event::Backspace,
        Key::Delete => Event::Delete,
        Key::Enter => Event::Activate,
        Key::Text(s) if s == " " => Event::Toggle,
        Key::Text(s) => Event::Text { text: s.clone() },
        Key::Paste(data) => Event::Text {
            text: std::str::from_utf8(data).ok()?.to_owned(),
        },
        Key::Focus(true) => Event::Focus,
        Key::Focus(false) => Event::Blur,
        Key::Pointer(kind, x, y) => Event::Pointer {
            x: *x,
            y: *y,
            phase: match kind {
                Pointer::Down => "down",
                Pointer::Drag => "drag",
                Pointer::Up => "up",
            }
            .into(),
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_and_terminal_replies_are_not_control_keys() {
        assert!(matches!(event(&Key::Text(" ".into())), Some(Event::Toggle)));
        for s in [" ", "\r", "hello\nworld", "\x1b[Z"] {
            assert!(
                matches!(event(&Key::Paste(s.as_bytes().to_vec())), Some(Event::Text {text}) if text == s)
            );
        }
        assert!(event(&Key::Paste(vec![0xff])).is_none());
        assert!(event(&Key::Graphics).is_none());
        assert!(event(&Key::Osc("title".into())).is_none());
    }
}
