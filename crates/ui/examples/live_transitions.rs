//! Explore the real streaming parser with a bounded three-control form. Each
//! transition is replayed from a fresh Stream, including its partial record.
//! TLC checks its observable result against an independent identity policy.
use serde_json::json;
use std::collections::{BTreeSet, VecDeque};
use tny_ui::{Action, Stream, palette};

fn record(version: u8) -> String {
    let label = if version == 1 { "Alpha2" } else { "Alpha" };
    let a = json!({"id":"a","label":label,"checked":false});
    let b = json!({"id":"b","label":"Beta","checked":false});
    let checks = match version {
        0 => vec![a, b],
        1 => vec![b, a],
        2 => vec![a],
        _ => unreachable!(),
    };
    let reply = if version == 2 {
        "Change plan"
    } else {
        "Continue"
    };
    let choice = json!({"id":"go","label":"Go","reply":reply});
    format!(
        "{{\"id\":\"form\",\"checks\":{},\"choices\":[{choice}]}}",
        json!(checks)
    )
}

fn flag(value: bool) -> &'static str {
    if value { "TRUE" } else { "FALSE" }
}

fn replay(steps: &[&str]) -> (String, bool) {
    let mut stream = Stream::default();
    stream.push(&format!("~~~tny-ui\n{}\n", record(0)));
    stream.frame(40);
    stream.card.focus();
    let mut version = 0;
    let mut pending = false;
    let mut accepted = false;
    for &step in steps {
        accepted = false;
        let next = (version + 1) % 3;
        match step {
            "Begin" if !pending => {
                // Stop after a complete child but before the rest of the replacement.
                let raw = record(next);
                stream.push(&raw[..raw.find('}').unwrap() + 1]);
                pending = true;
            }
            "Finish" if pending => {
                let raw = record(next);
                stream.push(&raw[raw.find('}').unwrap() + 1..]);
                stream.push("\n");
                version = next;
                pending = false;
            }
            "Begin" | "Finish" => {}
            "First" | "Last" => {
                stream.card.focus();
                stream.card.action(if step == "First" {
                    Action::First
                } else {
                    Action::Last
                });
            }
            "Next" => {
                if stream.card.focused() {
                    stream.card.action(Action::Next);
                }
            }
            "Toggle" => accepted = stream.card.action(Action::Toggle).is_some(),
            "Resize" => {
                stream.frame(20);
                stream.card.viewport(20, 3);
            }
            "Duplicate" if !pending => {
                let duplicate = json!({"id":"form","checks":[
                    {"id":"a","label":"One","checked":false},
                    {"id":"a","label":"Two","checked":true}
                ]});
                stream.push(&format!("{duplicate}\n"));
            }
            "Duplicate" => {}
            _ => unreachable!(),
        }
        stream.frame(40);
    }
    let answers = stream.card.answers();
    let items = answers[0]["checks"].as_array().unwrap();
    let get = |id: &str| items.iter().any(|v| v["id"] == id && v["checked"] == true);
    let order = items
        .iter()
        .map(|v| v["label"].as_str().unwrap())
        .collect::<Vec<_>>();
    let visible = match order.as_slice() {
        ["Alpha", "Beta"] => 0,
        ["Beta", "Alpha2"] => 1,
        ["Alpha"] => 2,
        _ => panic!("unexpected form {order:?}"),
    };
    let selected = &answers[0]["choice"];
    if !selected.is_null() {
        assert_eq!(selected["id"], "go");
        assert_eq!(
            selected["reply"],
            if visible == 2 {
                "Change plan"
            } else {
                "Continue"
            }
        );
    }
    let rows = stream.card.render(40);
    let focus = rows
        .iter()
        .map(|s| palette::plain(s))
        .find(|s| s.contains('›'))
        .map_or(0, |s| {
            if s.contains("Alpha") {
                1
            } else if s.contains("Beta") {
                2
            } else {
                assert!(s.contains("Go"));
                3
            }
        });
    assert_eq!(focus != 0, stream.card.focused());
    (
        format!(
            "<<{visible},{},{},{},{},{focus}>>",
            flag(pending),
            flag(get("a")),
            flag(get("b")),
            flag(!selected.is_null())
        ),
        accepted,
    )
}

fn main() {
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::from([Vec::new()]);
    println!("---------------- MODULE RustLive ----------------");
    println!("Step(state, event) == CASE");
    let mut sep = "  ";
    while let Some(path) = queue.pop_front() {
        let state = replay(&path).0;
        if !visited.insert(state.clone()) {
            continue;
        }
        for op in [
            "Begin",
            "Finish",
            "Toggle",
            "First",
            "Next",
            "Last",
            "Resize",
            "Duplicate",
        ] {
            let mut history = path.clone();
            history.push(op);
            let (to, accepted) = replay(&history);
            println!(
                "{sep} state = {state} /\\ event = \"{op}\" -> <<{to},{}>>",
                flag(accepted)
            );
            sep = "[]";
            if !visited.contains(&to) {
                queue.push_back(history);
            }
        }
    }
    println!("=================================================");
}
