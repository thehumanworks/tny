//! Drive only the public API. A frame, pause or resize can happen at any UTF-8 boundary.
use serde_json::{Value, json};
use tny_ui::{Action, Canvas, Stream, palette, tool::Document};

fn view(canvas: &Canvas, width: usize) -> String {
    canvas
        .render(width)
        .iter()
        .map(|s| palette::plain(s))
        .collect::<Vec<_>>()
        .join("\n")
}

fn push(s: &mut Stream, delta: &str) {
    s.push(delta);
    let (permanent, live) = s.frame(34);
    assert!(
        !permanent
            .iter()
            .chain(&live)
            .any(|line| line.contains("\"id\"")),
        "{delta:?}"
    );
}

fn check(id: &str, label: &str, checked: bool) -> Value {
    json!({"id":id,"label":label,"checked":checked})
}

#[test]
fn a_complete_control_is_live_before_the_next_control_or_card_finishes() {
    let mut s = Stream::default();
    push(
        &mut s,
        "Before\n~~~tny-ui\n{\"id\":\"jobs\",\"title\":\"Setup\",\"checks\":[",
    );
    let first = check("a", "Braces } ] and \"quotes\" 🦀", false).to_string();
    for c in first[..first.len() - 1].chars() {
        push(&mut s, &c.to_string());
        assert_eq!(s.card.controls(), 0);
    }
    push(&mut s, "}");
    assert_eq!(s.card.controls(), 1);
    let hit = s.card.layout(34, 20).hits[0];
    assert_eq!(
        s.card.touch(hit, 3, false).as_deref(),
        Some("Braces } ] and \"quotes\" 🦀")
    );
    let tail = r#",{"id":"b","label":"More","checked":false}],"text":"later"}"#;
    for c in tail.chars() {
        push(&mut s, &c.to_string());
        assert_eq!(s.card.answers()[0]["checks"][0]["checked"], true);
    }
    assert_eq!(s.card.controls(), 2);
    s.card.focus();
    s.card.action(Action::Next);
    s.card.action(Action::Toggle);
    push(&mut s, "\n~~~\nHere is the rest of the answer");
    s.finish(None, 34);
    assert!(view(&s.card, 40).contains("☑ More"));
    assert!(s.card.focused());
}

#[test]
fn partial_replacements_do_not_apply_until_complete_and_reordering_keeps_focus() {
    let mut s = Stream::default();
    push(
        &mut s,
        "~~~tny-ui\n{\"id\":\"jobs\",\"checks\":[[\"Lint\",false],[\"Build\",false]]}",
    );
    s.card.focus();
    s.card.action(Action::Next);
    s.card.action(Action::Toggle);
    let stale = s.card.layout(34, 10).hits[1];
    push(&mut s, "\n{\"id\":\"jobs\",\"checks\":[[\"Build\",false],");
    assert!(
        view(&s.card, 34)
            .lines()
            .nth(2)
            .unwrap()
            .contains("☑ Build")
    );
    push(&mut s, "[\"Lint\",false]]}");
    assert!(
        view(&s.card, 34)
            .lines()
            .nth(1)
            .unwrap()
            .contains("☑ Build")
    );
    assert!(s.card.touch(stale, 4, false).is_none());
    assert_eq!(s.card.action(Action::Toggle).as_deref(), Some(""));
    assert_eq!(
        s.card.answers()[0]["checks"],
        json!([["Build", false], ["Lint", false]])
    );
    s.finish(None, 34);
}

#[test]
fn nested_updates_and_interruptions_preserve_the_latest_trusted_version() {
    let mut s = Stream::default();
    push(
        &mut s,
        "~~~tny-ui\n{\"id\":\"q\",\"checks\":[[\"Enabled\",false]]}\n~~~\n",
    );
    s.card.action(Action::Toggle);
    push(
        &mut s,
        "~~~tny-ui\n{\"id\":\"q\",\"checks\":[[\"Other\",true],",
    );
    assert!(view(&s.card, 30).contains("☑ Enabled"));
    s.finish(None, 30);
    assert!(view(&s.card, 30).contains("☑ Enabled"));
    assert!(s.card.take_change().notice.is_none());
}

