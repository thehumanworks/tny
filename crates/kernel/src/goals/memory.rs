use super::{check, journal, store};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Note {
    key: String,
    text: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    id: String,
    goal: String,
    created: u64,
    note: Note,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Memory {
    pending: Vec<Entry>,
    saved: Vec<Entry>,
}

impl Memory {
    pub(super) fn expire(&mut self, now: u64) {
        self.pending
            .retain(|e| now.saturating_sub(e.created) < 7 * 86400);
    }

    pub(super) fn propose(&mut self, note: Note, goal: &str, now: u64) -> Result<()> {
        store::name(&note.key)?;
        check(&note.text, 512)?;
        if self
            .saved
            .iter()
            .chain(&self.pending)
            .any(|e| e.note == note)
        {
            return Ok(());
        }
        let entry = Entry {
            id: journal::id()?,
            goal: goal.into(),
            created: now,
            note,
        };
        self.pending.retain(|e| e.note.key != entry.note.key);
        self.pending.push(entry);
        if self.pending.len() > 32 {
            self.pending.remove(0);
        }
        Ok(())
    }

    pub(super) fn keep(&mut self, id: &str) -> Result<Value> {
        let i = self
            .pending
            .iter()
            .position(|e| e.id == id)
            .context("unknown or expired candidate")?;
        let entry = self.pending.remove(i);
        self.saved.retain(|e| e.note.key != entry.note.key);
        ensure!(self.saved.len() < 128, "forget an older memory first");
        let result = json!(entry);
        self.saved.push(entry);
        Ok(result)
    }

    pub(super) fn forget(&mut self, id: &str) -> Result<Value> {
        for entries in [&mut self.pending, &mut self.saved] {
            if let Some(i) = entries.iter().position(|e| e.id == id) {
                entries.remove(i);
                return Ok(json!({"forgotten":id}));
            }
        }
        anyhow::bail!("unknown memory")
    }

    pub(super) fn recall(&self, goal: &str) -> Vec<Note> {
        let words = |s: &str| {
            s.split(|ch: char| !ch.is_alphanumeric())
                .filter(|s| s.chars().count() >= 4)
                .map(str::to_lowercase)
                .collect::<std::collections::BTreeSet<_>>()
        };
        let query = words(goal);
        let mut matches = self
            .saved
            .iter()
            .rev()
            .filter_map(|e| {
                let score = query
                    .intersection(&words(&format!("{} {}", e.note.key, e.note.text)))
                    .count();
                (score > 0).then_some((score, &e.note))
            })
            .collect::<Vec<_>>();
        matches.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        matches
            .into_iter()
            .take(3)
            .map(|(_, note)| note.clone())
            .collect()
    }
}
