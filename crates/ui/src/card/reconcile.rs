//! Reconcile only complete, validated replacements. The presenter never has to
//! guess which old row, if any, the new model was referring to.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Revision(u64);

impl Default for Revision {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// A model update may revise an existing card-owned span. It is never a send
/// action. An editor which no longer owns that span should leave the text alone.
#[derive(Default, Debug)]
pub struct CardChange {
    pub draft: Option<String>,
    pub notice: Option<&'static str>,
}

impl Values {
    pub(super) fn checked(&self, item: &Item<bool>) -> bool {
        navigation::checked(self.checks.get(&item.key).copied(), item.value)
    }

    pub(super) fn choose(&mut self, key: &Key, toggle: bool) {
        self.choice = if toggle && self.choice.as_ref() == Some(key) {
            None
        } else {
            Some(key.clone())
        };
    }

    // A default included in a user's draft has been accepted. New defaults
    // must never contradict the displayed draft or silently expand it.
    pub(super) fn commit(&mut self, card: &Card) {
        if let Some(s) = &card.slider {
            self.slider.get_or_insert(s.value);
        }
        self.draft_slider = self.slider;
        for item in &card.checks {
            if item.value {
                self.checks.entry(item.key.clone()).or_insert(true);
            }
        }
    }

    fn reconcile(&mut self, old: &Card, next: &Card) -> Option<&'static str> {
        let mut notice = None;
        let compatible = old
            .slider
            .as_ref()
            .zip(next.slider.as_ref())
            .filter(|(a, b)| a.key() == b.key());
        let mut clamp = |value: i32| {
            let Some((_, s)) = compatible else {
                notice = Some("Slider removed");
                return None;
            };
            let adjusted = navigation::constrain(value, s.min, s.max);
            if adjusted != value {
                notice = Some("Slider adjusted to new limits");
            }
            Some(adjusted)
        };
        self.slider = self.slider.and_then(&mut clamp);
        self.draft_slider = self.draft_slider.and_then(clamp);
        self.checks.retain(|key, checked| {
            let keep = next.checks.iter().any(|x| x.key == *key);
            if *checked && !keep {
                notice = Some("Selection removed");
            }
            keep
        });
        if let Some(key) = &self.choice {
            let prior = old.choices.iter().find(|x| x.key == *key);
            let current = next.choices.iter().find(|x| x.key == *key);
            if !navigation::same_reply(
                prior.map(|x| x.value.as_str()),
                current.map(|x| x.value.as_str()),
            ) {
                notice = Some(if current.is_some() {
                    "Reply changed · select again"
                } else {
                    "Selection removed"
                });
                self.choice = None;
            }
        }
        notice
    }
}

#[derive(PartialEq, Eq)]
pub(super) enum Update {
    Records,
    Withdraw,
    Partial,
    Snapshot,
}

impl Canvas {
    pub fn take_change(&mut self) -> CardChange {
        std::mem::take(&mut self.change)
    }

    pub(crate) fn replace_from(&mut self, next: Self) {
        self.revise(next.blocks, Update::Snapshot);
    }

    /// Show only the keys that operate on the current control.
    pub fn focus_hint(&self) -> &'static str {
        match self.anchor() {
            Some((id, Control::Choice(..)))
                if self
                    .blocks
                    .iter()
                    .any(|b| matches!(b, Block::Card(c) if c.id == id && c.comparison())) =>
            {
                "↑↓ compare · enter draft · space select · esc close"
            }
            Some((_, Control::Slider(_))) => "↑↓ choose · ←→ adjust · enter draft · esc close",
            _ => "↑↓ choose · space toggle · enter draft · esc close",
        }
    }

    fn anchor(&self) -> Option<(String, Control)> {
        if matches!(self.focus, Focus::Initial | Focus::Lost) {
            return None;
        }
        let mut index = self.selected;
        for b in &self.blocks {
            let Block::Card(c) = b else { continue };
            if index < c.controls() {
                return Some((c.id.clone(), c.control(index)?));
            }
            index -= c.controls();
        }
        None
    }

    fn locate(&self, (id, control): &(String, Control)) -> Option<usize> {
        let mut base = 0;
        for b in &self.blocks {
            let Block::Card(c) = b else { continue };
            if c.id == *id {
                return c.position(control).map(|i| base + i);
            }
            base += c.controls();
        }
        None
    }

    pub(super) fn slot(&self, id: &str) -> Option<usize> {
        self.blocks
            .iter()
            .position(|b| matches!(b, Block::Card(c) if c.id == id))
    }

    // A stream supplies a sequence of upserts. The snapshot API supplies a
    // whole document, including removals and changes in card order.
    pub(super) fn revise(&mut self, mut incoming: Vec<Block>, mode: Update) {
        let mut retain = Vec::new();
        if mode == Update::Partial {
            // An absent card in a prefix may still arrive. Count prior IDs
            // against the limit even for disjoint successive snapshots.
            let ids: BTreeSet<_> = incoming
                .iter()
                .filter_map(|b| match b {
                    Block::Card(card) => Some(&card.id),
                    _ => None,
                })
                .collect();
            for (index, b) in self.blocks.iter().enumerate() {
                if let Block::Card(c) = b
                    && c.controls() > 0
                    && self.provisional.as_ref() != Some(&c.id)
                    && !ids.contains(&c.id)
                {
                    retain.push(index);
                }
            }
            if retain.len() + ids.len() > MAX_CARDS {
                self.change.notice = Some("Limit of 12 live cards reached");
                return;
            }
        }
        let anchor = self.anchor();
        let prior = self.reply();
        for b in &mut incoming {
            let Block::Card(c) = b else { continue };
            if let Some(i) = self.slot(&c.id)
                && let Block::Card(old) = &self.blocks[i]
            {
                if let Some((a, b)) = old.slider.as_ref().zip(c.slider.as_mut())
                    && a.key() == b.key()
                    && (a.min, a.max) == (b.min, b.max)
                {
                    b.track = a.track;
                }
                if let Some(v) = self.values.get_mut(&c.id)
                    && let Some(message) = v.reconcile(old, c)
                {
                    self.change.notice = Some(message);
                }
            }
        }
        if matches!(mode, Update::Records | Update::Withdraw) {
            for block in incoming {
                let Block::Card(card) = block else { continue };
                if let Some(i) = self.slot(&card.id) {
                    if mode == Update::Withdraw {
                        self.blocks.remove(i);
                    } else {
                        self.blocks[i] = Block::Card(card);
                    }
                } else if mode == Update::Records {
                    self.blocks.push(Block::Card(card));
                }
            }
        } else {
            if !retain.is_empty() {
                incoming.extend(
                    self.blocks
                        .drain(..)
                        .enumerate()
                        .filter_map(|(i, block)| retain.contains(&i).then_some(block)),
                );
            }
            self.blocks = incoming;
        }
        self.values.retain(|id, _| {
            self.blocks
                .iter()
                .any(|b| matches!(b, Block::Card(c) if c.id == *id && c.controls() != 0))
        });
        self.revision = Revision::default();
        if let Some(key) = anchor {
            if let Some(index) = self.locate(&key) {
                self.selected = index;
            } else {
                self.selected = 0;
                if self.focus == Focus::Active {
                    self.change.notice.get_or_insert("Focused option changed");
                }
                self.focus = Focus::Lost;
            }
        }
        let now = self.reply();
        if now != prior {
            self.change.draft = Some(now);
            self.change.notice.get_or_insert("Card draft updated");
        }
    }
}
