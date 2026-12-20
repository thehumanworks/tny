use super::*;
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
    ui.action(Action::Right);
    ui.action(Action::Next);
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
