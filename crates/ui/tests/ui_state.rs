use serde_json::{Value, json};
use tny_ui::{
    document::{Document, snippet},
    ui::{Event, Outcome, Session},
};

const FORM: &str = r#"
<form id="review">
  <input id="title" label="Title" required />
  <check id="rush">Express</check>
  <choice id="finish" label="Finish">
    <option value="gloss">Glossy</option>
    <option value="silk">Silk</option>
  </choice>
  <slider id="n" label="Copies" min="-2147483648" max="2147483647" value="2" />
  <row>
    <button action="submit">Review</button>
    <button action="reset">Reset</button>
    <button action="cancel">Cancel</button>
  </row>
</form>"#;

fn doc(source: &str) -> Document {
    snippet(source).unwrap()
}

fn open() -> Session {
    Session::new(doc(FORM), "host/message/block-1", 1)
}

#[test]
fn local_snapshot_is_private_and_replacement_requires_a_fresh_choice() {
    let source = r#"<form id="trace">
        <series id="sample" label="Latency" unit="ms" ref="requests" />
        <button action="submit">Stage</button></form>"#;
    let mut data = doc(source);
    let mut missing = Session::new(data.clone(), "missing", 1);
    assert!(missing.handle(Event::Right).is_err());
    assert!(missing.answer(&json!({"sample":"private"})).is_err());
    data.bind_series(
        "requests",
        vec!["private".into(), "other".into()],
        vec![500., 10.],
    )
    .unwrap();
    assert!(!serde_json::to_string(&data).unwrap().contains("private"));
    let mut session = Session::new(data.clone(), "snapshot", 1);
    session.handle(Event::Home).unwrap();
    assert_eq!(session.sample_index("sample"), Some(0));
    session.handle(Event::Reset).unwrap();
    assert!(session.handle(Event::Submit).is_err());
    session.handle(Event::End).unwrap();
    session.replace(data, 2).unwrap();
    assert_eq!(session.sample_index("sample"), None);
    assert!(session.handle(Event::Submit).is_err());
    let submitted = session.answer(&json!({"sample":"private"})).unwrap();
    assert_eq!(
        serde_json::to_value(submitted).unwrap()["values"],
        json!({"sample":"private"})
    );
    assert!(session.handle(Event::Submit).is_err());
}

fn text(s: &str) -> Event {
    Event::Text { text: s.into() }
}

fn set(id: &str, value: Value) -> Event {
    Event::Set {
        id: id.into(),
        value,
    }
}

fn edit(s: &mut Session, event: Event) {
    assert_eq!(s.handle(event), Ok(None));
}

