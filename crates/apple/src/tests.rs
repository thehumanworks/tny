use super::*;

const FORM: &str = r#"~~~tny-md
---
tny: 1
---
<form id="review">
  <input id="title" label="Title" required />
  <button action="reset">Reset</button>
  <button action="submit">Stage</button>
</form>
~~~
"#;
const CARD: &str = r#"~~~tny-ui
{"id":"jobs","choices":[["Review","Review these jobs"]]}
~~~
"#;

fn call(reply: &mut Reply, request: Value) -> Result<Value, String> {
    reply.dispatch(serde_json::from_value(request).map_err(|e| e.to_string())?)
}

#[test]
fn repeated_fences_are_independent_and_keep_their_position_among_cards() {
    let source = format!("Préface 🦀\n{FORM}{CARD}More\n{FORM}After");
    let mut reply = Reply::new(&source, true).unwrap();
    let blocks = reply.snapshot().unwrap();
    let kinds: Vec<_> = blocks.iter().map(|b| b["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["prose", "form", "card", "prose", "form", "prose"]);
    assert_eq!(blocks[0]["text"], "Préface 🦀\n");
    assert_eq!(blocks[1]["index"], 0);
    assert_eq!(blocks[2]["id"], "jobs");
    assert_eq!(blocks[4]["index"], 1);
    let set = json!({"op":"set","form":1,"id":"title","value":"Crème"});
    let edits = call(&mut reply, set.clone()).unwrap();
    assert_eq!(edits["blocks"][1]["values"]["title"], "");
    assert_eq!(edits["blocks"][4]["values"]["title"], "Crème");
    assert!(edits["draft"].is_null());
    let submit = json!({"op":"press","form":1,"id":"submit"});
    let result = call(&mut reply, submit.clone()).unwrap();
    assert_eq!(result["draft"], "Title = Crème");
    assert_eq!(result["blocks"][1]["live"], true);
    assert_eq!(result["blocks"][4]["live"], false);
    assert!(call(&mut reply, submit).is_err());
    assert!(call(&mut reply, set).is_err());
    assert!(call(&mut reply, json!({"op":"read"})).unwrap()["draft"].is_null());
}

#[test]
fn incomplete_turns_are_read_only_even_when_the_fences_already_closed() {
    let source = format!("{CARD}{FORM}");
    let mut preview = Reply::new(&source, false).unwrap();
    let blocks = preview.snapshot().unwrap();
    assert!(blocks.iter().all(|b| b["kind"] != "form"));
    let command =
        json!({"op":"card","card":"jobs","id":blocks[0]["choices"][0]["id"],"value":null});
    assert!(call(&mut preview, command.clone()).is_err());
    assert_eq!(preview.snapshot().unwrap(), blocks);
    let mut live = Reply::new(&source, true).unwrap();
    let response = call(&mut live, command).unwrap();
    assert_eq!(response["draft"], "Review these jobs");
    assert_eq!(response["blocks"][0]["choices"][0]["selected"], true);
    assert_eq!(response["blocks"][1]["live"], true);
    assert_eq!(preview.snapshot().unwrap(), blocks);
}

#[test]
fn reset_and_cancel_never_stage_an_answer_or_revive_a_session() {
    let mut reply = Reply::new(FORM, true).unwrap();
    let set = json!({"op":"set","form":0,"id":"title","value":"Proof"});
    let submit = json!({"op":"press","form":0,"id":"submit"});
    let reset = json!({"op":"press","form":0,"id":"reset"});
    let cancel = json!({"op":"cancel","form":0});
    assert!(call(&mut reply, submit.clone()).is_err());
    assert!(call(&mut reply, json!({"op":"press","form":0,"id":"title"})).is_err());
    assert!(call(&mut reply, json!({"op":"cancel","form":1})).is_err());
    assert!(call(&mut reply, json!({"op":"send"})).is_err());
    call(&mut reply, set.clone()).unwrap();
    let cleared = call(&mut reply, reset).unwrap();
    assert!(cleared["draft"].is_null());
    assert_eq!(cleared["blocks"][0]["values"]["title"], "");
    assert!(call(&mut reply, submit.clone()).is_err());
    call(&mut reply, set).unwrap();
    let cancelled = call(&mut reply, cancel.clone()).unwrap();
    assert!(cancelled["draft"].is_null());
    assert_eq!(cancelled["blocks"][0]["values"], json!({}));
    assert_eq!(cancelled["blocks"][0]["live"], false);
    assert!(call(&mut reply, submit).is_err());
    assert!(call(&mut reply, cancel).is_err());
}

#[test]
fn a_selected_sample_must_come_from_the_displayed_series() {
    let source = r#"~~~tny-md
---
tny: 1
---
<form id="latency">
  <series id="sample" label="Latency" unit="ms" values="-1,2" ids="a,b" />
  <button action="submit">Stage</button>
</form>
~~~"#;
    let mut reply = Reply::new(source, true).unwrap();
    let blocks = reply.snapshot().unwrap();
    let series = &blocks[0]["nodes"][0]["children"][0];
    assert_eq!(series["ids"], json!(["a", "b"]));
    assert_eq!(series["samples"], json!([-1.0, 2.0]));
    let set = |value: &str| json!({"op":"set","form":0,"id":"sample","value":value});
    let submit = json!({"op":"press","form":0,"id":"submit"});
    assert!(call(&mut reply, set("other")).is_err());
    assert!(call(&mut reply, submit.clone()).is_err());
    call(&mut reply, set("b")).unwrap();
    assert_eq!(
        call(&mut reply, submit).unwrap()["draft"],
        "Latency = b · 2 ms (2/2)"
    );
}

#[test]
fn malformed_incomplete_and_quoted_forms_remain_literal() {
    for source in [
        FORM.replace("required", "onclick=\"run\""),
        FORM.trim_end_matches("~~~\n").to_owned(),
        format!("~~~~example\n{FORM}~~~~"),
        "<button action=\"submit\">Click</button>".to_owned(),
    ] {
        let reply = Reply::new(&source, true).unwrap();
        assert_eq!(
            reply.snapshot().unwrap(),
            [json!({"kind":"prose","text":source})]
        );
    }
    assert!(Reply::new("\0", true).is_err());
    assert!(Reply::new(&"x".repeat(LIMIT + 1), false).is_err());
    assert!(Reply::new(&FORM.repeat(33), true).is_err());
}
