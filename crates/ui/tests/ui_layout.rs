use serde_json::{Value, json};
use tny_ui::{
    document::{safe_text, snippet},
    ui::{Event, Frame, Images, Outcome, Session, Theme},
};
use unicode_width::UnicodeWidthStr;

const COVER: &str = include_str!("../examples/documents/cover.tny.md");
const BUILD: &str = include_str!("../examples/documents/build.tny.md");
const PRINT: &str = include_str!("../examples/documents/print.tny.md");
const BUTTON: &str = include_str!("../examples/documents/submit.tny.md");

fn session(src: &str) -> Session {
    Session::new(snippet(src).unwrap(), "host/m/b", 1)
}
fn draw(s: &mut Session, width: usize) -> Frame {
    s.render(width, usize::MAX, &Theme::default(), Images::Text)
}
fn pointer(phase: &str, x: usize, y: usize) -> Event {
    Event::Pointer {
        phase: phase.into(),
        x,
        y,
    }
}

#[test]
fn copy_targets_follow_source_blocks_and_nested_cell_positions() {
    let source = "Intro\n~~~rust\n  let café = 12;\n~~~\n| A | B |\n| --- | --- |\n| 1 | 2 |\n<box><text>界</text></box>";
    let mut s = session(source);
    for width in [16, 64] {
        let frame = s.render_copyable(width, 100, &Theme::default(), Images::Text);
        let rows = frame.plain();
        let payloads: Vec<_> = frame
            .copies
            .iter()
            .map(|button| button.text.as_ref())
            .collect();
        assert_eq!(
            payloads,
            [
                "Intro",
                "  let café = 12;",
                "| A | B |\n| --- | --- |\n| 1 | 2 |",
                "界",
                "界"
            ]
        );
        for button in &frame.copies {
            let (prefix, _) = rows[button.row].split_once("[Copy]").unwrap();
            assert_eq!(prefix.width(), button.column);
            assert!(button.at(button.column + 5, button.row));
            assert!(!button.at(button.column + 6, button.row));
        }
    }
}

#[test]
fn light_dark_and_redirected_projections_have_the_same_reading_order() {
    let mut s = session(BUTTON);
    let full = draw(&mut s, 64);
    let expected = [
        "Submit button",
        "Please submit by pressing the button below.",
        "",
        "› [ Submit ]",
        "",
        "You can review the reply before sending.",
    ];
    assert_eq!(full.plain(), expected);
    for (name, rgb) in [
        ("classic", "255;255;255"),
        ("spruce", "242;255;247"),
        ("cobalt", "15;33;65"),
    ] {
        let theme = Theme::preset(name).unwrap();
        let frame = s.render(64, usize::MAX, &theme, Images::Text);
        assert_eq!(frame.plain(), expected);
        assert_eq!(frame.hits, full.hits);
        assert_eq!(frame.focus.as_deref(), Some("send"));
        assert_eq!(frame.cursor, None);
        assert!(frame.ansi().join("\n").contains(rgb));
        assert!(frame.plain().iter().all(|s| safe_text(s)));
        let serialized = serde_json::to_value(&frame).unwrap();
        assert_eq!(serialized["hits"][0]["y"], 3);
        assert!(!serialized.to_string().contains("\\u001b"));
    }
}

#[test]
fn narrow_stacks_and_checkbox_reflow_move_the_live_button() {
    let mut s = session(PRINT);
    let wide = draw(&mut s, 72);
    assert!(!wide.plain().join("").contains("Arrives tomorrow"));
    let hit = |f: &Frame, id: &str| f.hits.iter().find(|h| h.id == id).unwrap().clone();
    assert_eq!(hit(&wide, "submit").y, hit(&wide, "reset").y);
    let narrow = draw(&mut s, 16);
    assert!(hit(&narrow, "submit").y < hit(&narrow, "reset").y);
    let check = hit(&narrow, "rush");
    let submit = hit(&narrow, "submit");
    s.handle(pointer("down", check.x, check.y)).unwrap();
    // No old target can be activated until the new layout has been built.
    assert_eq!(s.handle(pointer("down", submit.x, submit.y)).unwrap(), None);
    let next = draw(&mut s, 16);
    assert!(hit(&next, "submit").y > submit.y);
    assert!(next.plain().join("").contains("Arrives tomorrow"));
    assert!(s.values()["rush"] == true);
    let next = draw(&mut s, 72);
    let gloss = next
        .hits
        .iter()
        .find(|h| h.option.as_deref() == Some("gloss"))
        .unwrap();
    s.handle(pointer("down", gloss.x, gloss.y)).unwrap();
    assert_eq!(s.values()["finish"], "gloss");
    let next = draw(&mut s, 72);
    let submit = hit(&next, "submit");
    assert!(matches!(
        s.handle(pointer("down", submit.x + 1, submit.y)),
        Ok(Some(Outcome::Submitted { .. }))
    ));
    assert!(draw(&mut s, 72).hits.is_empty());
}