#[test]
fn relabel_across_cards_and_change_defaults_without_transferring_edits() {
    let a = check("job", "Build", false);
    let b = check("job", "Lint", false);
    let mut d =
        Document::parse(json!({"cards":[{"id":"one","checks":[a]},{"id":"two","checks":[b]}]}))
            .unwrap();
    d.canvas.focus();
    d.canvas.action(Action::Toggle);
    let c = d
        .update(
            json!({"cards":[{"id":"two","checks":[check("job","Lint",true)]},
        {"id":"one","checks":[check("other","Test",true),check("job","Compile",false)]}]}),
        )
        .unwrap();
    assert_eq!(c.draft.as_deref(), Some("Compile"));
    assert_eq!(d.canvas.answers()[0]["checks"][0]["checked"], true);
    assert_eq!(d.canvas.answers()[1]["checks"][1]["checked"], true);
    assert_eq!(d.canvas.action(Action::Toggle).as_deref(), Some("Test"));
    d.update(json!({"cards":[{"id":"one","checks":[check("job","Compile",true)]}]}))
        .unwrap();
    assert_eq!(d.canvas.answers()[0]["checks"][0]["checked"], false);
    assert!(d.canvas.focused());
}

#[test]
fn changed_reply_clears_an_accepted_choice_and_disarms_focus() {
    let choice = |label: &str, reply: &str| json!({"cards":[{"id":"one","choices":[{"id":"go","label":label,"reply":reply}]}]});
    let mut d = Document::parse(choice("Info", "Tell me more")).unwrap();
    d.canvas.focus();
    d.canvas.action(Action::Toggle);
    d.update(choice("Details", "Tell me more")).unwrap();
    assert_eq!(d.canvas.answers()[0]["choice"]["label"], "Details");
    let change = d.update(choice("Details", "Use a different plan")).unwrap();
    assert_eq!(change.draft.as_deref(), Some(""));
    assert!(change.notice.unwrap().contains("Reply changed"));
    assert!(d.canvas.answers()[0]["choice"].is_null());
    assert!(!d.canvas.focused());
    assert!(d.canvas.action(Action::Accept).is_none());
    d.canvas.focus();
    assert_eq!(
        d.canvas.action(Action::Accept).as_deref(),
        Some("Use a different plan")
    );
}

#[test]
fn duplicate_ids_reject_the_whole_revision_without_damaging_the_old_form() {
    let mut s = Stream::default();
    let valid = json!({"id":"a","checks":[check("job","Build",false)]});
    push(&mut s, &format!("~~~tny-ui\n{valid}\n"));
    s.card.focus();
    s.card.action(Action::Toggle);
    let bad = json!({"id":"a","checks":[check("job","Test",false)],"choices":[{"id":"job","label":"Run","reply":"Run"}]});
    push(&mut s, &format!("{bad}\n~~~\n"));
    assert_eq!(s.card.controls(), 1);
    assert!(view(&s.card, 34).contains("☑ Build"));
    assert!(s.card.focused());
    assert!(s.card.take_change().notice.is_some());
    let mut d = Document::parse(json!({"cards":[valid]})).unwrap();
    d.canvas.action(Action::Toggle);
    let prior = d.canvas.answers();
    for invalid in [
        bad,
        json!({"id":"a","checks":[check("same","Job",false),check("same","Build",true)]}),
        json!({"id":"a","checks":[check("","Job",false)]}),
        json!({"id":"a","checks":[["id","Job",true]]}),
        json!({"id":"a","slider":{"id":null,"name":"N","min":0,"max":3,"value":1}}),
        json!({"id":"a","checks":[{"id":"a","label":"Job","checked":true,"run":"bad"}]}),
        json!({"id":"a","slider":{"id":"a","name":"Size","value":1,"min":0,"max":4},"checks":[check("a","Box",true)]}),
    ] {
        assert!(d.update(json!({"cards":[invalid]})).is_err());
        assert_eq!(d.canvas.answers(), prior);
    }
}

#[test]
fn changed_kind_or_legacy_namespace_cannot_inherit_a_decision() {
    let doc = |check: Value| json!({"cards":[{"id":"q","checks":[check]}]});
    let mut d = Document::parse(doc(json!(["Build", false]))).unwrap();
    d.canvas.action(Action::Toggle);
    d.update(doc(check("Build", "Build", false))).unwrap();
    assert_eq!(d.canvas.answers()[0]["checks"][0]["checked"], false);
    d.canvas.action(Action::Toggle);
    d.update(
        json!({"cards":[{"id":"q","choices":[{"id":"Build","label":"Build","reply":"Build"}]}]}),
    )
    .unwrap();
    assert!(d.canvas.answers()[0]["choice"].is_null());
    d.update(doc(check("Build", "Build", false))).unwrap();
    assert_eq!(d.canvas.answers()[0]["checks"][0]["checked"], false);
}

