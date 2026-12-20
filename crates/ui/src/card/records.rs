//! The streaming unit is a validated record. In a *new* card the closed
//! children of a still-open array may also be interactive. A replacement is
//! atomic, since a missing field may still arrive later in the record.
use super::*;

pub(super) const LIMIT: usize = 32768;

impl Card {
    pub(super) fn decode(raw: &str) -> serde_json::Result<Self> {
        let mut card: Card = serde_json::from_str(raw)?;
        // Some models repeat the same compact list as checks and choices.
        if !card.checks.is_empty()
            && card.choices.len() == card.checks.len()
            && card
                .choices
                .iter()
                .zip(&card.checks)
                .all(|(a, b)| a.key.id().is_none() && b.key.id().is_none() && a.label == b.label)
        {
            card.choices.clear();
        }
        Ok(card)
    }
}

// Only supply missing container delimiters. Never finish a string, number,
// boolean, item, or callback on behalf of the model. Serde validates the
// resulting prefix using exactly the same schema as a complete card.
pub(super) fn prefix(raw: &str, after: usize) -> Option<Card> {
    let mut depth = 0usize;
    let mut string = false;
    let mut escape = false;
    let mut end = None;
    for (i, b) in raw.bytes().enumerate() {
        if string {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                string = false;
            }
            continue;
        }
        match b {
            b'"' => string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                match depth {
                    0 => return None,
                    1 => end = Some((i + 1, "}")),
                    2 => end = Some((i + 1, "]}")),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let (n, suffix) = end?;
    if n <= after {
        return None;
    }
    let card = Card::decode(&format!("{}{suffix}", &raw[..n])).ok()?;
    (card.controls() > 0 && card.valid()).then_some(card)
}

#[derive(Default)]
pub(crate) struct LiveFence {
    pub(crate) marker: String,
    // Only the unfinished record is buffered, even during a long stream.
    object: String,
    seen: BTreeSet<String>,
    provisional: Option<String>,
    // The current line is presented again on each frame. Only examine new
    // boundaries, or the same controls would be remounted on every idle tick.
    inspected: usize,
    settled: bool,
    static_rows: Canvas,
}

impl LiveFence {
    pub(crate) fn new(marker: &str) -> Self {
        Self {
            marker: marker.to_owned(),
            ..Self::default()
        }
    }

    pub(crate) fn rows(&self, width: usize) -> Vec<String> {
        self.static_rows.render(width)
    }

    pub(crate) fn line(
        &mut self,
        line: &str,
        complete: bool,
        active: &mut Canvas,
        archived: &BTreeSet<String>,
    ) {
        let start = self.object.len();
        let len = start + line.len();
        let previous = std::mem::replace(&mut self.inspected, len);
        // A completed or rejected record still owns the rest of this line.
        // Never interpret trailing bytes on it as a second card.
        if !self.settled {
            if len > LIMIT {
                self.reject(active);
                active.change.notice = Some("Card exceeds 32 KiB");
                self.settled = true;
            } else if complete || line[previous.saturating_sub(start)..].contains(['}', ']']) {
                self.object.push_str(line);
                self.settled = self.inspect(previous, complete, active, archived);
                if !complete {
                    self.object.truncate(start);
                }
            }
        }
        if complete {
            if self.settled {
                self.object.clear();
                self.settled = false;
            } else {
                self.object.push('\n');
            }
            self.inspected = self.object.len();
        }
    }

    // A complete object needs neither a newline nor a closing fence.
    fn inspect(
        &mut self,
        previous: usize,
        complete: bool,
        active: &mut Canvas,
        archived: &BTreeSet<String>,
    ) -> bool {
        if self.object.trim().is_empty() {
            return true;
        }
        match Card::decode(&self.object) {
            Ok(c) if c.controls() > 0 && archived.contains(&c.id) => {
                self.provisional = None;
            }
            Ok(c) if c.valid() && (self.seen.len() < MAX_CARDS || self.seen.contains(&c.id)) => {
                self.publish(c, active);
                self.provisional = None;
            }
            Err(e) if e.is_eof() => {
                if let Some(c) = prefix(&self.object, previous)
                    && !archived.contains(&c.id)
                    && (self.provisional.as_ref() == Some(&c.id)
                        || (active.slot(&c.id).is_none()
                            && !self.seen.contains(&c.id)
                            && active.blocks.len() < MAX_CARDS
                            && self.seen.len() < MAX_CARDS))
                {
                    self.provisional = Some(c.id.clone());
                    self.publish(c, active);
                }
                return false;
            }
            // A structurally invalid replacement cannot disturb an existing
            // form. Withdraw an invalid first preview immediately.
            Err(_) if !complete && !self.object.trim_end().ends_with('}') => return false,
            _ => self.reject(active),
        }
        true
    }

    fn publish(&mut self, c: Card, active: &mut Canvas) {
        self.seen.insert(c.id.clone());
        let old = self.static_rows.slot(&c.id);
        let slot = active.slot(&c.id);
        if c.controls() > 0 {
            if slot.is_none() && active.blocks.len() >= MAX_CARDS {
                active.change.notice = Some("Limit of 12 live cards reached");
                return;
            }
            if let Some(i) = old {
                self.static_rows.blocks.remove(i);
            }
            active.revise(vec![Block::Card(Box::new(c))], Update::Records);
        } else {
            if slot.is_some() {
                active.retire(&c.id);
            }
            let block = Block::Card(Box::new(c));
            if let Some(i) = old {
                self.static_rows.blocks[i] = block;
            } else {
                self.static_rows.blocks.push(block);
            }
        }
    }

    pub(crate) fn reject(&mut self, active: &mut Canvas) {
        if let Some(id) = self.provisional.take() {
            if active.slot(&id).is_some() {
                active.retire(&id);
                active.change.notice = Some("Invalid card · changes discarded");
            }
        } else if !self.object.trim().is_empty() {
            // A truncated replacement may not even contain parseable JSON.
            // Keep existing forms usable and keep the broken record out of chat.
            if active.controls() > 0 || !self.seen.is_empty() {
                active.change.notice = Some("Invalid card update ignored");
            } else {
                self.static_rows
                    .blocks
                    .push(Block::Prose(std::mem::take(&mut self.object)));
            }
        }
    }
}
