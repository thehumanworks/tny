//! Semantic views of the same cards and edits that drive terminal layout.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};

impl Key {
    // A compact slider may share its name with a check. Explicit IDs and
    // compact labels occupy distinct namespaces. Preserve byte identity in
    // clients whose string equality normalises Unicode.
    fn token(&self, kind: &str) -> String {
        let (namespace, key) = match self {
            Self::Id(id) => ("id", id),
            Self::Label(label) => ("label", label),
        };
        format!("{kind}:{namespace}:{}", URL_SAFE_NO_PAD.encode(key))
    }
}

impl Card {
    fn snapshot(&self, values: &Values) -> Value {
        let metrics: Vec<_> = self
            .metrics
            .iter()
            .map(|(label, cell)| (single(label), single(&cell.label(self.units.get(label)))))
            .collect();
        let table: Vec<Vec<_>> = self
            .table
            .iter()
            .map(|row| row.iter().map(|cell| single(&cell.label(None))).collect())
            .collect();
        let slider = self.slider.as_ref().map(|s| {
            json!({
                "id":s.key().token("slider"), "label":single(&s.name),
                "min":s.min, "max":s.max, "value":values.slider.unwrap_or(s.value)
            })
        });
        let checks: Vec<_> = self.checks.iter().map(|item| json!({
            "id":item.key.token("check"), "label":single(&item.label), "checked":values.checked(item)
        })).collect();
        let choices: Vec<_> = self.choices.iter().map(|item| json!({
            "id":item.key.token("choice"), "label":single(&item.label), "reply":single(&item.value),
            "selected":values.choice.as_ref() == Some(&item.key)
        })).collect();
        json!({
            "kind":"card", "id":self.id, "title":single(&self.title), "text":clean(&self.text),
            "badge":single(&self.badge), "accent":self.accent, "density":self.density,
            "metrics":metrics, "units":self.units, "table":table,
            "trend":self.trend.iter().map(|n| n.0).collect::<Vec<_>>(),
            "bars":self.bars.iter().map(|(label,n)| (single(label),n.0)).collect::<Vec<_>>(),
            "steps":self.steps.iter().map(|(label,state)| (single(label),state)).collect::<Vec<_>>(),
            "progress":self.progress.map(|n| n.0), "slider":slider, "checks":checks, "choices":choices
        })
    }
}

impl Canvas {
    /// Ordered, layout-independent prose and live cards. Control IDs are
    /// opaque, scoped to a card and stable across reordering. The host owns
    /// the originating turn and revision. A snapshot grants no authority.
    pub fn snapshot(&self) -> Vec<Value> {
        let defaults = Values::default();
        self.blocks
            .iter()
            .map(|block| match block {
                Block::Prose(text) => json!({"kind":"prose", "text":text}),
                Block::Card(card) => card.snapshot(self.values.get(&card.id).unwrap_or(&defaults)),
                #[cfg(feature = "terminal")]
                Block::Preview(doc) => json!({"kind":"preview","document":doc}),
            })
            .collect()
    }

    /// Apply an explicit gesture to the current snapshot and return the
    /// combined unsent draft. Pass a boolean for a check, an integer for a
    /// slider, or null to toggle a choice. Reject stale revisions at the host
    /// before dispatch, even when both IDs still exist.
    pub fn interact(&mut self, card: &str, control: &str, value: Value) -> Result<String, String> {
        let Some(Block::Card(c)) = self.slot(card).map(|i| &self.blocks[i]) else {
            return Err("Unknown card".into());
        };
        let values = self.values.entry(c.id.clone()).or_default();
        if let Some(s) = &c.slider
            && s.key().token("slider") == control
        {
            let n = value
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .filter(|n| (s.min..=s.max).contains(n))
                .ok_or("Invalid slider value")?;
            values.slider = Some(n);
        } else if let Some(item) = c.checks.iter().find(|i| i.key.token("check") == control) {
            let checked = value.as_bool().ok_or("Expected a boolean")?;
            values.checks.insert(item.key.clone(), checked);
        } else if let Some(item) = c.choices.iter().find(|i| i.key.token("choice") == control) {
            if !value.is_null() {
                return Err("Expected null to toggle a choice".into());
            }
            values.choose(&item.key, true);
        } else {
            return Err("Unknown card control".into());
        }
        values.commit(c);
        Ok(self.reply())
    }
}
