use super::{Completion, Kind, Outcome, Session, Value, control};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Host-translated input. Send pasted text as a single Text event, including
/// spaces. Only a physical Space key should be translated to Toggle.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Next,
    Prev,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Backspace,
    Delete,
    Activate,
    Toggle,
    Cancel,
    Reset,
    Submit,
    Focus,
    Blur,
    Text { text: String },
    Set { id: String, value: Value },
    Pointer { x: usize, y: usize, phase: String },
}

/// A zero-based row segment in the most recent frame. The horizontal interval
/// starts at x and has width cells. An option carries its stable choice value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Hit {
    pub id: String,
    pub kind: Kind,
    pub x: usize,
    pub y: usize,
    pub width: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub option: Option<String>,
    #[serde(skip)]
    pub(super) bytes: Option<std::ops::Range<usize>>,
    #[serde(skip)]
    pub(super) track: bool,
}

impl Hit {
    pub fn draggable(&self) -> bool {
        self.track && self.width >= 2
    }
}

#[derive(Default)]
pub(super) struct View {
    pub width: usize,
    pub hits: Vec<Hit>,
    pub image_rows: Vec<std::ops::Range<usize>>,
    pub top: usize,
    pub height: usize,
    pub total: usize,
    pub capture: Option<Hit>,
}

impl View {
    pub fn invalidate(&mut self) {
        self.hits.clear();
        self.capture = None;
    }

    fn page_top(&self, up: bool) -> usize {
        // Normally retain one text row. If this edge cuts an image, keep
        // its visible fragment so the next page includes the entire image.
        let edge = if up {
            self.top
        } else {
            self.top.saturating_add(self.height)
        };
        let overlap = self
            .image_rows
            .iter()
            .filter(|rows| rows.start < edge && edge < rows.end)
            .map(|rows| {
                if up {
                    rows.end - edge
                } else {
                    edge - rows.start
                }
            })
            .max()
            .unwrap_or(1);
        let step = self.height.saturating_sub(overlap).max(1);
        if up {
            self.top.saturating_sub(step)
        } else {
            self.top
                .saturating_add(step)
                .min(self.total.saturating_sub(self.height))
        }
    }
}

impl Session {
    fn live_index(&self, id: &str) -> Result<usize, String> {
        if !self.active || !self.interactive() {
            return Err("No active session".into());
        }
        self.controls
            .iter()
            .position(|c| c.id() == id)
            .ok_or_else(|| "Unknown control".into())
    }

    /// Press a named button without moving focus or synthesizing pointer input.
    /// As with [Self::handle], the host must first verify instance and revision.
    pub fn activate_button(&mut self, id: &str) -> Result<Option<Outcome>, String> {
        let i = self.live_index(id)?;
        if self.controls[i].node.kind != Kind::Button {
            return Err("Expected a button".into());
        }
        self.view.invalidate();
        self.edit(i, Event::Activate)
    }

    /// Acknowledge a changed field on the verified revision. A repeated
    /// confirmation cannot toggle a checkbox or activate a replacement button.
    pub fn confirm_field(&mut self, id: &str) -> Result<(), String> {
        let i = self.live_index(id)?;
        if !self.controls[i].needs_review() {
            return Err("No pending review".into());
        }
        self.view.invalidate();
        self.controls[i].confirm()
    }

    /// A successful terminal event closes the session before returning. Later
    /// input, including a duplicate submit or cancel, fails closed.
    pub fn handle(&mut self, event: Event) -> Result<Option<Outcome>, String> {
        if self.completion.is_some() || self.instance.is_empty() {
            return Err("No live session".into());
        }
        match event {
            Event::Cancel => {
                self.completion = Some(Completion::Cancelled);
                self.view.invalidate();
                return Ok(Some(Outcome::Cancelled));
            }
            Event::Focus | Event::Blur => {
                self.active = matches!(event, Event::Focus);
                self.view.invalidate();
                return Ok(None);
            }
            _ if !self.active => return Ok(None),
            Event::Pointer { x, y, phase } => return self.pointer(x, y, &phase),
            _ => {}
        }
        self.view.invalidate();
        let count = self.controls.len();
        match event {
            Event::Submit => return self.submit(self.selected),
            Event::Reset => {
                for (control, initial) in self
                    .controls
                    .iter_mut()
                    .zip(control::collect(&self.document))
                {
                    control.reset(initial);
                }
            }
            Event::Set { id, value } => {
                let c = self
                    .controls
                    .iter_mut()
                    .find(|c| c.id() == id)
                    .ok_or("Unknown field")?;
                c.set(value)?;
            }
            Event::PageUp | Event::PageDown => {
                let next = self.view.page_top(matches!(event, Event::PageUp));
                if self.view.top != next {
                    self.view.top = next;
                    self.selected = None;
                }
            }
            _ if count == 0 => {}
            Event::Next | Event::Down => {
                self.selected = Some(self.selected.map_or(0, |i| (i + 1) % count))
            }
            Event::Prev | Event::Up => {
                self.selected = Some(self.selected.map_or(count - 1, |i| (i + count - 1) % count))
            }
            Event::Home | Event::End if self.selected.is_none() => {
                self.selected = Some(if matches!(event, Event::Home) {
                    0
                } else {
                    count - 1
                });
            }
            _ => {
                if let Some(i) = self.selected {
                    return self.edit(i, event);
                }
            }
        }
        Ok(None)
    }