#[test]
fn cells_hits_and_caret_obey_bounds_at_every_visible_size() {
    let input = COVER
        .replace("Last light", "a👩‍💻界e\u{301}光")
        .replace("Guide cover", "界👩‍💻");
    for source in [input.as_str(), PRINT, BUILD, BUTTON] {
        let mut s = session(source);
        for w in 1..=80 {
            let f = draw(&mut s, w);
            for (i, row) in f.plain().iter().enumerate() {
                assert!(row.width() <= w, "{w} [{i}] {row}");
                assert!(safe_text(row));
                if w >= 12 && row.contains('👩') {
                    assert!(row.contains("👩‍💻"));
                }
            }
            for (i, h) in f.hits.iter().enumerate() {
                assert!(
                    h.y < f.rows.len() && h.x + h.width <= w && h.width > 0,
                    "{w} {h:?}"
                );
                assert!(
                    f.hits[..i]
                        .iter()
                        .all(|a| a.y != h.y || a.x + a.width <= h.x || h.x + h.width <= a.x)
                );
            }
            if let Some((x, y)) = f.cursor {
                assert!(x < w && y < f.rows.len(), "{w} {x} {y}");
            }
            let page = s.render(w, 3, &Theme::default(), Images::Text);
            assert!(page.rows.len() <= 3);
            assert!(page.hits.iter().all(|h| h.y < 3));
            if let Some((x, y)) = page.cursor {
                assert!(x < w && y < 3);
            }
        }
    }
}

#[test]
fn resizing_cancels_the_track_and_keeps_the_bound_output_live() {
    let mut s = session(BUILD);
    let before = draw(&mut s, 52);
    assert!(before.plain().join("").contains("75%"));
    let h = before
        .hits
        .iter()
        .find(|h| h.id == "jobs" && h.draggable())
        .unwrap();
    s.handle(pointer("down", h.x, h.y)).unwrap();
    assert_eq!(s.values()["jobs"], 1);
    draw(&mut s, 52);
    s.handle(pointer("drag", h.x + h.width - 1, h.y)).unwrap();
    let after = draw(&mut s, 36);
    assert_eq!(s.values()["jobs"], 8);
    assert!(
        after
            .plain()
            .iter()
            .any(|r| r.contains("Requested workers") && r.ends_with('8'))
    );
    s.handle(pointer("drag", 0, 0)).unwrap();
    assert_eq!(s.values()["jobs"], 8);
    let reduced = BUILD.replace("max=\"8\"", "max=\"3\"");
    s.replace(snippet(&reduced).unwrap(), 2).unwrap();
    assert!(draw(&mut s, 50).plain().join("").contains("Range narrowed"));
    assert_eq!(s.values()["jobs"], 3);
}

#[test]
fn clicking_a_wide_grapheme_keeps_a_valid_text_caret() {
    let mut s = session(&COVER.replace("Last light", "a界b"));
    let f = draw(&mut s, 48);
    let (x, y) = f.cursor.unwrap();
    s.handle(pointer("down", x - 2, y)).unwrap();
    s.handle(Event::Text { text: "X".into() }).unwrap();
    assert_eq!(s.values()["title"], "aX界b");
    s.handle(Event::PageDown).unwrap();
    assert!(s.interactive());
}

