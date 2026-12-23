#![cfg(feature = "terminal")]

use tny_ui::{Stream, palette};

#[test]
fn complete_top_level_marked_reply_only_at_all_splits() {
    let form = "~~~tny-md\n---\ntny: 1\n---\n<button action=\"submit\">Review now</button>\n~~~\n";
    let source = format!("Before\n{form}Between\n{form}After");
    for split in 0..=source.len() {
        let mut stream = Stream::default();
        stream.push(&source[..split]);
        let (mut rows, live) = stream.marked_frame(60);
        assert!(!rows.iter().chain(&live).any(|row| row.contains("<button")));
        stream.push(&source[split..]);
        let (end, documents) = stream.finish_marked(Some(&source), 60);
        rows.extend(end);
        assert_eq!(documents.len(), 2);
        assert_eq!(documents[0], documents[1]);
        let text = palette::plain(&rows.join("\n"));
        assert_eq!(text.matches("Review now").count(), 2, "split {split}");
        assert!(!text.contains("tny-md"));
        let order = ["Before", "Review now", "Between", "Review now", "After"];
        let mut rest = text.as_str();
        for label in order {
            rest = rest.split_once(label).unwrap().1;
        }
    }
    for inert in [
        format!("~~~~markdown\n{form}~~~~"),
        form.replace("tny: 1", "tny: 9"),
        form.trim_end_matches("~~~\n").to_owned(),
    ] {
        let mut stream = Stream::default();
        stream.push(&inert);
        stream.marked_frame(48);
        assert!(stream.finish_marked(Some(&inert), 48).1.is_empty());
    }
    let mut interrupted = Stream::default();
    interrupted.push(form);
    interrupted.marked_frame(40);
    assert!(interrupted.finish_marked(None, 40).1.is_empty());
}
