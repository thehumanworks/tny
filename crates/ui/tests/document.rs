use tny_ui::document::{Kind, MAX_SOURCE, Node, fences, parse, registry, safe_text, snippet};

#[test]
fn series_require_finite_data_and_unambiguous_ids() {
    for attrs in [
        "values=\"NaN\"",
        "values=\"1e400\"",
        "values=\"1,2\" ids=\"one\"",
        "values=\"1,2\" ids=\"a,a\"",
        "values=\"1,2\" mode=\"bars\"",
        "values=\"1\" ref=\"local\"",
        "ref=\"/tmp/file\"",
        "values=\"1\" id=\"pick\"",
    ] {
        let source = format!(r#"<form id="f"><series label="Latency" unit="ms" {attrs}/></form>"#);
        assert!(snippet(&source).is_err(), "{source}");
    }
}

#[test]
fn explicit_form_and_ordered_prose() {
    let source = COVER;
    let doc = parse(source).unwrap();
    assert_eq!(doc.version(), 1);
    assert_eq!(doc.form_id(), "cover");
    let kinds: Vec<_> = doc.nodes().iter().map(|n| n.kind).collect();
    assert_eq!(
        kinds,
        [Kind::Markdown, Kind::Image, Kind::Form, Kind::Markdown]
    );
    assert_eq!(doc.nodes()[2].children[0].attr("required"), Some("true"));
    let broken = source.replace("alt=", "unknown=");
    assert_eq!(parse(&broken).unwrap_err().code, "T106");
}

#[test]
fn progress_range_is_shared_with_live_cards() {
    use tny_ui::document::valid_progress;

    for value in [0.0, 50.5, 100.0] {
        assert!(valid_progress(value));
    }
    for value in [
        -1.0,
        100.001,
        125.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        assert!(!valid_progress(value));
    }
}

const SUBMIT: &str = include_str!("../examples/documents/submit.tny.md");
const COVER: &str = include_str!("../examples/documents/cover.tny.md");
const PRINT: &str = include_str!("../examples/documents/print.tny.md");
const BUILD: &str = include_str!("../examples/documents/build.tny.md");

fn flatten(nodes: &[Node]) -> Vec<&Node> {
    nodes
        .iter()
        .flat_map(|n| std::iter::once(n).chain(flatten(&n.children)))
        .collect()
}

#[test]
fn examples_cover_the_entire_serialized_vocabulary() {
    let registry = registry();
    let mut covered = std::collections::BTreeSet::new();
    for (source, form, file) in [
        (SUBMIT, "reply", "submit.tny.md"),
        (COVER, "cover", "cover.tny.md"),
        (PRINT, "proof", "print.tny.md"),
        (BUILD, "retry", "build.tny.md"),
        (
            include_str!("../examples/documents/series.tny.md"),
            "reply",
            "series.tny.md",
        ),
    ] {
        let doc = parse(source).unwrap();
        assert_eq!(doc, parse(&source.replace('\n', "\r\n")).unwrap());
        let json = serde_json::to_value(&doc).unwrap();
        assert_eq!(json["formId"], form);
        assert_eq!(json["version"], 1);
        assert!(json["nodes"].is_array());
        let mut in_file = Vec::new();
        for node in flatten(doc.nodes()) {
            let tag = node.kind.as_str();
            let json = serde_json::to_value(node).unwrap();
            assert_eq!(json["kind"], tag);
            assert!(json["attrs"].is_object());
            assert!(json["text"].is_string());
            assert!(json["children"].is_array());
            if node.kind != Kind::Markdown {
                assert!(registry[tag].is_object());
                for key in node.attrs.keys() {
                    assert!(
                        registry[tag]["attributes"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|a| a == key)
                    );
                }
                covered.insert(tag);
                in_file.push(tag);
            }
        }
        for (tag, description) in registry.as_object().unwrap() {
            if description["example"] == file {
                assert!(in_file.contains(&tag.as_str()), "{tag} should be in {file}");
            }
        }
    }
    assert_eq!(covered.len(), 17);
    assert_eq!(covered.len(), registry.as_object().unwrap().len());
}

#[test]
fn version_is_explicit_except_for_isolated_text() {
    let sample = "<button action=\"submit\">OK</button>";
    let doc = snippet(sample).unwrap();
    assert_eq!(doc, parse(&format!("---\ntny: 1\n---\n{sample}")).unwrap());
    assert_eq!(parse(sample).unwrap_err().code, "T100");
    for bad in ["tny: 2", "tny: 10", "tny: 0", "other: 1"] {
        assert_eq!(
            snippet(&COVER.replace("tny: 1", bad)).unwrap_err().code,
            "T100"
        );
    }
    assert!(parse("---\ntny: 1\n---").is_err());
}

#[test]
fn markdown_and_code_are_preserved_verbatim() {
    let code = concat!(
        "# Title\n\nAn **example** with 2 < 3, <https://example.org> and <a@example.org>.\n",
        "``<button action=\"submit\">fake`</button>``\n",
        "`line 1\n<button action=\"submit\">ignore me</button>`\n",
        "````example\n```tny-md\n<button action=\"submit\">example</button>\n```\n`````\n",
        "~~~\n<script>hi</script>\n~~~\n",
        "\\<divider />\n\n    `<button action=\"submit\">code</button>`\n\n",
    );
    let source = format!("{code}<button action=\"submit\">Real</button>\n\n_after_\n");
    let doc = snippet(&source).unwrap();
    assert_eq!(doc.nodes().len(), 3);
    assert_eq!(doc.nodes()[0].text, code);
    assert_eq!(doc.nodes()[1].text, "Real");
    assert_eq!(doc.nodes()[2].text, "\n\n_after_\n");
    let nested = format!("<form id=\"x\">\n{code}</form>");
    let doc = snippet(&nested).unwrap();
    assert_eq!(doc.nodes()[0].children.len(), 1);
    assert_eq!(doc.nodes()[0].children[0].kind, Kind::Markdown);
    let quoted = r#"<form id="x">
<input id="t" label="Test" value="`"/>
`<button action="submit">Example</button>`
</form>"#;
    let doc = snippet(quoted).unwrap();
    assert!(!flatten(doc.nodes()).iter().any(|n| n.kind == Kind::Button));
    let open = "```example\n<button action=\"submit\">Never</button>";
    assert_eq!(snippet(open).unwrap().nodes()[0].text, open);
}

#[test]
fn closes_only_top_level_marked_blocks_and_preserves_occurrences() {
    let fake = format!("````examples\n```tny-md\n{SUBMIT}```\n````\n");
    let nested = format!("> ~~~tny-md\n> {SUBMIT}~~~\n");
    let mut list = "- ```tny-md\n".to_owned();
    for line in SUBMIT.lines() {
        list.push_str(&format!("  {line}\n"));
    }
    list.push_str("  ```\n");
    let first = format!("  ~~~~ tny-md\n{SUBMIT} ~~~~~   \n");
    let second = format!("```tny-md\n{SUBMIT}```").replace('\n', "\r\n");
    let source = format!("🙂\n{fake}\n{list}\nBreak\n\n{first}Between\n{second}");
    let blocks = fences(&source);
    assert_eq!(blocks.len(), 2);
    assert_eq!(&source[blocks[0].range.clone()], first);
    assert_eq!(&source[blocks[1].range.clone()], second);
    assert_eq!(blocks[0].source, SUBMIT);
    assert_eq!(parse(&blocks[1].source), parse(SUBMIT));
    for invalid in [
        fake,
        nested,
        list,
        format!("```tny-md\n{SUBMIT}~~~\n"),
        format!("````tny-md\n{SUBMIT}```\n"),
        format!("```tny-md\n{SUBMIT}``` extra"),
        format!("```tny-md guard\n{SUBMIT}```\n"),
        format!("```tny&#45;md\n{SUBMIT}```\n"),
        format!("```tny-md\n{SUBMIT}    ```"),
        format!("```tny-md\n{}\n```", "x".repeat(MAX_SOURCE)),
    ] {
        assert!(fences(&invalid).is_empty(), "{invalid}");
    }
}

#[test]
fn every_byte_split_requires_a_whole_response_before_opening() {
    let doc = PRINT.replace("Matte", "Matte 🎨");
    let source = format!("Before\n```tny-md\n{doc}```\nAfter");
    let expected = fences(&source);
    assert_eq!(expected.len(), 1);
    let closing = expected[0].range.end - 1;
    for split in 0..=source.len() {
        let (first, second) = source.as_bytes().split_at(split);
        if split < closing {
            assert!(
                fences(&String::from_utf8_lossy(first)).is_empty(),
                "{split}"
            );
        }
        let bytes = [first, second].concat();
        let complete = fences(std::str::from_utf8(&bytes).unwrap());
        assert_eq!(complete, expected);
        assert_eq!(parse(&complete[0].source), parse(&doc));
    }
    let action = r#"<button action="submit">Review</button>"#;
    for i in 0..action.len() {
        if let Ok(doc) = snippet(&action[..i]) {
            assert!(doc.nodes().iter().all(|n| n.kind == Kind::Markdown));
        }
    }
    let changed = source.replace("tny: 1", "tny: 99");
    assert!(parse(&fences(&changed)[0].source).is_err());
}

#[test]
fn reject_invalid_structure_attributes_authority_and_identity() {
    for (code, source) in [
        ("T101", "<box><row></box></row>"),
        ("T101", "<stack>"),
        ("T101", "<divider></divider>"),
        ("T101", "<text />"),
        ("T101", "<script>run()</script>"),
        ("T101", "<raw/>"),
        ("T102", r#"<image ref="lake"/>"#),
        ("T102", r#"<image ref="lake" alt=" "/>"#),
        ("T103", r#"<form id="1x"></form>"#),
        ("T103", r#"<form id="naïve"></form>"#),
        ("T104", r#"<form id="x"><check id="x">X</check></form>"#),
        (
            "T104",
            r#"<form id="x"><check id="submit">X</check><button action="submit">Go</button></form>"#,
        ),
        (
            "T104",
            r#"<button action="submit">Go</button><button action="submit">Go</button>"#,
        ),
        (
            "T104",
            r#"<button action="reset" action="submit">X</button>"#,
        ),
        ("T105", r#"<image ref="../file" alt="file"/>"#),
        ("T105", r#"<image ref="https://example.org" alt="photo"/>"#),
        (
            "T106",
            r#"<button action="submit" onclick="run()">X</button>"#,
        ),
        ("T106", r#"<button action='submit'>X</button>"#),
        ("T106", r#"<button action="submit"id="send">X</button>"#),
        (
            "T106",
            r#"<form id="f"><check id="x" checked="true">X</check></form>"#,
        ),
        ("T107", r#"<stack gap="3"></stack>"#),
        ("T108", r#"<button action="open">X</button>"#),
        ("T108", r#"<text tone="bright">X</text>"#),
        ("T112", r#"<button action="submit"><text>X</text></button>"#),
        ("T112", "<text>\nHi</text>"),
        (
            "T113",
            r#"<form id="x"><choice id="a" label="A"></choice></form>"#,
        ),
        ("T114", r#"<option value="x">X</option>"#),
        ("T114", r#"<check id="c">X</check>"#),
        ("T114", r#"<form id="x"></form><form id="y"></form>"#),
        (
            "T114",
            r#"<button action="submit">X</button><form id="f"></form>"#,
        ),
        (
            "T114",
            r#"<form id="f"><when for="x"><row><button action="reset">X</button></row></when></form>"#,
        ),
        (
            "T114",
            r#"<form id="f"><when for="x"><check id="x">X</check></when></form>"#,
        ),
        ("T115", r#"<form id="f"><output for="x"/></form>"#),
        (
            "T115",
            r#"<form id="f"><when for="x">Note</when><input id="x" label="X"/></form>"#,
        ),
    ] {
        let d = snippet(source).expect_err(source);
        assert_eq!(d.code, code, "{source} {d}");
        assert!(d.line >= 1 && d.column >= 1 && safe_text(&d.to_string()));
    }
}

#[test]
fn choices_and_forward_bindings() {
    let none = PRINT.replace("label=\"Finish\" value=\"matte\"", "label=\"Finish\"");
    let doc = parse(&none).unwrap();
    let choice = &doc.nodes()[1].children[0];
    assert_eq!(choice.kind, Kind::Choice);
    assert!(choice.attr("value").is_none());
    assert_eq!(
        parse(&PRINT.replace("gloss", "matte")).unwrap_err().code,
        "T113"
    );
    assert_eq!(
        parse(&PRINT.replacen("matte", "wrong", 1))
            .unwrap_err()
            .code,
        "T113"
    );
    let forward = r#"<form id="f"><when for="yes"><output for="x"/></when><check id="yes" checked>Yes</check><input id="x" label="X"/></form>"#;
    let doc = snippet(forward).unwrap();
    assert_eq!(doc.nodes()[0].children[1].attr("checked"), Some("true"));
}

#[test]
fn number_and_resource_bounds() {
    for number in ["-1", "101", "125", "3.2", "+2", "1e1", "2147483648", "NaN"] {
        assert_eq!(
            parse(&BUILD.replace("75", number)).unwrap_err().code,
            "T107"
        );
    }
    for (min, max, value) in [
        (0, 0, 0),
        (2, 1, 1),
        (-1, 1, 2),
        (1, 9, -1),
        (0, 2147483648_i64, 1),
    ] {
        let source = format!(
            r#"<form id="f"><slider id="v" label="x" min="{min}" max="{max}" value="{value}" /></form>"#
        );
        assert_eq!(snippet(&source).unwrap_err().code, "T107");
    }
    for source in [
        "é".repeat(MAX_SOURCE / 2),
        "<divider/>".repeat(256),
        format!("{}{}", "<box>".repeat(12), "</box>".repeat(12)),
        format!("<text>{}</text>", "é".repeat(256)),
        COVER.replace("Sunset over a lake", &"é".repeat(256)),
        COVER.replace("Last light", &"é".repeat(512)),
        COVER.replace("id=\"cover\"", &format!("id=\"{}\"", "a".repeat(48))),
    ] {
        snippet(&source).unwrap();
    }
    for source in [
        format!("{}a", "é".repeat(MAX_SOURCE / 2)),
        "<divider/>".repeat(257),
        format!("{}{}", "<box>".repeat(13), "</box>".repeat(13)),
        format!("<text>{}!</text>", "é".repeat(256)),
        COVER.replace("Sunset over a lake", &"é".repeat(257)),
        COVER.replace("Last light", &"é".repeat(513)),
        COVER.replace("id=\"cover\"", &format!("id=\"{}\"", "a".repeat(49))),
    ] {
        assert!(snippet(&source).is_err());
    }
}

#[test]
fn terminal_safety_and_unicode_diagnostic_positions() {
    for c in (0..=31)
        .chain(127..=159)
        .chain(0x2028..=0x202e)
        .chain(0x2066..=0x2069)
        .filter_map(char::from_u32)
    {
        assert!(!safe_text(&c.to_string()));
        for source in [
            format!("<text>a{c}b</text>"),
            COVER.replace("Sunset", &format!("a{c}b")),
            COVER.replace("Last", &format!("a{c}b")),
        ] {
            let err = snippet(&source).unwrap_err();
            assert!(safe_text(&err.to_string()));
            assert!(!err.message.contains(c));
        }
    }
    let d = parse("---\ntny: 1\n---\n🙂é <button bad=\"x\">X</button>").unwrap_err();
    assert_eq!((d.line, d.column), (4, 12));
    assert_eq!(serde_json::to_value(d).unwrap()["code"], "T106");
    assert_eq!(snippet("Hello\n`a\x1b]52;x\x07`").unwrap_err().code, "T110");
}

#[test]
fn indentation_keeps_required_controls_and_shields_code() {
    let missing = r##"<form id="r">
  <box title="Details">

    <input id="name" label="Name" required />

  </box>
  <button action="submit">Send</button>
</form>"##;
    let data = snippet(missing).unwrap();
    assert_eq!(data.nodes()[0].children[0].children[0].kind, Kind::Input);
    let session = tny_ui::ui::Session::new(data, "probe", 1);
    assert!(session.validate(&serde_json::json!({})).is_err());

    for depth in [2, 4, 9] {
        for unit in ["  ", "\t", " \t"] {
            let indent = unit.repeat(depth);
            for separator in ["\n\n", "\n# Heading\n"] {
                let example = format!(
                    "{indent}``<button action=\"cancel\">Sample</button>``\n\
                     {indent}~~~~example\n\
                     {indent}```tny-md\n\
                     {indent}<button action=\"reset\">Not a button</button>\n\
                     {indent}```\n\
                     {indent}~~~~~\n"
                );
                let source = format!(
                    "<form id=\"r\">{}{separator}\
                     {indent}<input id=\"name\" label=\"Name `\" required/>\n\
                     {example}{indent}<button action=\"submit\">Submit</button>\n{}</form>",
                    "<box>".repeat(depth - 1),
                    "</box>".repeat(depth - 1)
                );
                let doc = snippet(&source).unwrap_or_else(|d| panic!("{d}\n{source}"));
                let nodes = flatten(doc.nodes());
                assert_eq!(
                    nodes.iter().filter(|n| n.kind == Kind::Button).count(),
                    1,
                    "{source}"
                );
                assert!(
                    nodes
                        .iter()
                        .any(|n| n.kind == Kind::Input && n.attr("required") == Some("true")),
                    "{source}"
                );
                assert!(
                    nodes
                        .iter()
                        .any(|n| n.kind == Kind::Markdown && n.text.contains(&example)),
                    "{source}"
                );
            }
        }
    }
}

#[test]
fn indentation_at_the_document_root_requires_an_explicit_choice() {
    for prefix in ["    ", "\t", " \t"] {
        let source = format!("# Example\n{prefix}<button action=\"submit\">Go</button>");
        let diagnostic = snippet(&source).unwrap_err();
        assert_eq!(diagnostic.code, "T109");
        assert_eq!(diagnostic.line, 2);
        let code = format!(
            "{prefix}```html\n{prefix}<button action=\"submit\">Sample</button>\n{prefix}```\n"
        );
        assert_eq!(snippet(&code).unwrap().nodes()[0].text, code);
        let span = format!("{prefix}`<button action=\"submit\">Sample</button>`\n");
        assert_eq!(snippet(&span).unwrap().nodes()[0].text, span);
    }
}

#[test]
fn conflicting_markdown_boundaries_do_not_swallow_a_field() {
    let source = r#"<form id="r">
    ~~~example
    Sample
~~~
<input id="name" label="Name" required />
    ~~~example
    Another sample
~~~
<button action="submit">Send</button>
</form>"#;
    if let Ok(doc) = snippet(source) {
        assert!(
            flatten(doc.nodes())
                .iter()
                .any(|node| node.kind == Kind::Input)
        );
    }
    let quoted = "<box>\n>     `<button action=\"submit\">Example</button>`\n</box>";
    let doc = snippet(quoted).unwrap();
    assert_eq!(doc.nodes()[0].children[0].kind, Kind::Markdown);
}

#[test]
fn list_item_fences_never_swallow_the_following_controls() {
    const OPEN: &str = "<form id=\"r\">\n";
    const NAME: &str = "<input id=\"name\" label=\"Name\" required />\n";
    const SEND: &str = "<button action=\"submit\">Send</button>\n</form>";
    for marker in ["- ", "1. "] {
        let indent = " ".repeat(marker.len());
        let example = format!("{marker}```sh\n{indent}cargo test\n{indent}```\n");
        let second = example.replace("test", "doc");
        for source in [
            format!("{OPEN}{example}{NAME}{second}{SEND}"),
            format!("{example}{OPEN}{NAME}{SEND}"),
        ] {
            let doc = snippet(&source).unwrap_or_else(|error| panic!("{error}\n{source}"));
            let nodes = flatten(doc.nodes());
            assert!(
                nodes.iter().any(|n| n.kind == Kind::Input
                    && n.attr("id") == Some("name")
                    && n.attr("required") == Some("true")),
                "{source}"
            );
            assert!(
                nodes
                    .iter()
                    .any(|n| n.kind == Kind::Button && n.text == "Send")
            );
            assert!(
                nodes
                    .iter()
                    .any(|n| n.kind == Kind::Markdown && n.text.contains(&example))
            );
            let session = tny_ui::ui::Session::new(doc, "list", 1);
            assert!(session.validate(&serde_json::json!({})).is_err());
            assert!(
                session
                    .validate(&serde_json::json!({"name": "Ada"}))
                    .is_ok()
            );
        }
    }
}

#[test]
fn outdenting_past_an_unclosed_list_fence_is_ambiguous() {
    // CommonMark ends the list item here. Without the list container the
    // same fence covers the whole form. Require an explicit closing fence.
    let source =
        "- ```sh\n  cargo test\n<form id=\"r\"><button action=\"submit\">Send</button></form>";
    let error = snippet(source).unwrap_err();
    assert_eq!((error.code.as_str(), error.line), ("T109", 3));
}

#[test]
fn indented_list_fence_boundaries_preserve_fields_or_fail_closed() {
    for indent in ["    ", "\t", " \t", "        ", "\t \t"] {
        for before in ["", "    Details\n", "    <box>\n"] {
            for prefix in ["", "> ", ">> ", "- ", "1. > ", "> * ", "> 9) > "] {
                for marker in ["- ", "* ", "+\t", "1. ", "9) ", "42.\t"] {
                    for run in ["```", "~~~~"] {
                        let end = if before.contains("<box>") {
                            "</box>\n"
                        } else {
                            ""
                        };
                        let continuation = format!("{indent}{prefix}{}", " ".repeat(marker.len()));
                        let sample = format!(
                            "{indent}{prefix}{marker}{run}sh\n{continuation}cargo test\n{continuation}{run}\n"
                        );
                        let name =
                            format!("{indent}<input id=\"name\" label=\"Name\" required />\n");
                        let second = sample.replace("test", "doc");
                        let source = format!(
                            "<form id=\"r\">\n\n{before}{sample}{name}{second}{end}{indent}<button action=\"submit\">Send</button>\n</form>"
                        );
                        match snippet(&source) {
                            Err(e) => assert_eq!(e.code, "T109", "{e}\n{source}"),
                            Ok(doc) => {
                                let session = tny_ui::ui::Session::new(doc, "list", 1);
                                assert!(
                                    session.validate(&serde_json::json!({})).is_err(),
                                    "{source}"
                                );
                                assert!(
                                    session
                                        .validate(&serde_json::json!({"name": "Ada"}))
                                        .is_ok(),
                                    "{source}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn indented_fences_keep_literal_list_markers_and_tags_inert() {
    for indent in ["    ", "\t", "\t \t"] {
        for prefix in ["- ", "* ", "1. ", "9) ", "> - ", "1. > + ", "> ", ">> "] {
            for run in ["```", "~~~~"] {
                let code = format!(
                    "{indent}{run}example\n{indent}{prefix}{run}\n{indent}<button action=\"cancel\">Sample</button>\n{indent}{run}\n"
                );
                let source = format!(
                    "<box>\n\n{code}{indent}<button action=\"submit\">Real</button>\n</box>"
                );
                let doc = snippet(&source).unwrap_or_else(|d| panic!("{d}\n{source}"));
                let children = &doc.nodes()[0].children;
                assert_eq!(children.len(), 2, "{source}");
                assert_eq!(children[0].kind, Kind::Markdown);
                assert!(children[0].text.contains(&code));
                assert_eq!(children[1].text, "Real");
            }
        }
    }
}

#[test]
fn nested_closing_markers_respect_relative_indentation() {
    // Every base ends at a four-column tab stop. Test each side of
    // CommonMark's three-column limit, including equivalent tab spellings.
    for base in ["    ", "\t", " \t", "        ", "\t \t"] {
        for run in ["```", "~~~", "````", "~~~~"] {
            for (extra, can_close) in [
                ("", true),
                (" ", true),
                ("  ", true),
                ("   ", true),
                ("    ", false),
                ("\t", false),
                (" \t", false),
                ("     ", false),
                ("\t  ", false),
                ("\t\t", false),
            ] {
                let example = if can_close {
                    format!(
                        "{base}{run}md\n{base}<button action=\"cancel\">Sample</button>\n{base}{extra}{run}  \n"
                    )
                } else {
                    format!(
                        "{base}{run}md\n{base}1. Run\n{base}{extra}{run}sh\n{base}{extra}cargo test\n{base}{extra}{run}\n{base}{run}\n"
                    )
                };
                let source = format!(
                    "<form id=\"r\">\n\n{example}{base}<input id=\"name\" label=\"Name\" required />\n{base}{run}sh\n{base}cargo doc\n{base}{run}\n{base}<button action=\"submit\">Send</button>\n</form>"
                );
                if !can_close {
                    let error = snippet(&source).unwrap_err();
                    assert_eq!(error.code, "T109", "{source}");
                    continue;
                }
                let doc = snippet(&source).unwrap_or_else(|d| panic!("{d}\n{source}"));
                let session = tny_ui::ui::Session::new(doc, "indent", 1);
                assert!(
                    session.validate(&serde_json::json!({})).is_err(),
                    "{source}"
                );
                assert!(
                    session.validate(&serde_json::json!({"name":"Ada"})).is_ok(),
                    "{source}"
                );
                assert_eq!(
                    flatten(session.document().nodes())
                        .iter()
                        .filter(|n| n.kind == Kind::Button)
                        .count(),
                    1
                );
            }
        }
    }
}