#[test]
fn slider_is_live_mid_object_then_clamped_and_reset_for_an_unrelated_id() {
    let mut s = Stream::default();
    push(
        &mut s,
        "~~~tny-ui\n{\"id\":\"jobs\",\"slider\":{\"id\":\"workers\",\"name\":\"Workers\",\"min\":1,\"max\":8,\"value\":3}",
    );
    let hit = s.card.layout(34, 20).hits[0];
    assert_eq!(s.card.touch(hit, 31, false).as_deref(), Some("Workers = 8"));
    push(&mut s, ",\"title\":\"How many?\"}\n");
    assert_eq!(s.card.answers()[0]["slider"]["value"], 8);
    let slider = |id: &str, max: i32| {
        format!(
            "{}\n",
            json!({"id":"jobs","slider":{"id":id,"name":"Parallel","min":1,"max":max,"value":2}})
        )
    };
    push(&mut s, &slider("workers", 6));
    let change = s.card.take_change();
    assert_eq!(change.draft.as_deref(), Some("Parallel = 6"));
    assert!(change.notice.unwrap().contains("limits"));
    assert!(s.card.touch(hit, 0, true).is_none());
    assert_eq!(s.card.answers()[0]["slider"]["value"], 6);
    push(&mut s, &slider("speed", 9));
    assert_eq!(s.card.answers()[0]["slider"]["value"], 2);
    assert_eq!(s.card.take_change().draft.as_deref(), Some(""));
}

#[cfg(feature = "terminal")]
#[test]
fn captured_drag_survives_only_the_same_track_and_no_update_can_submit() {
    use tny_ui::{
        input::{Key, Pointer::*},
        panel::{Outcome, Panel},
    };
    let doc = |title: &str, id: &str| json!({"cards":[{"id":"a","title":title,"slider":{"name":"Workers","id":id,"min":1,"max":10,"value":2}}]});
    let mut p = Panel::new(Document::parse(doc("One", "n")).unwrap());
    p.draw(40, 12, false);
    p.event(&Key::Pointer(Down, 37, 1));
    assert!(p.dragging());
    p.update(doc("Renamed", "n")).unwrap();
    p.draw(40, 12, false);
    assert!(p.dragging());
    p.update(doc(
        "A long title that wraps and changes the position of the track",
        "n",
    ))
    .unwrap();
    p.draw(40, 12, false);
    assert!(!p.dragging());
    p.event(&Key::Pointer(Up, 0, 1));
    assert_eq!(p.canvas().answers()[0]["slider"]["value"], 10);
    p.update(doc("Other", "m")).unwrap();
    assert!(p.event(&Key::Ctrl('s')).is_none());
    p.draw(40, 12, false);
    assert!(matches!(p.event(&Key::Escape), Some(Outcome::Cancelled)));
    assert!(p.update(doc("Again", "n")).is_err());
    assert!(p.event(&Key::Ctrl('s')).is_none());
}

#[test]
fn idle_frames_and_incomplete_fields_leave_the_live_targets_alone() {
    let mut s = Stream::default();
    push(
        &mut s,
        "~~~tny-ui\n{\n \"id\":\"q\",\n \"checks\":[\n  [\"A\",false]",
    );
    let hit = s.card.layout(30, 10).hits[0];
    for extra in ["", ",\n", "  [\"B", " ] }", "\\\""] {
        push(&mut s, extra);
    }
    assert_eq!(s.card.touch(hit, 3, false).as_deref(), Some("A"));
    push(&mut s, " ok\",false]\n ]\n}");
    assert_eq!(s.card.controls(), 2);
    assert_eq!(s.card.answers()[0]["checks"][0][1], true);
    assert!(s.card.touch(hit, 3, false).is_none());
    s.finish(None, 30);
}

#[test]
fn a_bad_first_definition_retracts_its_preview_and_only_its_own_draft() {
    let mut s = Stream::default();
    push(
        &mut s,
        "~~~tny-ui\n{\"id\":\"a\",\"checks\":[[\"Keep\",false]]}\n{\"id\":\"q\",\"checks\":[[\"A\",false]",
    );
    s.card.focus();
    s.card.action(Action::Toggle);
    s.card.action(Action::Last);
    assert_eq!(s.card.action(Action::Toggle).as_deref(), Some("Keep · A"));
    push(&mut s, ",[\"A\",true]]}");
    assert_eq!(s.card.controls(), 1);
    let change = s.card.take_change();
    assert_eq!(change.draft.as_deref(), Some("Keep"));
    assert!(change.notice.unwrap().contains("Invalid"));
    assert!(s.card.action(Action::Toggle).is_none());
    push(&mut s, "\n{\"id\":\"a\",\"run\":true}\n~~~\n");
    assert!(s.card.take_change().notice.unwrap().contains("ignored"));
    assert_eq!(s.card.answers()[0]["checks"][0][1], true);
}