#[test]
fn aliases_overrides_and_failed_contrast_preserve_the_last_valid_theme() {
    let mut s = session(BUTTON);
    let base = Theme::default();
    let custom = base
        .with_tokens(
            &serde_json::from_str::<Value>(include_str!("../examples/themes/amber.tokens.json"))
                .unwrap(),
        )
        .unwrap();
    let tokens = json!({"color":{"ink":{"$type":"color","$value":"{color.muted}"}},"space":{"gap":{"$type":"number","$value":0}}});
    let alias = base.with_tokens(&tokens).unwrap();
    assert_eq!(s.render(80, usize::MAX, &alias, Images::Text).rows.len(), 4);
    let before = s.render(80, usize::MAX, &custom, Images::Text);
    assert!(before.ansi().join("").contains("255;207;112"));
    for invalid in [
        json!({"color":{"ink":{"$type":"color","$value":"{color.canvas}"}}}),
        json!({"color":{"accent":{"$type":"color","$value":"{color.accent}"}}}),
        json!({"color":{"ink":{"$type":"color","$value":"{space.gap}"}}}),
        json!({"color":{"ink":{"$type":"color","$value":{"colorSpace":"srgb","components":[1,1,1],"alpha":0.5}}}}),
        json!({"color":{"ink":{"$type":"color","$value":{"colorSpace":"srgb","components":[1,1,2]}}}}),
        json!({"space":{"pad":{"$type":"number","$value":1.25}}}),
        json!({"space":{"gap":{"$type":"number","$value":3}}}),
        json!({"color":{"\x1b]52;abc\x07":{}}}),
        json!({"other":{}}),
    ] {
        let error = custom.with_tokens(&invalid).unwrap_err();
        assert!(safe_text(&error));
        assert_eq!(s.render(80, usize::MAX, &custom, Images::Text), before);
    }
}

#[test]
fn source_answers_and_markup_entities_cannot_emit_controls() {
    for unsafe_text in ["\x1b[2J", "\x07", "\u{9b}", "\u{202e}", "\u{2066}"] {
        assert!(snippet(&COVER.replace("Title", unsafe_text)).is_err());
        assert!(snippet(&COVER.replace("Sunset", unsafe_text)).is_err());
        let mut s = session(COVER);
        let error = s
            .handle(Event::Set {
                id: "title".into(),
                value: json!(unsafe_text),
            })
            .unwrap_err();
        assert!(safe_text(&error));
        assert_eq!(s.values()["title"], "Last light");
    }
    let literal = "**&#27;]52;X&#7;**\n\n~~~text\n<button action=\"submit\">Inert</button>\n~~~";
    let mut s = session(literal);
    let f = draw(&mut s, 80);
    assert!(f.hits.is_empty());
    assert!(f.plain().join("").contains("Inert"));
    assert!(!f.ansi().join("").contains("\x1b]"));
}

#[test]
fn scrolling_moves_the_view_and_revealing_a_control_remaps_every_hit() {
    let source = format!(
        "{}\n<button action=\"submit\">Continue</button>\n\nTail",
        "Line\n".repeat(20)
    );
    let mut s = session(&source);
    let theme = Theme::default();
    let bottom = s.render(28, 4, &theme, Images::Text);
    assert!(bottom.top > 0 && bottom.hits.len() == 1);
    assert_eq!(s.render(28, 4, &theme, Images::Text), bottom);
    s.handle(Event::PageUp).unwrap();
    let earlier = s.render(28, 4, &theme, Images::Text);
    assert!(earlier.top < bottom.top && earlier.hits.is_empty());
    assert_eq!(s.handle(Event::Activate), Ok(None));
    s.handle(Event::Next).unwrap();
    assert_eq!(s.render(28, 4, &theme, Images::Text), bottom);
    let hidden = s.render(0, 0, &theme, Images::Text);
    assert!(hidden.hits.is_empty() && hidden.rows.is_empty());
}

#[test]
fn repeated_theme_changes_recompute_aliases_and_reject_unsafe_ansi() {
    let mut s = session(BUTTON);
    let alias = Theme::default()
        .with_tokens(&json!({"color":{"accent":{"$type":"color","$value":"{color.muted}"}}}))
        .unwrap();
    let mut frame = s.render(56, 12, &alias, Images::Text);
    assert!(frame.ansi().join("").contains("48;2;193;193;193"));
    frame.rows[0][0].text = "\x1b[2J".to_string();
    assert!(!frame.ansi().join("").contains("\x1b[2J"));
    assert!(!frame.plain().join("").contains('\x1b'));
}

