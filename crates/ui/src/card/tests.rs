use super::*;

#[test]
fn comparison_bars_follow_their_choices_and_keep_the_original_measurements() {
    let mut ui = Canvas::default();
    let data = r#"~~~tny-ui
{"id":"ci","title":"Minutes","bars":[["Mac",12],["Linux",7]],"choices":[["Mac","Use macOS"],["Linux","Use Linux"]]}
~~~"#;
    ui.update(data, true);
    for width in 12..=100 {
        let layout = ui.chat_copyable(width, 50, 0);
        assert!(layout.rows.iter().all(|row| cells(row) == width));
        assert!(layout.copies[0].text.contains("Linux\t7"));
    }
    ui.focus();
    assert!(ui.focus_hint().contains("compare"));
    assert_eq!(ui.action(Action::Toggle).as_deref(), Some("Use macOS"));
    let before = ui.layout(36, 10);
    ui.action(Action::Next);
    let view = ui.layout(36, 10);
    let text = view.rows.join("\n");
    assert!(text.contains("-5 vs Mac") && text.contains("Use Linux"));
    assert!(before.hits == view.hits);
    assert_eq!(view.hits.len(), 2);
    let second = view.hits[1];
    assert!(view.rows[second.row].contains("━"));
    assert_eq!(ui.touch(second, 19, false).as_deref(), Some("Use Linux"));
    ui.update(
        &data.replace("[\"Mac\",12],[\"Linux\",7]", "[\"Linux\",7],[\"Mac\",12]"),
        true,
    );
    assert!(ui.touch(second, 19, false).is_none());
    let view = ui.layout(36, 10);
    assert!(!view.rows[view.hits[0].row].contains("━"));
}

#[test]
fn a_short_viewport_tracks_the_selected_control_and_stays_in_bounds() {
    let mut ui = Canvas::default();
    ui.update("~~~tny-ui\n{\"id\":\"one\",\"title\":\"Results\",\"metrics\":[[\"all\",\"6\"]],\"bars\":[[\"a\",0.1],[\"b\",202]],\"choices\":[[\"first\",\"one\"],[\"next\",\"two\"],[\"last\",\"three\"]]}\n~~~",true);
    for width in [12, 24, 81] {
        for row in ui.render(width) {
            assert_eq!(cells(&row), width, "{row}");
        }
    }
    ui.focus();
    ui.action(Action::Previous);
    let full = ui.chat_copyable(24, 18, 0);
    assert!(full.rows.join("").contains("all"));
    assert!(full.rows.join("").contains("three"));
    assert!(full.copies[0].text.contains("three"));
    let compact = ui.chat_copyable(24, full.rows.len() - 1, 0);
    assert!(!compact.rows.join("").contains("all"));
    for page in [full, compact] {
        let hit = page.hits.last().unwrap();
        assert!(page.rows[hit.row].contains("last") || page.rows[hit.row].contains("three"));
        assert_eq!(page.copies[0].row, page.rows.len() - 1);
        assert!(page.copies[0].text.contains("last"));
    }
    let view = ui.viewport(24, 2);
    assert_eq!(view.len(), 2);
    assert!(view.join("").contains("last"));
    assert_eq!(ui.action(Action::Accept).as_deref(), Some("three"));
}