#[test]
fn default_changes_cannot_silently_rewrite_an_accepted_form() {
    let doc = |n: i32| {
        json!({"cards":[{"id":"a",
        "slider":{"id":"count","name":"Count","min":1,"max":12,"value":n},
        "checks":[["Add",false]],"choices":[["Send","Send"]]}]})
    };
    let mut d = Document::parse(doc(5)).unwrap();
    d.canvas.action(Action::Last);
    assert_eq!(
        d.canvas.action(Action::Toggle).as_deref(),
        Some("Send (Count = 5)")
    );
    let change = d.update(doc(8)).unwrap();
    assert!(change.draft.is_none());
    assert_eq!(d.canvas.answers()[0]["slider"]["value"], 5);
    assert!(view(&d.canvas, 40).contains("‹ 5 ›"));
    d.canvas.action(Action::First);
    d.canvas.action(Action::Right);
    assert_eq!(
        d.canvas.action(Action::Accept).as_deref(),
        Some("Send (Count = 6)")
    );
}

#[test]
fn old_slider_hits_expire_even_when_the_id_and_range_are_unchanged() {
    let doc = |text: &str| {
        json!({"cards":[{"id":"a","text":text,
        "slider":{"id":"n","name":"Count","min":1,"max":12,"value":2}}]})
    };
    let mut d = Document::parse(doc("")).unwrap();
    let old = d.canvas.layout(42, 10).hits[0];
    d.update(doc("Inserted")).unwrap();
    assert!(d.canvas.touch(old, 0, true).is_none());
    let new = d.canvas.layout(42, 10).hits[0];
    assert_eq!(new.row, old.row + 1);
    assert_eq!(d.canvas.touch(new, 0, true).as_deref(), Some("Count = 1"));
}

#[test]
fn a_partial_snapshot_keeps_the_last_valid_form_and_exposes_complete_new_items() {
    let mut c = Canvas::default();
    let start = "~~~tny-ui\n{\"id\":\"a\",\"checks\":[\n[\"Keep\",false]\n";
    c.update(start, false);
    assert_eq!(c.controls(), 1);
    c.focus();
    c.action(Action::Toggle);
    c.update(&format!("{start}]}}\n~~~"), true);
    for partial in [
        "~~~tny-ui\n",
        "~~~tny-ui\n{\"id\":\"a\",\"checks\":[[\"Other\",true]",
    ] {
        c.update(partial, false);
        assert_eq!(c.controls(), 1);
        assert!(view(&c, 40).contains("☑ Keep"));
        assert!(c.focused());
    }
}

#[test]
fn every_delivery_boundary_converges_to_the_same_document() {
    let raw = concat!(
        "Intro\n~~~tny-ui\r\n",
        "{\"id\":\"form\", \"title\":\"👩‍💻\", \"checks\":[[\"L\\u0069nt\",false],",
        "{\"id\":\"tests\",\"label\":\"Test ] } 🪻\",\"checked\":true}],",
        "\"choices\":[{\"id\":\"go\",\"label\":\"Go\",\"reply\":\"Yes \\\"please\\\"\"}]}\r\n",
        "{\"id\":\"more\",\"checks\":[[\"Other\",false]]}\n~~~\nAfter"
    );
    let mut reference = Stream::default();
    let text = reference.finish(Some(raw), 32);
    let expected = reference.card.answers();
    for split in raw.char_indices().map(|(i, _)| i) {
        let mut s = Stream::default();
        s.push(&raw[..split]);
        let mut printed = s.frame(32).0;
        printed.extend(s.finish(Some(raw), 32));
        assert_eq!(s.card.answers(), expected, "split at {split}");
        assert_eq!(printed, text, "split at {split}");
    }
}

