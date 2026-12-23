use serde_json::json;
use tny_ui::{
    document::{parse, safe_text, snippet},
    ui::{Event, Images, Session, Theme},
};

const COVER: &str = include_str!("../examples/documents/cover.tny.md");
const BUILD: &str = include_str!("../examples/documents/build.tny.md");
const PRINT: &str = include_str!("../examples/documents/print.tny.md");
const BUTTON: &str = include_str!("../examples/documents/submit.tny.md");

#[test]
fn every_example_has_a_complete_ordered_text_projection() {
    for (source, items) in [
        (
            COVER,
            vec![
                "Guide cover",
                "What title",
                "Image - Sunset over a lake",
                "Title (required) = Last light",
                "Add photo credit = no",
                "Submit (submit)",
                "Cancel (cancel)",
                "The editor reviews",
            ],
        ),
        (
            BUILD,
            vec![
                "Build report",
                "Release checks",
                "Tests = 75%",
                "3 of 4 suites passed.",
                "Parallel jobs = 2 (range 1 to 8)",
                "Requested workers",
                "2",
                "Stage retry (submit)",
            ],
        ),
        (
            PRINT,
            vec![
                "Print a proof",
                "Finish = Matte (matte)",
                "Options - Matte (matte), Gloss (gloss)",
                "Copies = 3 (range 1 to 10)",
                "Express delivery = no",
                "Review (submit)",
                "Reset (reset)",
            ],
        ),
        (
            BUTTON,
            vec![
                "Submit button",
                "Please submit",
                "Submit (submit)",
                "You can review",
            ],
        ),
    ] {
        let s = Session::new(parse(source).unwrap(), "m", 1);
        let rows = s.transcript(72);
        assert!(rows.iter().all(|r| safe_text(r) && r.is_ascii()));
        let plain = rows.join("\n");
        let mut after = plain.as_str();
        for item in items {
            after = after
                .split_once(item)
                .unwrap_or_else(|| panic!("{item} missing in {plain}"))
                .1;
        }
        assert!(!plain.contains("Arrives tomorrow"));
    }
}

#[test]
fn live_answer_and_conditional_notes_survive_without_drawing_or_changing_geometry() {
    let mut s = Session::new(parse(PRINT).unwrap(), "m", 1);
    s.handle(Event::Set {
        id: "rush".into(),
        value: json!(true),
    })
    .unwrap();
    let frame = s.render(40, 8, &Theme::default(), Images::Text);
    let plain = s.transcript(80).join("\n");
    assert!(plain.contains("Express delivery = yes\nArrives tomorrow"));
    assert_eq!(s.render(40, 8, &Theme::default(), Images::Text), frame);
    assert_ne!(frame.plain(), s.transcript(40));
}

#[test]
fn unicode_and_long_answers_keep_every_grapheme_and_rejected_paste_is_inert() {
    let source = r#"<form id="r"><input id="entry" label="界"/><button action="submit">Done</button></form>"#;
    let mut s = Session::new(snippet(source).unwrap(), "m", 1);
    let edited = "👩‍💻e\u{301}".repeat(73);
    s.handle(Event::Text {
        text: edited.clone(),
    })
    .unwrap();
    for bad in ["\x1b]52;bad\x07", "\n", "\u{2067}"] {
        assert!(s.handle(Event::Text { text: bad.into() }).is_err());
    }
    for width in [1, 2, 5, 32, 512] {
        let lines = s.transcript(width);
        assert!(lines.iter().all(|s| safe_text(s)));
        assert_eq!(lines.join(""), format!("界 = {edited}Done (submit)"));
    }
    s.handle(Event::Cancel).unwrap();
    assert!(!s.transcript(80).join("").contains(&edited));
}
