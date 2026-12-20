//! Card-local keys. A legacy label and an explicit ID occupy distinct namespaces.
//! Rendering order is only a projection of identity, never the identity itself.
use super::*;

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub(super) enum Key {
    Id(String),
    Label(String),
}

impl Key {
    fn name(&self) -> (bool, &str) {
        match self {
            Self::Id(id) => (true, id),
            Self::Label(label) => (false, label),
        }
    }

    pub(super) fn id(&self) -> Option<&str> {
        match self {
            Self::Id(id) => Some(id),
            Self::Label(_) => None,
        }
    }
}

#[derive(Debug)]
pub(super) struct Item<T> {
    pub key: Key,
    pub label: String,
    pub value: T,
}

impl<T> Item<T> {
    fn position(items: &[Self], key: &Key) -> Option<usize> {
        let keys: Vec<_> = items.iter().map(|v| v.key.name()).collect();
        navigation::lookup(&keys, key.name(), keys.len())
    }

    pub(super) fn compact(label: String, value: T) -> Self {
        Self {
            key: Key::Label(label.clone()),
            label,
            value,
        }
    }
}

// Keep the compact pair wire format. Named items require exactly the fields
// for their kind, including a real ID, so a typo can't change the fallback key.
macro_rules! item {
    ($ty:ty, $field:ident) => {
        impl<'de> Deserialize<'de> for Item<$ty> {
            fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
                #[derive(Deserialize)]
                #[serde(untagged, deny_unknown_fields)]
                enum Wire {
                    Pair(String, $ty),
                    Named {
                        id: String,
                        label: String,
                        $field: $ty,
                    },
                }
                Ok(match Wire::deserialize(de)? {
                    Wire::Pair(label, value) => Self::compact(label, value),
                    Wire::Named { id, label, $field } => Self {
                        key: Key::Id(id),
                        label,
                        value: $field,
                    },
                })
            }
        }
    };
}

item!(bool, checked);
item!(String, reply);

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Control {
    Slider(Key),
    Check(Key),
    Choice(Key, String),
}

impl Slider {
    pub(super) fn key(&self) -> Key {
        self.id
            .as_ref()
            .map_or_else(|| Key::Label(self.name.clone()), |id| Key::Id(id.clone()))
    }
}

// Missing uses the legacy name. An explicitly supplied null is not a key.
pub(super) fn explicit_id<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(de).map(Some)
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 64 && single(id) == id
}

impl Card {
    pub(super) fn unique(&self) -> bool {
        let mut names = BTreeSet::new();
        let keys = self
            .checks
            .iter()
            .map(|i| &i.key)
            .chain(self.choices.iter().map(|i| &i.key));
        let keys: Vec<_> = keys
            .map(Key::name)
            .chain(
                self.slider
                    .as_ref()
                    .and_then(|s| s.id.as_deref())
                    .map(|id| (true, id)),
            )
            .collect();
        if keys.iter().any(|(explicit, s)| *explicit && !valid_id(s))
            || !navigation::unique(&keys, keys.len())
        {
            return false;
        }
        self.checks
            .iter()
            .map(|i| &i.label)
            .chain(self.choices.iter().map(|i| &i.label))
            .all(|s| !s.trim().is_empty() && s.len() <= 512 && names.insert(single(s)))
    }

    pub(super) fn control(&self, index: usize) -> Option<Control> {
        if index == 0
            && let Some(s) = &self.slider
        {
            return Some(Control::Slider(s.key()));
        }
        let i = index.checked_sub(usize::from(self.slider.is_some()))?;
        if let Some(check) = self.checks.get(i) {
            return Some(Control::Check(check.key.clone()));
        }
        self.choices
            .get(i - self.checks.len())
            .map(|item| Control::Choice(item.key.clone(), item.value.clone()))
    }

    pub(super) fn position(&self, control: &Control) -> Option<usize> {
        let start = usize::from(self.slider.is_some());
        match control {
            Control::Slider(k) => self.slider.as_ref().filter(|s| s.key() == *k).map(|_| 0),
            Control::Check(k) => Item::position(&self.checks, k).map(|i| start + i),
            Control::Choice(k, reply) => Item::position(&self.choices, k)
                .filter(|&i| self.choices[i].value == *reply)
                .map(|i| start + self.checks.len() + i),
        }
    }
}