#[test]
fn archiving_an_early_answer_never_reopens_it_or_hides_another_question() {
    let mut s = Stream::default();
    let card = r#"{"id":"q","choices":[["Next","Continue"]]}"#;
    push(&mut s, &format!("~~~tny-ui\n{}", &card[..card.len() - 2]));
    assert_eq!(s.card.action(Action::Accept).as_deref(), Some("Continue"));
    let snapshot = s.take_card();
    push(&mut s, &format!("]}}\n{card}\n~~~\n~~~tny-ui\n{card}\n"));
    assert_eq!(s.card.controls(), 0);
    push(
        &mut s,
        "{\"id\":\"more\",\"checks\":[[\"Extra\",false]]}\n~~~\n",
    );
    s.finish(None, 32);
    assert_eq!(s.card.controls(), 1);
    assert_eq!(s.card.answers()[0]["id"], "more");
    assert_eq!(snapshot.answers()[0]["choice"][1], "Continue");
    s.take_card();
    s.finish(Some(&format!("~~~tny-ui\n{card}\n~~~")), 32);
    assert_eq!(s.card.controls(), 1);
    assert!(s.card.answers()[0]["choice"].is_null());
}

#[test]
fn an_authoritative_controller_can_rewrite_the_answer_without_losing_input() {
    let mut s = Stream::default();
    push(
        &mut s,
        "~~~tny-ui\n{\"id\":\"a\",\"checks\":[[\"First\",false],[\"Last\",false]]}\n",
    );
    s.card.focus();
    s.card.action(Action::Last);
    s.card.action(Action::Toggle);
    let rows = s.finish(Some("Revised\n~~~tny-ui\n{\"id\":\"a\",\"checks\":[[\"Last\",false],[\"First\",false]]}\n~~~"),40);
    assert_eq!(rows, ["Revised"]);
    assert!(view(&s.card, 40).contains("☑ Last"));
    assert_eq!(s.card.action(Action::Toggle).as_deref(), Some(""));
}

#[test]
fn interrupted_creation_preserves_complete_items_but_never_synthesizes_a_reply() {
    let mut s = Stream::default();
    push(
        &mut s,
        "~~~tny-ui\n{\"id\":\"q\",\"choices\":[[\"One\",\"Reply\"],[\"Two\",\"half",
    );
    assert_eq!(s.card.controls(), 1);
    s.card.focus();
    s.card.action(Action::Toggle);
    assert!(s.finish(None, 32).is_empty());
    assert_eq!(s.card.controls(), 1);
    assert_eq!(s.card.answers()[0]["choice"], json!(["One", "Reply"]));
    assert!(!view(&s.card, 32).contains("half"));
}

#[test]
fn oversized_or_truncated_revisions_cannot_clear_or_leak_the_existing_card() {
    let mut s = Stream::default();
    push(
        &mut s,
        "~~~tny-ui\n{\"id\":\"q\",\"checks\":[[\"Keep\",false]]}\n",
    );
    s.card.focus();
    s.card.action(Action::Toggle);
    push(
        &mut s,
        &format!("{{\"id\":\"q\",\"text\":\"{}\"}}\n", "x".repeat(32768)),
    );
    assert!(s.card.take_change().notice.unwrap().contains("32 KiB"));
    push(
        &mut s,
        "{\"id\":\"q\",\"checks\":[[\"Remove\",true],\n~~~\n",
    );
    assert!(s.card.take_change().notice.unwrap().contains("ignored"));
    assert!(s.card.focused());
    assert_eq!(s.card.answers()[0]["checks"], json!([["Keep", true]]));
    assert!(s.finish(None, 32).is_empty());
}

#[test]
fn a_tapped_choice_cannot_retarget_space_when_it_disappears() {
    let mut d =
        Document::parse(json!({"cards":[{"id":"a","choices":[["A","A"],["B","B"]]}]})).unwrap();
    let hit = d.canvas.layout(38, 10).hits[1];
    d.canvas.touch(hit, 4, false);
    d.update(json!({"cards":[{"id":"a","choices":[["A","A"]]}]}))
        .unwrap();
    assert!(d.canvas.focus_lost());
    assert!(d.canvas.action(Action::Toggle).is_none());
    assert!(d.canvas.answers()[0]["choice"].is_null());
}

#[test]
fn many_fences_cannot_evade_the_live_card_limit() {
    let mut s = Stream::default();
    let form = |i| format!("~~~tny-ui\n{{\"id\":\"{i}\",\"checks\":[[\"Item\",false]]}}\n~~~\n");
    let mut snapshot = Canvas::default();
    for i in 0..20 {
        push(&mut s, &form(i));
        snapshot.update(&form(i), false);
        assert_eq!(s.card.controls(), (i + 1).min(12));
        assert_eq!(snapshot.controls(), s.card.controls());
    }
    let fresh = form(21);
    snapshot.update(&fresh, true);
    assert_eq!(snapshot.controls(), 1);
}