    fn edit(&mut self, index: usize, event: Event) -> Result<Option<Outcome>, String> {
        let c = &mut self.controls[index];
        match (c.node.kind, event) {
            (_, Event::Activate) if c.needs_review() => c.confirm()?,
            (Kind::Button, Event::Activate) => {
                return match c.node.attr("action") {
                    Some("submit") => self.submit(Some(index)),
                    Some("reset") => self.handle(Event::Reset),
                    Some("cancel") => self.handle(Event::Cancel),
                    _ => Err("Unknown action".into()),
                };
            }
            (Kind::Check, Event::Toggle | Event::Activate) => {
                c.set(Value::Bool(c.value != true))?
            }
            (Kind::Choice, Event::Left) => c.choose(false)?,
            (
                Kind::Series,
                key @ (Event::Left | Event::Right | Event::Home | Event::End | Event::Toggle),
            ) => c.move_sample(key)?,
            (Kind::Choice, Event::Right | Event::Activate | Event::Toggle) => c.choose(true)?,
            (Kind::Choice, Event::Delete | Event::Backspace) if !c.value.is_null() => {
                c.set(Value::Null)?
            }
            (Kind::Slider, key @ (Event::Left | Event::Right | Event::Home | Event::End)) => {
                let (lo, hi) = c.bounds();
                let value = match key {
                    Event::Left => c.integer().saturating_sub(1).max(lo),
                    Event::Right => c.integer().saturating_add(1).min(hi),
                    Event::Home => lo,
                    _ => hi,
                };
                if value != c.integer() {
                    c.set(value.into())?;
                }
            }
            (Kind::Input, Event::Home) => c.caret = 0,
            (Kind::Input, Event::End) => c.caret = c.value.as_str().unwrap().len(),
            (Kind::Input, Event::Left) => c.caret = c.left(),
            (Kind::Input, Event::Right) => c.caret = c.right(),
            (Kind::Input, Event::Delete) => c.splice(c.caret, c.right(), "")?,
            (Kind::Input, Event::Backspace) => c.splice(c.left(), c.caret, "")?,
            (Kind::Input, Event::Text { text }) => c.splice(c.caret, c.caret, &text)?,
            (Kind::Input, Event::Toggle) => c.splice(c.caret, c.caret, " ")?,
            (Kind::Input, Event::Activate) => return self.handle(Event::Next),
            (_, Event::Home) => self.selected = Some(0),
            (_, Event::End) => self.selected = Some(self.controls.len() - 1),
            _ => {}
        }
        Ok(None)
    }

    fn pointer(&mut self, x: usize, y: usize, phase: &str) -> Result<Option<Outcome>, String> {
        let capture = self.view.capture.take();
        let hit = match phase {
            "down" => self
                .view
                .hits
                .iter()
                .find(|h| h.y == y && (h.x..h.x + h.width).contains(&x))
                .cloned(),
            "drag" | "up" => capture,
            _ => return Err("Expected down, drag or up".into()),
        };
        let Some(hit) = hit else { return Ok(None) };
        let Some(i) = self.controls.iter().position(|c| c.id() == hit.id) else {
            return Ok(None);
        };
        self.selected = Some(i);
        let c = &mut self.controls[i];
        if hit.draggable() {
            let (lo, hi) = c.bounds();
            let span = (hit.width - 1) as i64;
            let offset = x.saturating_sub(hit.x).min(hit.width - 1) as i64;
            let n = i64::from(lo) + ((i64::from(hi) - i64::from(lo)) * offset + span / 2) / span;
            c.set(n.into())?;
            if phase != "up" {
                self.view.capture = Some(hit);
            }
        } else {
            self.view.invalidate();
            match c.node.kind {
                Kind::Input => {
                    if let Some(bytes) = hit.bytes {
                        let mut col = hit.x;
                        c.caret = bytes.start;
                        for g in c.value.as_str().unwrap()[bytes].graphemes(true) {
                            col += g.width();
                            if col > x {
                                break;
                            }
                            c.caret += g.len();
                        }
                    }
                }
                Kind::Choice | Kind::Series => {
                    if let Some(value) = hit.option {
                        c.set(value.into())?;
                    }
                }
                Kind::Check => return self.edit(i, Event::Toggle),
                Kind::Button => return self.edit(i, Event::Activate),
                _ => {}
            }
        }
        Ok(None)
    }
}

#[test]
fn capture_ends_on_focus_loss_replacement_or_geometry_invalidation() {
    use crate::document::snippet;
    let source = r#"<form id="r">
        <slider id="s" label="Amount" min="-2147483648" max="2147483647" value="0" />
        <button action="submit">Go</button>
    </form>"#;
    let mut session = Session::new(snippet(source).unwrap(), "a", 0);
    let track = Hit {
        id: "s".into(),
        kind: Kind::Slider,
        x: 4,
        y: 1,
        width: 15,
        option: None,
        bytes: None,
        track: true,
    };
    let button = Hit {
        id: "submit".into(),
        kind: Kind::Button,
        x: 2,
        y: 2,
        width: 9,
        track: false,
        ..track.clone()
    };
    let pointer = |phase: &str, x, y| Event::Pointer {
        phase: phase.into(),
        x,
        y,
    };
    for interrupt in 0..3 {
        session.view.hits = vec![track.clone(), button.clone()];
        session.handle(pointer("down", 4, 1)).unwrap();
        assert_eq!(session.values()["s"], i32::MIN);
        session.handle(pointer("drag", usize::MAX, 2)).unwrap();
        assert_eq!(session.values()["s"], i32::MAX);
        match interrupt {
            0 => {
                session.handle(Event::Blur).unwrap();
                session.handle(Event::Focus).unwrap();
            }
            1 => session.replace(snippet(source).unwrap(), 1).unwrap(),
            _ => session.view.invalidate(),
        }
        assert_eq!(session.handle(pointer("up", 4, 2)), Ok(None));
        assert_eq!(session.values()["s"], i32::MAX);
        assert!(session.interactive());
    }
}