#[test]
fn named_buttons_resolve_exactly_and_consume_once_without_navigation() {
    let mut s = Session::new(
        doc(r#"<button id="a" action="submit">One</button>
               <button id="b" action="submit">Two</button>"#),
        "live",
        1,
    );
    assert_eq!(s.focus(), Some("a"));
    assert!(s.activate_button("submit").is_err());
    assert!(s.confirm_field("b").is_err());
    edit(&mut s, Event::Blur);
    assert!(s.activate_button("b").is_err());
    edit(&mut s, Event::Focus);
    assert!(matches!(
        s.activate_button("b"),
        Ok(Some(Outcome::Submitted { .. }))
    ));
    assert_eq!(s.draft().as_deref(), Some("Two"));
    assert!(s.activate_button("b").is_err());
    assert!(s.activate_button("a").is_err());
}

#[test]
fn named_review_cannot_dismiss_errors_or_act_on_changed_controls() {
    let mut s = open();
    assert!(s.activate_button("submit").is_err());
    assert!(s.notice("title").is_some());
    assert!(!s.needs_review("title"));
    assert!(s.confirm_field("title").is_err());
    s.replace(doc(&FORM.replace("Express", "Overnight")), 2)
        .unwrap();
    assert_eq!(s.activate_button("reset"), Ok(None));
    edit(&mut s, set("title", json!("Print")));
    assert!(s.activate_button("submit").is_err());
    assert!(s.needs_review("rush"));
    assert!(s.activate_button("rush").is_err());
    edit(&mut s, Event::Blur);
    assert!(s.confirm_field("rush").is_err());
    edit(&mut s, Event::Focus);
    s.confirm_field("rush").unwrap();
    assert!(!s.needs_review("rush"));
    assert!(s.confirm_field("rush").is_err());
    assert_eq!(s.values()["rush"], false);
    s.replace(doc(r#"<button id="rush" action="submit">Send</button>"#), 3)
        .unwrap();
    assert!(s.confirm_field("rush").is_err());
    assert!(s.interactive());
    assert!(s.draft().is_none());
}

#[test]
fn inline_series_uses_the_same_ids_as_a_named_selection() {
    use tny_ui::ui::inline_series;
    let data = doc(r#"<series label="Time" unit="s" values="3, 1" />
        <series label="Local" unit="s" ref="data" />
        <form id="review">
          <series id="sample" label="Time" unit="s" values="-2, 3" ids="a, b" />
          <button action="cancel">Cancel</button>
        </form>"#);
    assert_eq!(inline_series(&data.nodes()[0]).unwrap().0, ["#1", "#2"]);
    assert!(inline_series(&data.nodes()[1]).is_none());
    let (ids, values) = inline_series(&data.nodes()[2].children[0]).unwrap();
    assert_eq!(ids, ["a", "b"]);
    assert_eq!(values, [-2., 3.]);
    let mut s = Session::new(data, "series", 1);
    edit(&mut s, set("sample", json!(ids[1])));
    assert_eq!(s.sample_index("sample"), Some(1));
    assert_eq!(s.activate_button("cancel"), Ok(Some(Outcome::Cancelled)));
    assert_eq!(s.values(), json!({}));
}

#[test]
fn activate_validates_and_returns_one_snapshot_and_a_labelled_draft() {
    let mut s = open();
    assert_eq!(
        s.values(),
        json!({"title":"","rush":false,"finish":null,"n":2})
    );
    assert_eq!(s.focus(), Some("title"));
    assert!(s.draft().is_none());
    assert!(s.handle(Event::Submit).is_err());
    assert_eq!(s.focus(), Some("title"));
    assert!(s.notice("title").is_some());
    edit(&mut s, text("Last light"));
    assert!(s.notice("title").is_none());
    for event in [
        Event::Next,
        Event::Toggle,
        Event::Next,
        Event::Right,
        Event::Next,
        Event::Left,
        Event::Next,
    ] {
        edit(&mut s, event);
    }
    assert_eq!(s.focus(), Some("submit"));
    edit(&mut s, text(" "));
    let first = s.handle(Event::Activate).unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(first).unwrap(),
        json!({
            "status":"submitted","id":"review",
            "values":{"title":"Last light","rush":true,"finish":"gloss","n":1}
        })
    );
    assert_eq!(
        s.draft().as_deref(),
        Some("Title = Last light · Express = yes · Finish = Glossy · Copies = 1")
    );
    assert!(!s.interactive());
    assert!(s.handle(Event::Cancel).is_err());
    assert!(s.handle(Event::Submit).is_err());
    assert!(s.replace(doc(FORM), 2).is_err());
}

#[test]
fn standalone_button_preserves_the_pressed_label_but_prose_cannot_submit() {
    let mut read = Session::new(doc("A plain paragraph."), "a", 0);
    assert!(!read.interactive());
    assert!(read.handle(Event::Submit).is_err());
    assert!(read.validate(&json!({})).is_err());
    let mut s = Session::new(
        doc(r#"<button id="go" action="submit">Keep reading</button>"#),
        "b",
        0,
    );
    assert_eq!(
        s.handle(Event::Activate).unwrap(),
        Some(Outcome::Submitted {
            id: "reply".into(),
            values: json!({})
        })
    );
    assert_eq!(s.draft().as_deref(), Some("Keep reading"));
}

#[test]
fn unicode_editing_never_splits_clusters_or_invokes_an_action() {
    let mut s = open();
    for event in [
        text("é"),
        text("👩"),
        text("\u{200d}"),
        text("💻"),
        text("e\u{301}"),
        Event::Left,
        Event::Backspace,
    ] {
        edit(&mut s, event);
    }
    assert_eq!(s.values()["title"], "ée\u{301}");
    edit(&mut s, Event::Delete);
    edit(&mut s, Event::Home);
    edit(&mut s, Event::Toggle);
    edit(&mut s, Event::End);
    edit(&mut s, text("A👩‍💻👩‍💻B"));
    assert_eq!(s.values()["title"], " éA👩‍💻👩‍💻B");
    let burst = "界!".repeat(256);
    edit(&mut s, set("title", json!(burst)));
    for invalid in ["\n", "\r", "👩‍💻", "\x1b]52;bad\x07", "\u{9b}2J", "\u{2067}"] {
        assert!(s.handle(text(invalid)).is_err());
        assert_eq!(s.values()["title"], burst);
    }
    assert!(s.interactive());
}

#[test]
fn external_answers_must_be_complete_typed_and_safe() {
    let s = open();
    let valid = json!({"title":" A ","rush":true,"finish":null,"n":-2147483648i64});
    assert_eq!(s.validate(&valid), Ok(valid.clone()));
    for (id, value) in [
        ("title", json!(" ")),
        ("title", json!("\x1b[2J")),
        ("title", json!("\u{202e}")),
        ("title", json!("a".repeat(1025))),
        ("title", Value::Null),
        ("rush", json!(1)),
        ("finish", json!("unknown")),
        ("finish", json!(false)),
        ("n", json!(-2147483649i64)),
        ("n", json!(2147483648i64)),
        ("n", json!(1.3)),
        ("n", json!("1")),
        ("other", Value::Null),
    ] {
        let mut invalid = valid.clone();
        invalid[id] = value;
        assert!(s.validate(&invalid).is_err(), "{invalid}");
    }
    let mut missing = valid;
    missing.as_object_mut().unwrap().remove("finish");
    assert!(s.validate(&missing).is_err());
    assert!(s.validate(&Value::Null).is_err());
    assert_eq!(s.values()["title"], "");
}

#[test]
fn edits_follow_identity_across_reorder_and_survive_invalid_or_stale_replacements() {
    let mut s = open();
    edit(&mut s, text("A"));
    edit(&mut s, Event::Next);
    edit(&mut s, Event::Toggle);
    edit(&mut s, set("finish", json!("silk")));
    edit(&mut s, set("n", json!(8)));
    let prior = s.values();
    assert!(snippet(&FORM[..FORM.len() - 1]).is_err());
    assert!(s.replace(doc("Other"), 1).is_err());
    assert_eq!(s.values(), prior);
    let replacement = doc(r#"<form id="review">
      <check id="rush">Express</check>
      <input id="title" label="Title" value="replacement" />
      <slider id="n" label="Copies" min="0" max="4" value="3" />
      <choice id="finish" label="Finish" value="gloss"><option value="gloss">Glossy</option></choice>
      <button action="submit">Apply</button>
    </form>"#);
    s.replace(replacement, 2).unwrap();
    assert_eq!(s.revision(), 2);
    assert_eq!(s.instance(), "host/message/block-1");
    assert_eq!(s.focus(), Some("rush"));
    assert_eq!(
        s.values(),
        json!({"title":"A","rush":true,"n":4,"finish":null})
    );
    assert!(s.notice("n").is_some());
    assert!(s.notice("finish").is_some());
    edit(&mut s, Event::Next);
    assert_eq!(s.focus(), Some("title"));
    edit(&mut s, Event::Reset);
    assert_eq!(
        s.values(),
        json!({"title":"replacement","rush":false,"n":3,"finish":"gloss"})
    );
    assert!(s.notice("n").is_some());
    edit(&mut s, set("n", json!(3)));
    edit(&mut s, set("finish", json!("gloss")));
    assert_eq!(s.notice("n"), None);
    s.replace(doc(FORM), 3).unwrap();
    assert!(s.notice("finish").is_none());
    assert_eq!(s.values()["title"], "");
}

#[test]
fn losing_focus_or_reusing_an_id_cannot_redirect_an_activation() {
    let mut s = open();
    edit(&mut s, text("typed"));
    edit(&mut s, Event::Blur);
    edit(&mut s, text("lost"));
    edit(&mut s, Event::Submit);
    assert_eq!(s.values()["title"], "typed");
    edit(&mut s, Event::Focus);
    s.replace(
        doc(r#"<form id="review"><button id="title" action="submit">Other</button></form>"#),
        2,
    )
    .unwrap();
    assert_eq!(s.focus(), None);
    edit(&mut s, Event::Activate);
    assert!(s.interactive());
    edit(&mut s, Event::Next);
    s.replace(
        doc(r#"<form id="review"><button id="title" action="cancel">Stop</button></form>"#),
        3,
    )
    .unwrap();
    edit(&mut s, Event::Activate);
    assert!(s.interactive());
    s.replace(doc(FORM), 4).unwrap();
    assert_eq!(s.values()["title"], "");
    edit(&mut s, set("title", json!("independent")));
    s.replace(doc(&FORM.replace("review", "copy")), 5).unwrap();
    assert_eq!(s.values()["title"], "");
    let outcome = s.handle(Event::Cancel).unwrap().unwrap();
    assert_eq!(outcome.draft(), None);
    assert_eq!(s.draft(), None);
    assert_eq!(
        serde_json::to_value(outcome).unwrap(),
        json!({"status":"cancelled"})
    );
    assert!(s.handle(Event::Cancel).is_err());
}

// Exhaust every sequence in increasing length. A failing assertion reports
// a shortest replay using the action names, independent of terminal timing.
#[test]
fn bounded_histories_preserve_edits_and_consume_at_most_once() {
    let sources = [
        doc(
            r#"<form id="r"><check id="a">A</check><check id="b">B</check><button action="submit">Send</button></form>"#,
        ),
        doc(
            r#"<form id="r"><check id="b">B</check><check id="a">A</check><button action="submit">Send</button></form>"#,
        ),
    ];
    let ops = [
        "set-a", "set-b", "reorder", "stale", "reset", "submit", "cancel",
    ];
    for len in 1..=5 {
        for mut n in 0..ops.len().pow(len) {
            let mut s = Session::new(sources[0].clone(), "h/m/1", 0);
            let mut expected = json!({"a":false,"b":false});
            let mut consumed = false;
            let mut trace = Vec::new();
            for _ in 0..len {
                let op = ops[n % ops.len()];
                trace.push(op);
                n /= ops.len();
                let mut terminal = false;
                let result = match op {
                    "stale" | "reorder" => {
                        let rev = s.revision() + u64::from(op == "reorder");
                        s.replace(sources[(rev % 2) as usize].clone(), rev)
                            .map(|_| None)
                    }
                    "reset" => {
                        expected = json!({"a":false,"b":false});
                        s.handle(Event::Reset)
                    }
                    "submit" | "cancel" => {
                        terminal = true;
                        s.handle(if op == "submit" {
                            Event::Submit
                        } else {
                            Event::Cancel
                        })
                    }
                    _ => {
                        let key = op.strip_prefix("set-").unwrap();
                        expected[key] = Value::Bool(true);
                        s.handle(set(key, Value::Bool(true)))
                    }
                };
                if consumed || op == "stale" {
                    assert!(result.is_err(), "{trace:?}");
                } else {
                    let value = result.unwrap_or_else(|e| panic!("{trace:?}: {e}"));
                    assert_eq!(value.is_some(), terminal, "{trace:?}");
                    match value {
                        Some(Outcome::Submitted { values, .. }) => {
                            assert_eq!(values, expected, "{trace:?}")
                        }
                        Some(Outcome::Cancelled) => assert_eq!(op, "cancel", "{trace:?}"),
                        None => assert_eq!(s.values(), expected, "{trace:?}"),
                    }
                    consumed = terminal;
                }
            }
        }
    }
}

#[test]
fn external_answer_is_atomic_and_consumed_across_all_input_paths() {
    let mut s = open();
    edit(&mut s, text("local"));
    let valid = json!({"title":"new","rush":true,"finish":"silk","n":10});
    let mut missing = valid.clone();
    missing.as_object_mut().unwrap().remove("rush");
    assert!(s.answer(&missing).is_err());
    let mut wrong = valid.clone();
    wrong["n"] = json!(true);
    assert!(s.answer(&wrong).is_err());
    assert_eq!(s.values()["title"], "local");
    assert_eq!(
        s.answer(&valid).unwrap(),
        Outcome::Submitted {
            id: "review".into(),
            values: valid.clone()
        }
    );
    assert_eq!(s.values(), valid);
    assert_eq!(
        s.draft().as_deref(),
        Some("Title = new · Express = yes · Finish = Silk · Copies = 10")
    );
    assert!(s.answer(&valid).is_err());
    assert!(s.handle(Event::Cancel).is_err());
    for source in [
        "<text>Only a preview</text>",
        r#"<form id="r"><button action="cancel">Return</button></form>"#,
        r#"<button id="one" action="submit">First</button><button id="two" action="submit">Second</button>"#,
    ] {
        let mut session = Session::new(doc(source), "host/message/2", 1);
        assert!(session.answer(&json!({})).is_err());
        assert!(session.draft().is_none());
    }
}

fn changed(field: &str) -> Document {
    doc(&format!(
        r#"<form id="r">{field}<button action="submit">Send</button></form>"#
    ))
}

#[test]
fn review_reworded_fields_do_not_inherit_authority_or_focus() {
    for (original, new, edit_value, replacement) in [
        (
            r#"<check id="f">Include the photo credit</check>"#,
            r#"<check id="f">Publish publicly</check>"#,
            json!(true),
            json!(false),
        ),
        (
            r#"<check id="f">Include the photo credit</check>"#,
            r#"<check id="f" checked>Publish publicly</check>"#,
            json!(true),
            json!(true),
        ),
        (
            r#"<input id="f" label="Public title"/>"#,
            r#"<input id="f" label="Remove file" value="default"/>"#,
            json!("private"),
            json!("default"),
        ),
        (
            r#"<slider id="f" label="Pages" min="1" max="10" value="3"/>"#,
            r#"<slider id="f" label="Recipients" min="1" max="10" value="3"/>"#,
            json!(8),
            json!(3),
        ),
        (
            r#"<choice id="f" label="File to keep"><option value="a">Notes</option></choice>"#,
            r#"<choice id="f" label="File to delete"><option value="a">Notes</option></choice>"#,
            json!("a"),
            Value::Null,
        ),
    ] {
        let mut s = Session::new(changed(original), "m/1", 1);
        edit(&mut s, set("f", edit_value));
        s.replace(changed(new), 2).unwrap();
        assert_eq!(s.focus(), None, "{original}");
        assert_eq!(s.values()["f"], replacement);
        assert!(s.notice("f").unwrap().contains("Enter"));
        edit(&mut s, Event::Activate);
        assert!(s.handle(Event::Submit).is_err());
        assert_eq!(s.focus(), Some("f"));
        edit(&mut s, Event::Activate);
        assert_eq!(s.notice("f"), None);
        assert_eq!(
            s.handle(Event::Submit).unwrap(),
            Some(Outcome::Submitted {
                id: "r".into(),
                values: json!({"f":replacement})
            })
        );
    }
}

#[test]
fn review_clamped_values_cannot_be_confirmed_by_reset_or_a_new_button() {
    let before = r#"<slider id="n" label="Quantity" min="0" max="100" value="1"/>"#;
    let after = r#"<slider id="n" label="Quantity" min="0" max="50" value="1"/>"#;
    let mut s = Session::new(changed(before), "a", 1);
    edit(&mut s, set("n", json!(80)));
    s.replace(changed(after), 2).unwrap();
    assert_eq!(s.values()["n"], 50);
    assert!(s.handle(Event::Submit).is_err());
    assert_eq!(s.focus(), Some("n"));
    let revised = doc(&format!(
        r#"<form id="r">{after}<button id="go" action="submit">Approved</button><button action="reset">Reset</button></form>"#
    ));
    s.replace(revised.clone(), 3).unwrap();
    edit(&mut s, Event::Next);
    assert!(s.handle(Event::Activate).is_err());
    edit(&mut s, Event::Reset);
    assert_eq!(s.values()["n"], 1);
    s.replace(revised, 4).unwrap();
    assert!(s.handle(Event::Submit).is_err());
    assert!(s.notice("n").unwrap().contains("Enter"));
    edit(&mut s, Event::Right);
    assert_eq!(s.values()["n"], 2);
    assert!(s.handle(Event::Submit).unwrap().is_some());
}

#[test]
fn review_lost_or_relabelled_options_need_a_new_explicit_decision() {
    let a = r#"<choice id="f" label="Finish"><option value="a">Matte</option><option value="b">Silk</option></choice>"#;
    for b in [
        a.replace("Matte", "Gloss"),
        a.replace(r#"<option value="a">Matte</option>"#, ""),
    ] {
        let mut s = Session::new(changed(a), "m", 1);
        edit(&mut s, set("f", json!("a")));
        s.replace(changed(&b), 2).unwrap();
        assert_eq!(s.values()["f"], Value::Null);
        assert!(s.handle(Event::Submit).is_err());
        s.replace(changed(&b), 3).unwrap();
        assert!(s.handle(Event::Submit).is_err());
        assert!(s.answer(&json!({})).is_err());
        assert!(s.handle(Event::Submit).is_err());
        assert_eq!(
            s.answer(&json!({"f":"b"})).unwrap(),
            Outcome::Submitted {
                id: "r".into(),
                values: json!({"f":"b"})
            }
        );
    }
}

#[test]
fn review_no_op_input_never_confirms_a_reworded_field() {
    let mut s = Session::new(changed(r#"<input id="x" label="First"/>"#), "x", 1);
    edit(&mut s, text("before"));
    s.replace(changed(r#"<input id="x" label="Other"/>"#), 2)
        .unwrap();
    assert!(s.handle(Event::Submit).is_err());
    edit(&mut s, text(""));
    edit(&mut s, Event::Delete);
    assert!(s.handle(Event::Submit).is_err());
    edit(&mut s, text("after"));
    assert!(s.handle(Event::Submit).unwrap().is_some());
}
