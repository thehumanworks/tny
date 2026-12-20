//! Reproducible interaction traces with an independent, ID-indexed reference.
//! Each replacement is split at a different point, with user input in between.
use serde_json::{Value, json};
use tny_ui::{Action, Stream, palette};

struct Sequence(u64);
impl Sequence {
    fn pick(&mut self, count: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        ((self.0 >> 32) as usize) % count
    }
}

#[derive(Default)]
struct Reference {
    order: Vec<usize>,
    labels: [String; 4],
    defaults: [bool; 4],
    edits: [Option<bool>; 4],
}

impl Reference {
    fn generate(&mut self, seq: &mut Sequence) {
        self.order = vec![0, 1, 2, 3];
        for i in 1..4 {
            self.order.swap(i, seq.pick(i + 1));
        }
        self.order.truncate(seq.pick(4) + 1);
        for id in 0..4 {
            self.defaults[id] = seq.pick(2) == 0;
            self.labels[id] = format!("{}-{}", ['A', 'B', 'C', 'D'][id], seq.pick(5));
        }
    }

    fn toggle(&mut self, id: usize) {
        // The action drafts all the visible checks, including selected defaults.
        self.edits[id] = Some(!self.edits[id].unwrap_or(self.defaults[id]));
        for &other in &self.order {
            if self.defaults[other] {
                self.edits[other].get_or_insert(true);
            }
        }
    }

    fn checks(&self, include_edits: bool) -> Value {
        Value::Array(
            self.order
                .iter()
                .map(|&id| {
                    let checked = if include_edits {
                        self.edits[id].unwrap_or(self.defaults[id])
                    } else {
                        self.defaults[id]
                    };
                    json!({"id":id.to_string(),"label":self.labels[id],"checked":checked})
                })
                .collect(),
        )
    }

    fn record(&self) -> String {
        format!("{{\"id\":\"q\",\"checks\":{}}}", self.checks(false))
    }
}

#[test]
fn reorders_renames_removals_and_new_defaults_survive_arbitrary_pauses() {
    for seed in 1..=2048 {
        let mut seq = Sequence(seed);
        let mut reference = Reference::default();
        reference.generate(&mut seq);
        let mut s = Stream::default();
        s.push(&format!("~~~tny-ui\n{}\n", reference.record()));
        s.frame(32);
        for step in 0..10 {
            let mut next = Reference::default();
            next.generate(&mut seq);
            let raw = next.record();
            let split = seq.pick(raw.len());
            let width = 12 + seq.pick(80);
            s.push(&raw[..split]);
            s.frame(width);
            assert_eq!(
                s.card.answers()[0]["checks"],
                reference.checks(true),
                "pre-commit, seed {seed} step {step}"
            );
            let at = seq.pick(reference.order.len());
            let id = reference.order[at];
            if seq.pick(2) == 0 {
                let hit = s.card.layout(width, 10).hits[at];
                assert!(s.card.touch(hit, 3, false).is_some());
                reference.toggle(id);
                s.card.focus();
            } else {
                s.card.focus();
                s.card.action(Action::First);
                for _ in 0..at {
                    s.card.action(Action::Next);
                }
                if seq.pick(2) == 0 {
                    assert!(s.card.action(Action::Toggle).is_some());
                    reference.toggle(id);
                }
            }
            s.push(&raw[split..]);
            s.push("\n");
            s.frame(32);
            for &remaining in &next.order {
                next.edits[remaining] = reference.edits[remaining];
            }
            assert_eq!(
                s.card.answers()[0]["checks"],
                next.checks(true),
                "post-commit, seed {seed} step {step}"
            );
            if next.order.contains(&id) {
                assert!(s.card.focused(), "seed {seed} step {step}");
                let rows = s.card.viewport(width, 1 + seq.pick(6));
                assert!(
                    rows.iter().any(|row| {
                        let plain = palette::plain(row);
                        plain.contains('›') && plain.contains(&next.labels[id])
                    }),
                    "wrong focus, seed {seed} step {step}"
                );
            } else {
                assert!(!s.card.focused(), "seed {seed} step {step}");
                assert!(s.card.action(Action::Accept).is_none());
            }
            reference = next;
        }
    }
}
