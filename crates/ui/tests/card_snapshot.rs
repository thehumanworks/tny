use serde_json::{Value, json};
use tny_ui::{Action, Canvas};

#[test]
fn snapshot_interleaves_prose_and_portable_content_without_a_frame() {
    let mut canvas = Canvas::default();
    canvas.update(r#"Before
~~~tny-ui
{"id":"p","title":"Compile","metrics":[["Build",3]],"units":{"Build":"s","trend":"ms"},"steps":[["Tests","active"]],"bars":[["delta",-1]],"trend":["2",3],"progress":"50","table":[["A",2]]}
~~~
After"#, true);
    let blocks = canvas.snapshot();
    assert_eq!(blocks[0], json!({"kind":"prose","text":"Before\n"}));
    assert_eq!(blocks[2], json!({"kind":"prose","text":"After"}));
    let card = &blocks[1];
    assert_eq!(card["kind"], "card");
    assert_eq!(card["metrics"], json!([["Build", "3 s"]]));
    assert_eq!(card["units"]["trend"], "ms");
    assert_eq!(card["steps"], json!([["Tests", "active"]]));
    assert_eq!(card["bars"], json!([["delta", -1.0]]));
    assert_eq!(card["trend"], json!([2.0, 3.0]));
    assert_eq!(card["progress"], 50.0);
    assert_eq!(card["table"], json!([["A", "2"]]));
}

#[test]
fn native_changes_match_the_terminal_and_reconcile_as_one_unsent_draft() {
    let mut canvas = Canvas::default();
    let prefix = r#"~~~tny-ui
{"id":"x","checks":[{"id":"lint","label":"Lint","checked":false}"#;
    canvas.update(prefix, false);
    let first = canvas.snapshot();
    let check = first[0]["checks"][0]["id"].as_str().unwrap();
    assert_eq!(canvas.interact("x", check, json!(true)).unwrap(), "Lint");
    let full = format!(
        "{prefix}{}",
        r#"]}
{"id":"y","slider":{"name":"Jobs","min":1,"max":5,"value":1},"choices":[["Use","Proceed"]]}
~~~"#
    );
    canvas.update(&full, true);
    let blocks = canvas.snapshot();
    let slider = blocks[1]["slider"]["id"].as_str().unwrap();
    let choice = blocks[1]["choices"][0]["id"].as_str().unwrap();
    assert_eq!(
        canvas.interact("y", slider, json!(2)).unwrap(),
        "Lint · Jobs = 2"
    );
    let reply = canvas.interact("y", choice, Value::Null).unwrap();
    assert_eq!(reply, "Lint · Proceed (Jobs = 2)");
    let mut terminal = Canvas::default();
    terminal.update(&full, true);
    for action in [Action::Toggle, Action::Next, Action::Right, Action::Next] {
        terminal.action(action);
    }
    assert_eq!(terminal.action(Action::Accept).unwrap(), reply);
    assert_eq!(canvas.answers(), terminal.answers());
    assert_eq!(canvas.snapshot(), terminal.snapshot());
    canvas.update(
        &full.replace("Lint", "Tests").replace("Proceed", "Wait"),
        true,
    );
    let change = canvas.take_change();
    assert_eq!(change.draft.as_deref(), Some("Tests · Jobs = 2"));
    assert_eq!(change.notice, Some("Reply changed · select again"));
    assert_eq!(canvas.snapshot()[0]["checks"][0]["id"], check);
    assert_eq!(canvas.snapshot()[1]["choices"][0]["selected"], false);
    canvas.update("done", true);
    assert!(canvas.interact("x", check, json!(false)).is_err());
}

#[test]
fn controls_have_distinct_keys_and_reject_bad_values_without_committing_defaults() {
    let mut canvas = Canvas::default();
    canvas.update(r#"~~~tny-ui
{"id":"x","slider":{"name":"A","min":1,"max":2,"value":2},"checks":[["A",true],{"id":"A","label":"B","checked":false}],"choices":[["C","OK"]]}
~~~"#, true);
    let blocks = canvas.snapshot();
    let card = &blocks[0];
    let slider = card["slider"]["id"].as_str().unwrap();
    let a = card["checks"][0]["id"].as_str().unwrap();
    let b = card["checks"][1]["id"].as_str().unwrap();
    let c = card["choices"][0]["id"].as_str().unwrap();
    assert_ne!(slider, a);
    assert_ne!(a, b);
    for (id, value) in [
        (slider, json!(0)),
        (slider, json!(1.25)),
        (slider, json!(4294967297_i64)),
        (a, json!(1)),
        (c, json!("execute")),
        ("unknown", json!(true)),
    ] {
        assert!(canvas.interact("x", id, value).is_err());
    }
    assert_eq!(canvas.snapshot(), blocks);
    assert_eq!(
        canvas.interact("x", b, json!(true)).unwrap(),
        "A = 2 · A, B"
    );
    assert_eq!(canvas.interact("x", a, json!(false)).unwrap(), "A = 2 · B");
    assert_eq!(
        canvas.interact("x", c, Value::Null).unwrap(),
        "OK (A = 2 · B)"
    );
    assert_eq!(canvas.interact("x", c, Value::Null).unwrap(), "A = 2 · B");
}
