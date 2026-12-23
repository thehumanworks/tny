//! Compare what reaches terminal history with an independent complete snapshot.
use serde_json::json;
use tny_ui::{Action, Canvas, Stream, palette, tool::Document};

#[test]
fn submit_stays_between_paragraphs_at_all_179_boundaries() {
    let source = r#"## Submit button
Please submit by pressing the button below.
~~~tny-ui
{"id":"run","choices":[{"id":"post","label":"Submit","reply":"Submit"}]}
~~~
You can still edit the draft.
"#;
    assert_eq!(source.len() + 1, 179);
    let mut snapshot = Canvas::default();
    snapshot.update(source, true);
    let expected = snapshot.render(60);
    let mut out_of_order = 0;
    for split in 0..=source.len() {
        let mut stream = Stream::default();
        stream.push(&source[..split]);
        let mut history = stream.frame(60).0;
        stream.push(&source[split..]);
        history.extend(stream.finish(None, 60));
        let view = stream.card.layout(60, 10);
        history.extend(view.rows);
        if history != expected {
            out_of_order += 1;
        }
        assert_eq!(
            stream.card.touch(view.hits[0], 5, false).as_deref(),
            Some("Submit")
        );
    }
    assert_eq!(out_of_order, 0, "{out_of_order}/179 splits out of order");
}

fn every_split(source: &str) -> String {
    let mut snapshot = Canvas::default();
    snapshot.update(source, true);
    let expected = snapshot.render(48);
    for split in 0..=source.len() {
        // A transport can split inside a UTF-8 scalar. Save its incomplete
        // bytes for the second chunk before yielding strings to Stream.
        let first = &source.as_bytes()[..split];
        let n = std::str::from_utf8(first).map_or_else(|e| e.valid_up_to(), str::len);
        let mut stream = Stream::default();
        stream.push(&source[..n]);
        let mut history = stream.frame(48).0;
        stream.push(&source[n..]);
        history.extend(stream.finish(Some(source), 48));
        assert_eq!(stream.card.answers(), snapshot.answers(), "byte {split}");
        history.extend(stream.take_card().render(48));
        assert_eq!(history, expected, "byte {split}");
        assert!(stream.take_card().render(48).is_empty());
    }
    palette::plain(&expected.join("\n"))
}

#[test]
fn mixed_updates_keep_the_first_slot_and_surrounding_unicode() {
    let source = concat!(
        "Before 🌍\r\n~~~tny-ui\r\n",
        "{\"id\":\"a\",\"progress\":22}\r\n",
        "{\"id\":\"b\",\"choices\":[[\"选项\",\"Yes\"]]}\r\n",
        "{\"id\":\"c\",\"text\":\"Read only\"}\r\n~~~\r\n",
        "In between 🐾\n~~~tny-ui\n",
        "{\"id\":\"a\",\"checks\":[[\"First\",false]]}\n",
        "{\"id\":\"b\",\"progress\":99}\n",
        "{\"id\":\"d\",\"choices\":[[\"Last\",\"End\"]]}\n~~~\n",
        "After **done**\n",
    );
    let text = every_split(source);
    let order = [
        "Before 🌍",
        "First",
        "99%",
        "Read only",
        "In between 🐾",
        "Last",
        "After",
    ];
    let offsets = order.map(|s| text.find(s).unwrap());
    assert!(offsets.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(!text.contains("22%") && !text.contains("选项"));
}

#[test]
fn progress_is_never_silently_clamped_or_used_to_replace_a_choice() {
    let invalid = json!({"id":"run","progress":125});
    assert!(Document::parse(json!({"cards":[invalid]})).is_err());
    let text = every_split(&format!("Before\n~~~tny-ui\n{invalid}\n~~~\nAfter"));
    assert!(text.contains("Before") && text.contains("After"));
    assert!(text.contains("125") && !text.contains("100%"), "{text}");

    let first = "~~~tny-ui\n{\"id\":\"run\",\"choices\":[[\"Details\",\"Explain\"]]}\n";
    let text = every_split(&format!("{first}{invalid}\n~~~\nStill here"));
    assert!(text.contains("Details") && text.contains("Still here"));
    let mut stream = Stream::default();
    stream.push(first);
    stream.frame(48);
    assert_eq!(
        stream.card.action(Action::Toggle).as_deref(),
        Some("Explain")
    );
    stream.push(&format!("{invalid}\n~~~\nStill here"));
    stream.finish(None, 48);
    assert_eq!(stream.card.answers()[0]["choice"][1], "Explain");
    assert!(
        stream
            .card
            .take_change()
            .notice
            .unwrap()
            .contains("ignored")
    );
}

#[test]
fn one_visible_copy_survives_a_live_revision_paging_and_archive() {
    let mut stream = Stream::default();
    stream.push("Title\n~~~tny-ui\n{\"id\":\"a\",\"text\":\"Before\"}\n~~~\nBetween\n");
    let (done, live) = stream.frame(42);
    assert_eq!(done, ["Title"]);
    assert_eq!(live.join("").matches("Before").count(), 1);
    assert!(stream.card.render(42).is_empty());

    stream.push("~~~tny-ui\n{\"id\":\"a\",\"checks\":[[\"Choose\",false]]}\n~~~\n");
    stream.push("One\nTwo\nThree\nFour\nFive\nSix\nPartial");
    let (done, live) = stream.frame(42);
    assert!(done.is_empty());
    assert_eq!(live, ["Partial"]);
    let first = stream.card.chat(42, 5, 2);
    assert_eq!(&first.rows[5..], ["Five", "Six"]);
    assert!(first.rows[first.hits[0].row].contains("Choose"));
    assert!(stream.card.page(&first.hits, true));
    let page = stream.card.chat(42, 5, 2);
    assert!(page.rows.iter().any(|row| row == "Three"));
    let history = stream.take_card().render(42);
    assert!(history[1].contains("Choose"));
    assert_eq!(
        &history[3..],
        ["Between", "One", "Two", "Three", "Four", "Five", "Six"]
    );
    stream.push(" line\n");
    assert_eq!(stream.finish(None, 42), ["Partial line"]);
    assert!(stream.card.render(42).is_empty());
}

#[test]
fn invalid_first_card_is_text_even_if_a_control_was_previewed() {
    let source =
        "~~~tny-ui\n{\"id\":\"a\",\"checks\":[[\"Pick\",false]],\"progress\":125}\n~~~\nAfter";
    let text = every_split(source);
    assert!(!text.contains("☐ Pick"));
    assert!(text.contains("125") && text.contains("After"));
}
