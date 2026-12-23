//! Platform-neutral terminal keys and pointer captures. The POSIX driver is
//! available on Unix. Other hosts can translate their own event streams.
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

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