#[test]
fn one_cell_placeholder_never_changes_the_answer_or_splits_the_glyph() {
    let mut s = session(r#"<form id="r"><input id="t" label="T" value="👩‍💻界"/></form>"#);
    for width in 1..=8 {
        let f = draw(&mut s, width);
        let rows = f.plain();
        assert!(rows.len() < 12);
        assert!(rows.iter().all(|r| r.width() <= width));
        let text = rows.join("");
        if width == 1 {
            assert_eq!(text.matches('…').count(), 2);
            assert!(!text.contains('👩'));
        } else {
            assert!(text.contains("👩‍💻") && text.contains('界'), "{width} {text}");
        }
        assert_eq!(s.values()["t"], "👩‍💻界");
    }
}

#[test]
fn scrolling_at_a_boundary_keeps_keyboard_focus() {
    let mut s = session(COVER);
    let theme = Theme::default();
    let frame = s.render(72, 24, &theme, Images::Text);
    for event in [Event::PageUp, Event::PageDown] {
        s.handle(event).unwrap();
        assert_eq!(s.render(72, 24, &theme, Images::Text), frame);
    }
    s.handle(Event::Text { text: "!".into() }).unwrap();
    assert_eq!(s.values()["title"], "Last light!");
}

#[test]
fn review_required_error_reveals_label_value_and_notice_together() {
    let mut s = session(&format!(
        r#"<form id="f"><input id="name" label="Your name" required/>
        {}<button action="submit">Send</button></form>"#,
        "<text>Line</text>".repeat(12)
    ));
    let theme = Theme::default();
    s.handle(Event::Prev).unwrap();
    let bottom = s.render(64, 10, &theme, Images::Text);
    assert!(bottom.top > 0);
    assert!(s.handle(Event::Activate).is_err());
    let f = s.render(64, 10, &theme, Images::Text);
    let text = f.plain().join("\n");
    assert!(
        text.contains("Your name") && text.contains("required"),
        "{text}"
    );
    assert_eq!(f.cursor.unwrap().1, 1);
    s.handle(Event::Prev).unwrap();
    s.render(64, 10, &theme, Images::Text);
    s.handle(Event::Prev).unwrap();
    let f = s.render(64, 3, &theme, Images::Text);
    assert!(f.plain()[0].contains("Your name"));
    assert!(f.plain()[2].contains("required"));
}

#[test]
fn review_downward_focus_includes_visible_slider_notice() {
    let source = r#"<form id="f"><check id="a">A</check><text>Extra</text><slider id="s" label="Limit" min="0" max="100" value="1"/><button action="submit">OK</button></form>"#;
    let mut s = session(source);
    s.replace(snippet(&source.replace("100", "50")).unwrap(), 2)
        .unwrap();
    s.handle(Event::Next).unwrap();
    let frame = s.render(72, 3, &Theme::default(), Images::Text);
    assert!(frame.plain()[0].contains("Limit"));
    assert!(frame.plain()[2].contains("Enter"), "{:?}", frame.plain());
    assert!(frame.hits.iter().any(|h| h.id == "s" && h.draggable()));
}

#[test]
fn review_empty_input_blank_space_is_a_target_and_tiny_buttons_show_focus() {
    let mut s = session(
        r#"<form id="f"><input id="t" label="Title"/><button action="submit">Choose</button></form>"#,
    );
    s.handle(Event::Next).unwrap();
    draw(&mut s, 50);
    assert_eq!(s.handle(pointer("down", 48, 1)), Ok(None));
    assert_eq!(s.focus(), Some("t"));
    s.handle(Event::Text {
        text: "Title".into(),
    })
    .unwrap();
    assert_eq!(s.values()["t"], "Title");
    let mut button = session(r#"<button action="submit">Send</button>"#);
    for width in 1..=4 {
        let frame = draw(&mut button, width);
        assert!(frame.plain().join("").contains('›'));
        assert!(
            frame
                .rows
                .iter()
                .flatten()
                .any(|s| s.role == tny_ui::ui::Role::Focus)
        );
    }
}

#[test]
fn review_markdown_indentation_expands_tabs_before_presentation() {
    let mut s = session("\tIndented text\n~~~plain\n\tExample\n~~~");
    let rows = draw(&mut s, 48).plain();
    assert!(rows.iter().any(|s| s == "    Example"));
    assert!(rows.iter().all(|s| !s.contains(['\t', '�'])));
}

#[test]
fn review_tall_choice_retains_the_question_whenever_it_fits_with_the_selection() {
    let options = (1..=8)
        .map(|i| format!(r#"<option value="{i}">Item {i}</option>"#))
        .collect::<String>();
    let mut s = session(&format!(
        r#"<form id="r"><choice id="item" label="File to keep" value="3">{options}</choice></form>"#
    ));
    let frame = s.render(40, 4, &Theme::default(), Images::Text);
    assert!(frame.plain()[0].contains("File to keep"));
    assert!(frame.plain()[3].contains("Item 3"));
    s.handle(Event::Left).unwrap();
    let one = s.render(40, 1, &Theme::default(), Images::Text);
    assert!(one.plain()[0].contains("Item 2"));
}