#[test]
fn preserves_control_values_while_reconciling_stream() {
    let widget = r#"{"id":"x","title":"bad\u001b[2J","slider":{"name":"Jobs","min":1,"max":8,"value":2},"choices":[["Use","Continue"]]}"#;
    let mut ui = Canvas::default();
    let start = format!("Before\n~~~tny-ui\n{widget}\n");
    ui.update(&start, false);
    ui.focus();
    ui.action(Action::Right);
    ui.update(
        &format!("{start}{}\n~~~\nAfter", widget.replace("bad", "new")),
        true,
    );
    let view = ui.render(32).join("\n");
    assert!(view.contains("new?[2J") && !view.contains("bad") && !view.contains("\x1b[2J"));
    ui.action(Action::Next);
    assert_eq!(ui.action(Action::Accept).unwrap(), "Continue (Jobs = 3)");
    assert!(ui.render(60).join("\n").contains("After"));
}
#[test]
fn quoted_chart_values_keep_the_controls_usable() {
    let mut ui = Canvas::default();
    let chart = r#"~~~tny-ui
{"id":"latency","title":"Latency on 50k files","metrics":[["Cold","37.96 ms"],["Cached median","0.09 ms"]],"bars":[["Cold","37.96"],["Cached median","0.09"],["Cached p95",0.12]],"progress":"100","trend":["3",2,1],"slider":{"name":"Workers","min":1,"max":6,"value":3},"choices":[["Rerun","Rerun test"]]}
~~~"#;
    ui.update(chart, true);
    let view = ui.render(72).join("\n");
    assert!(view.contains("╭─") && view.contains("100%") && view.contains("█▅▁"));
    assert_eq!(ui.controls(), 2);
    ui.focus();
    assert!(ui.focus_hint().contains("adjust"));
    ui.action(Action::Right);
    ui.action(Action::Next);
    assert!(!ui.focus_hint().contains("adjust"));
    assert_eq!(
        ui.action(Action::Accept).as_deref(),
        Some("Rerun test (Workers = 4)")
    );
    for invalid in ["NaN", "inf", "1e9999", "37.96 ms", ""] {
        ui.update(
            &chart.replace(r#""37.96""#, &format!("\"{invalid}\"")),
            true,
        );
        assert_eq!(ui.controls(), 0);
    }
}

#[test]
fn numeric_cells_keep_units_and_never_turn_into_actions() {
    let mut ui = Canvas::default();
    let chart = r#"~~~tny-ui
{"id":"search","metrics":[["Cold",39.92],["Warm",0.1],["P95","0.21 ms"]],"units":{"Cold":"ms","Warm":"ms","P95":"ms"},"table":[["Runs","First"],[6,39.92]],"bars":[["Cold","39.92"],["Warm","0.10"],["P95","0.21"]],"choices":[["Inspect","Inspect the run"]]}
~~~"#;
    ui.update(chart, true);
    let view = ui.render(80);
    let text = view.join("\n");
    for value in ["39.92 ms", "0.1 ms", "0.21 ms", "Runs", "First"] {
        assert!(text.contains(value), "{text}");
    }
    assert!(!text.contains("ms ms"));
    let lengths: Vec<_> = view
        .iter()
        .map(|s| s.matches('━').count())
        .filter(|n| *n > 0)
        .collect();
    assert_eq!(lengths.len(), 3);
    assert!(lengths[0] > lengths[1] && lengths[1] > 0);
    assert_eq!(
        ui.action(Action::Accept).as_deref(),
        Some("Inspect the run")
    );
    for invalid in [
        r#""run":"echo""#,
        r#""units":{"Warm":{"action":"run"}}"#,
        r#""metrics":[["Cold",false]]"#,
    ] {
        ui.update(
            &format!("~~~tny-ui\n{{\"id\":\"x\",{invalid},\"choices\":[[\"A\",\"B\"]]}}\n~~~"),
            true,
        );
        assert_eq!(ui.controls(), 0);
    }
}

#[test]
fn unfinished_widgets_stay_hidden_and_invalid_data_falls_back_to_text() {
    let mut ui = Canvas::default();
    let s = "~~~tny-ui\n{\"id\":\"demo\",\"run\":\"echo\"}";
    ui.update(s, false);
    assert!(ui.render(80).is_empty());
    ui.update(s, true);
    assert!(ui.render(80)[0].contains("echo"));
    assert_eq!(ui.controls(), 0);
}

#[test]
fn taps_follow_wrapped_labels_page_boundaries_and_stacked_tracks() {
    let mut c = Canvas::default();
    c.update("~~~tny-ui\n{\"id\":\"page\",\"title\":\"Test\",\"slider\":{\"name\":\"Number of jobs\",\"min\":-10,\"max\":10,\"value\":2},\"checks\":[[\"Check\",false]],\"choices\":[[\"A really long label that should wrap\",\"one\"],[\"Next\",\"two\"]]}\n~~~",true);
    for width in 12..64 {
        let full = c.layout(width, usize::MAX);
        assert!(full.rows.iter().all(|row| cells(row) == width));
        let hit = *full.hits.iter().find(|h| h.draggable(width - 3)).unwrap();
        assert_eq!(
            c.touch(hit, width - 3, false).as_deref(),
            Some("Number of jobs = 10")
        );
        assert_eq!(
            c.touch(hit, 0, true).as_deref(),
            Some("Number of jobs = -10")
        );
    }
    let view = c.layout(28, 5);
    let more = *view.hits.last().unwrap();
    assert!(view.rows[more.row].contains("More"));
    assert!(c.touch(more, 24, false).is_none());
    let page = c.layout(28, 5);
    let label = page
        .hits
        .iter()
        .find(|h| page.rows[h.row].contains("wrap"))
        .unwrap();
    assert_eq!(
        c.touch(*label, 8, false).as_deref(),
        Some("one (Number of jobs = -10)")
    );
    let back = *page.hits.last().unwrap();
    assert!(c.touch(back, 2, false).is_none());
    assert!(c.layout(28, 5).rows[0].contains("Test"));
}

#[test]
fn reordering_options_preserves_the_chosen_reply_and_removing_it_clears_the_mark() {
    let mut c = Canvas::default();
    let form = |choices: &str| {
        format!(
            r#"~~~tny-ui
{{
    "id": "choose", "choices": [{choices}]
}}
{{"id":"toggles","checks":[["Lint",false]]}}
~~~"#
        )
    };
    c.update(&form(r#"["A","first"],["B","second"]"#), true);
    let view = c.layout(40, 20);
    assert_eq!(c.touch(view.hits[1], 4, false).as_deref(), Some("second"));
    c.update(&form(r#"["B","second"],["A","first"]"#), true);
    let view = c.layout(40, 20);
    assert!(view.rows[1].contains("● B"));
    assert_eq!(
        c.touch(view.hits[2], 4, false).as_deref(),
        Some("second · Lint")
    );
    c.update(&form(r#"["B","replacement"]"#), true);
    let view = c.layout(40, 20);
    assert!(view.rows[1].contains("○ B"));
    assert_eq!(c.touch(view.hits[1], 4, false).as_deref(), Some(""));
}

#[test]
fn tool_and_fenced_cards_share_the_same_layout_and_semantics() {
    use serde_json::{Value, json};
    let sample: Value = serde_json::from_str(include_str!("../demo.json")).unwrap();
    let doc = tool::Document::parse(sample.clone()).unwrap();
    let mut stream = Stream::default();
    for card in sample["cards"].as_array().unwrap() {
        stream.push(&format!("~~~tny-ui\n{card}\n~~~\n"));
    }
    let mut chat = stream.finish(None, 36);
    chat.extend(stream.card.render(36));
    assert_eq!(chat, doc.canvas.render(36));
    assert_eq!(doc.canvas.answers(), stream.card.answers());
    let preview = doc.plain(32);
    assert!(!preview.contains('\x1b'));
    assert!(preview.contains("Night train"));
    let phone = doc.plain(34);
    assert!(
        phone
            .lines()
            .any(|line| ["Paris → Vienna", "19:12", "09:16"]
                .iter()
                .all(|v| line.contains(v))),
        "{phone}"
    );
    assert_eq!(tool::definition(false)["name"], "tiny_ui");
    for example in GUIDE.lines().filter(|s| s.starts_with('{')) {
        let card: Value = serde_json::from_str(example).unwrap();
        tool::Document::parse(json!({"cards":[card]})).unwrap();
    }
}

#[test]
fn rich_cards_fit_every_phone_width_and_keep_signed_values_and_units() {
    use serde_json::json;
    let doc = tool::Document::parse(json!({"cards":[{
        "id":"diff", "accent":"rose", "badge":"本日", "title":"Costs 👩‍💻",
        "bars":[["North", -42.5],["West",0],["South",42.5]],
        "metrics":[["💡 Total","123456.78"],["Jobs",12]],"units":{"💡 Total":"EUR"},
        "steps":[["Start","done"],["A long running stage","active"],["Review","blocked"],["Ship","pending"]],
        "trend":[1.0,1.5,2.2], "progress":99.9,
        "table":[["Number","City"],[22,"São Paulo"],[1,"東京"]],
        "text":"**Today** · prices in euros",
        "slider":{"name":"Budget","min":i32::MIN,"max":i32::MAX,"value":42},
        "checks":[["Include meals",false]],"density":"roomy",
        "choices":[["Plan 1","Select the first plan"]]
    }]})).unwrap();
    for w in 12..=128 {
        let layout = doc.canvas.panel(w, usize::MAX);
        assert!(
            layout.rows.iter().all(|s| cells(s) == w),
            "{w} {:?}",
            layout.rows
        );
        for h in [0, 1, 2, 3, 6, 11] {
            let layout = doc.canvas.panel(w, h);
            assert!(layout.rows.len() <= h && layout.hits.iter().all(|hit| hit.row < h));
        }
    }
    let plain = doc.plain(50);
    for v in [
        "123456.78 EUR",
        "99.9%",
        "本日",
        "✓ Start",
        "! Review",
        "Select the first plan",
    ] {
        assert!(plain.contains(v), "{plain}");
    }
    let first = plain.lines().find(|s| s.contains("North")).unwrap();
    let last = plain.lines().find(|s| s.contains("South")).unwrap();
    assert!(first.contains("━│") && last.contains("│━"));
}

#[test]
fn roomy_continuations_and_keyboard_toggles_draft_only() {
    use serde_json::json;
    let mut canvas = tool::Document::parse(json!({"cards":[{
        "id":"tap","title":"Options","checks":[["Lint",false],["Build",false]],"density":"roomy"
    }]}))
    .unwrap()
    .canvas;
    let view = canvas.layout(35, 20);
    assert_eq!(view.hits.len(), 4);
    assert_eq!(
        canvas.touch(view.hits[1], 30, false).as_deref(),
        Some("Lint")
    );
    canvas.focus();
    canvas.action(Action::Last);
    assert_eq!(
        canvas.action(Action::Toggle).as_deref(),
        Some("Lint, Build")
    );
    assert!(canvas.focused());
    canvas.action(Action::First);
    assert_eq!(canvas.action(Action::Toggle).as_deref(), Some("Build"));
    canvas.action(Action::Close);
    assert_eq!(
        canvas.answers()[0]["checks"],
        json!([["Lint", false], ["Build", true]])
    );
}

#[test]
fn tool_reports_errors_instead_of_silently_rendering_broken_forms() {
    use serde_json::json;
    for card in [
        json!({"id":"x","progress":111}),
        json!({"id":"x","run":"bad"}),
        json!({"id":"x","slider":{"name":"N","min":0,"max":0,"value":0}}),
        json!({"id":"x","checks":[["X",false],["X",true]]}),
        json!({"id":"x","choices":[["A",""]]}),
        json!({"id":"x","steps":[["Ship","other"]]}),
        json!({"id":"x","text":"x".repeat(2049)}),
    ] {
        assert!(
            tool::Document::parse(json!({"cards":[card]})).is_err(),
            "{card}"
        );
    }
}

#[test]
fn drag_interpolation_covers_the_full_integer_interval() {
    for (lo, hi) in [(i32::MIN, i32::MAX), (-10, 0), (1, 9)] {
        for span in [1, 7, 31, 100, 4095, u16::MAX] {
            let mut last = lo;
            for x in 0..=span {
                let v = navigation::interpolate(lo, hi, x, span);
                assert!((last..=hi).contains(&v));
                last = v;
            }
            assert_eq!(last, hi);
        }
    }
}
