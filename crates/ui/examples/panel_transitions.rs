//! Generate TLC's transition relation by exercising real hit targets on a small form.
//! The model deliberately bounds the range to its endpoints. Verus checks integer
//! stepping and navigation for the full machine types.
use serde_json::json;
use tny_ui::{
    input::{Key, Pointer::*},
    panel::{Outcome, Panel},
    tool::Document,
};

fn flag(b: bool) -> &'static str {
    if b { "TRUE" } else { "FALSE" }
}

fn main() {
    println!("------------------ MODULE RustPanel ------------------");
    println!("Step(state, event) == CASE");
    let mut sep = "  ";
    for value in 0..=1 {
        for checked in [false, true] {
            for captured in [false, true] {
                for phase in ["Open", "Sent", "Cancelled"] {
                    if phase != "Open" && captured {
                        continue;
                    }
                    for (event, key) in [
                        ("Grab", Key::Pointer(Down, 37, 1)),
                        ("Drag", Key::Pointer(Drag, 0, 2)),
                        ("Release", Key::Pointer(Up, 0, 2)),
                        ("Tap", Key::Pointer(Down, 3, 2)),
                        ("Resize", Key::Ignore),
                        ("Blur", Key::Focus(false)),
                        ("Update", Key::Ignore),
                        ("Move", Key::Ignore),
                        ("HomeRight", Key::Right),
                        ("Submit", Key::Ctrl('s')),
                        ("SendTap", Key::Pointer(Down, 36, 9)),
                        ("Cancel", Key::Escape),
                        ("CancelTap", Key::Pointer(Down, 3, 9)),
                    ] {
                        let doc = Document::parse(json!({"cards":[{"id":"a",
                            "slider":{"name":"N","min":0,"max":1,"value":value},
                            "checks":[["Keep",checked]]}]}))
                        .unwrap();
                        let mut panel = Panel::new(doc);
                        panel.draw(40, 10, false);
                        if captured {
                            panel.event(&Key::Pointer(Down, 37, 1));
                            if value == 0 {
                                panel.event(&Key::Pointer(Drag, 0, 2));
                            }
                            assert!(panel.dragging());
                        }
                        match phase {
                            "Sent" => {
                                panel.event(&Key::Ctrl('s')).unwrap();
                            }
                            "Cancelled" => {
                                panel.event(&Key::Escape).unwrap();
                            }
                            _ => {}
                        }
                        if event == "Resize" {
                            panel.draw(24, 8, false);
                            panel.draw(40, 10, false);
                        } else if matches!(event, "Move" | "Update") {
                            let text = if event == "Move" { "Inserted row" } else { "" };
                            let result = panel.update(json!({"cards":[{"id":"a",
                                "title":"Revised","text":text,
                                "slider":{"name":"N","min":0,"max":1,"value":value},
                                "checks":[["Keep",checked]]}]}));
                            assert_eq!(result.is_ok(), phase == "Open");
                            panel.draw(40, 10, false);
                        } else if event == "HomeRight" {
                            panel.event(&Key::Home);
                        }
                        let result = panel.event(&key);
                        let snapshot = panel.canvas().answers();
                        let sent = match result {
                            Some(Outcome::Submitted(answers)) => {
                                assert_eq!(answers, snapshot);
                                "Sent"
                            }
                            Some(Outcome::Cancelled) => "Cancelled",
                            None => "None",
                        };
                        let next = &snapshot[0];
                        println!(
                            "{sep} state = <<{value},{},{},\"{phase}\">> /\\ event = \"{event}\" -> <<{},{},{},\"{sent}\">>",
                            flag(checked),
                            flag(captured),
                            next["slider"]["value"],
                            flag(next["checks"][0][1].as_bool().unwrap()),
                            flag(panel.dragging())
                        );
                        sep = "[]";
                    }
                }
            }
        }
    }
    println!("=======================================================");
}
