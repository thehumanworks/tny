use super::*;
use tny_ui::cells;

#[test]
fn alignment_preserves_both_inputs() {
    // Exhaust all short logs with duplicates, insertions and blank lines.
    let logs: Vec<Vec<String>> = (1..64usize)
        .map(|mut bits| {
            let mut log = vec![];
            while bits > 1 {
                log.push(if bits & 1 == 0 {
                    String::new()
                } else {
                    "test".to_owned()
                });
                bits >>= 1;
            }
            log
        })
        .collect();
    for a in &logs {
        for b in &logs {
            let pairs = align(a, b);
            for (side, input) in [a, b].iter().enumerate() {
                assert!(
                    pairs
                        .iter()
                        .filter_map(|pair| pair[side].as_ref())
                        .eq(input.iter())
                );
            }
        }
    }
}

#[test]
fn insertion_does_not_turn_unchanged_tests_into_edits() {
    let mut first = vec!["running 120 tests".to_string()];
    first.extend((0..120).map(|i| format!("test module_{i} ... ok")));
    let mut second = first.clone();
    second.splice(1..1, (0..80).map(|i| format!("build: fetch object {i}")));
    first.push("cache reads 17".into());
    second.push("cache reads 23".into());
    let pairs = align(&first, &second);
    assert_eq!(pairs.iter().filter(|[a, b]| a != b).count(), 81);
    assert!(pairs[1..81].iter().all(|[a, b]| a.is_none() && b.is_some()));
}

#[test]
fn long_insertions_before_repeated_lines_keep_the_last_replacement_aligned() {
    for duplicates in [false, true] {
        let tests: Vec<String> = (0..300)
            .map(|i| {
                if duplicates && i % 8 != 0 {
                    "ok".into()
                } else {
                    format!("test {i}")
                }
            })
            .collect();
        for size in [1, 8, 30, 31, 32, 33, 64, 80, 256, 1024] {
            for position in [0, 10, 112, 240, 299] {
                let mut first = tests.clone();
                let mut second = tests.clone();
                second.splice(position..position, (0..size).map(|i| format!("build {i}")));
                first.push("cache: 17".into());
                second.push("cache: 23".into());
                for (a, b) in [(&first, &second), (&second, &first)] {
                    let changed = align(a, b).into_iter().filter(|[x, y]| x != y).count();
                    assert_eq!(changed, size + 1, "{duplicates} {size} {position}");
                }
            }
        }
    }
}

#[test]
fn highlight_separate_values_without_the_labels_between_them() {
    let mut runs = Runs::default();
    runs.record(
        "check".into(),
        "exit: 1",
        "122 passed · 2 failed · 1.25s",
        false,
    );
    runs.record(
        "check".into(),
        "exit: 0",
        "124 passed · 0 failed · 1.28s",
        true,
    );
    let frame = runs.open().unwrap().rows(99, 22).join("\n");
    for value in ["122", "124", "2", "0", "1.25s", "1.28s"] {
        assert!(
            frame.contains(&format!("\x1b[7m{value}{}", tny_ui::CLEAR)),
            "{frame:?}"
        );
    }
}

#[test]
fn jump_targets_the_changed_grapheme_inside_a_wrapped_line() {
    let mut runs = Runs::default();
    for value in ["old", "new"] {
        let text = format!("{} {value}", "界".repeat(500));
        runs.record("check".into(), "exit: 0", &text, true);
    }
    let mut table = runs.open().unwrap();
    for width in [99, 37, 83] {
        let rows = table.rows(width, 16);
        assert!(rows.iter().any(|row| row.contains("new")), "{rows:?}");
    }
}

#[test]
fn bounded_previews_keep_diagnostics_and_label_omissions() {
    for filler in ["界".repeat(100_000), "line\n".repeat(9000)] {
        let mut runs = Runs::default();
        for value in ["17", "23"] {
            let log = format!("start\n{filler}\nresult {value}");
            runs.record("check".into(), "exit: 0", &log, true);
        }
        let mut table = runs.open().unwrap();
        assert!(table.partial && table.pairs.len() <= 8193);
        let frame = table.rows(37, 16).join("\n");
        assert!(frame.contains("partial") && frame.contains("result "));
        assert_eq!(table.changes.len(), 1);
    }
}

#[test]
fn compact_heading_tracks_silent_exit_codes_across_flips_and_runs() {
    for (a, latest) in [(0, "A✓0 B!1"), (1, "A!1 B!2")] {
        let mut runs = Runs::default();
        for code in [a, 3, a + 1] {
            runs.record("check".into(), &format!("exit: {code}"), "", code == 0);
        }
        let mut table = runs.open().unwrap();
        // A 24-column terminal leaves 23 cells for Light Table.
        assert!(table.rows(23, 10)[0].contains(latest));
        for side in [" A ", " B "] {
            table.navigate(&Key::Text(" ".into()));
            let rows = table.rows(23, 10);
            assert!(rows[0].contains(latest), "{rows:?}");
            assert!(rows[1].contains(side));
            assert!(rows[2..9].iter().all(String::is_empty));
        }
        table.navigate(&Key::Left);
        assert!(table.rows(23, 10)[0].contains("B!3"));
        table.navigate(&Key::Right);
        assert!(table.rows(23, 10)[0].contains(latest));
    }
}

#[test]
fn compact_heading_only_adds_outcomes_when_the_status_row_is_absent() {
    let mut runs = Runs::default();
    for ok in [true, false] {
        runs.record("check 界".into(), "exit: 0", "same", ok);
    }
    let mut table = runs.open().unwrap();
    for width in [11, 23, 31, 32, 83] {
        for height in [3, 5, 6, 10] {
            let rows = table.rows(width, height);
            assert_eq!(rows.len(), height);
            assert!(rows.iter().all(|row| cells(row) <= width));
            let compact = width < 32 || height < 6;
            assert_eq!(rows[0].contains("A✓0 B!0"), compact, "{rows:?}");
            assert_eq!(
                rows[1].matches("exit: 0").count(),
                if compact { 0 } else { 2 }
            );
            let body = rows.iter().find(|row| row.contains("same")).unwrap();
            assert_eq!(
                body.matches("same").count(),
                if width == 83 { 2 } else { 1 }
            );
        }
    }
}

#[test]
fn compact_heading_keeps_partial_alongside_exit_changes() {
    let mut runs = Runs::default();
    let long = "x\n".repeat(9000);
    for (code, ok) in [(1, false), (1, true), (127, false), (2, false)] {
        runs.record("check".into(), &format!("exit: {code}"), &long, ok);
    }
    let mut table = runs.open().unwrap();
    for (width, cue) in [(11, "1→2"), (23, "A!1 B!2"), (31, "A!1 B!2")] {
        let rows = table.rows(width, 10);
        assert!(cells(&rows[0]) <= width);
        assert!(
            rows[0].contains("partial") && rows[0].contains(cue),
            "{rows:?}"
        );
    }
    table.navigate(&Key::Left);
    assert!(table.rows(11, 3)[0].contains("partial Δrc"));
    assert!(table.rows(23, 10)[0].contains("A!1 B!127"));
    table.navigate(&Key::Left);
    assert!(table.rows(11, 3)[0].contains("partial !→✓"));
}

#[test]
fn compact_heading_keeps_hidden_differences_when_flipping() {
    let mut runs = Runs::default();
    for middle in ["a", "b"] {
        let log = format!("{}{middle}\n{}", "x\n".repeat(4499), "x\n".repeat(4500));
        runs.record("check 界".into(), "exit: 0", &log, true);
    }
    let mut table = runs.open().unwrap();
    assert!(table.changes.is_empty());
    // A 24-column terminal reserves its last cell, leaving 23 for the table.
    for width in [11, 20, 21, 23, 24, 25, 26, 31, 32, 33, 56] {
        for height in [3, 5, 6, 9, 10] {
            for _ in 0..2 {
                let rows = table.rows(width, height);
                assert_eq!(rows.len(), height);
                assert!(rows.iter().all(|row| cells(row) <= width));
                assert!(rows[0].contains("partial"), "{width}x{height}: {rows:?}");
                if width >= 32 && height >= 10 {
                    assert!(rows[2].contains("Hidden difference"));
                    assert!(!rows[0].contains("hidden"));
                } else {
                    let marker = if width < 21 { "≠" } else { "hidden diff" };
                    assert!(rows[0].contains(marker), "{width}x{height}: {rows:?}");
                }
                table.navigate(&Key::Text(" ".into()));
            }
        }
    }
}

#[test]
fn compact_heading_distinguishes_partial_from_hidden() {
    let long = "x\n".repeat(9000);
    for (a, b, partial, hidden) in [
        (long.as_str(), long.as_str(), true, false),
        ("same", "same", false, false),
        ("old", "new", false, false),
        ("same", "same\n", false, true),
    ] {
        let mut runs = Runs::default();
        for log in [a, b] {
            runs.record("check".into(), "exit: 0", log, true);
        }
        let mut table = runs.open().unwrap();
        for width in [11, 23, 25, 31] {
            let rows = table.rows(width, 10);
            let header = &rows[0];
            assert!(cells(header) <= width);
            assert!(!header.contains("A✓"), "{header:?}");
            assert_eq!(header.contains("partial"), partial, "{header:?}");
            assert_eq!(
                header.contains("hidden") || header.contains('≠'),
                hidden,
                "{header:?}"
            );
        }
    }
}

#[test]
fn folded_deletions_show_the_side_with_evidence() {
    let mut runs = Runs::default();
    runs.record("check".into(), "exit: 1", "start\nfailed\nfinish", false);
    runs.record("check".into(), "exit: 0", "start\nfinish", true);
    let mut table = runs.open().unwrap();
    assert!(table.rows(37, 16).join("\n").contains("failed"));
    table.navigate(&Key::Text(" ".into()));
    let other = table.rows(37, 16).join("\n");
    assert!(!other.contains("failed") && !other.contains('+'));
}

#[test]
fn scrubbing_preserves_inserted_rows() {
    let mut runs = Runs::default();
    for value in ["A\nB", "A\nfirst\nsecond\nB", "A\nfirst\nsecond\nthird\nB"] {
        runs.record("check".into(), "exit: 0", value, true);
    }
    let mut table = runs.open().unwrap();
    table.navigate(&Key::Down);
    table.navigate(&Key::Left);
    assert_eq!(table.pairs[table.focus][1].as_deref(), Some("second"));
}

#[test]
fn bounded_snapshot_and_exact_commands() {
    let mut runs = Runs::default();
    runs.record("check".into(), "exit: 1", "bad", false);
    runs.record("check ".into(), "exit: 0", "other", true);
    assert!(runs.open().is_none());
    runs.record("check".into(), "exit: 0", "good", true);
    let table = runs.open().unwrap();
    for i in 0..64 {
        runs.record(i.to_string(), "exit: 0", "", true);
    }
    assert!(!runs.repeated());
    assert_eq!(table.runs().len(), 2);
    assert_eq!(table.runs()[1].output, "good");
}

#[test]
fn responsive_frames_keep_changes_in_register() {
    let mut runs = Runs::default();
    for value in ["1", "404"] {
        runs.record(
            "test ▞".into(),
            "exit: 0",
            &format!("安全\n👩‍💻\nvalue {value}\n\x1b]52;hidden\x07"),
            true,
        );
    }
    let mut table = runs.open().unwrap();
    for width in [11, 31, 32, 33, 37, 55, 56, 66, 67, 82, 83, 99] {
        for height in 3..24 {
            table.navigate(&Key::Enter);
            for _ in 0..3 {
                let rows = table.rows(width, height);
                assert_eq!(rows.len(), height);
                for row in &rows {
                    assert!(
                        cells(row) <= width && !row.contains("\x1b]"),
                        "{width}: {row:?}"
                    );
                }
                assert!(
                    rows.iter().any(|s| s.contains("value ")),
                    "{width}x{height}: {rows:?}"
                );
                table.navigate(&Key::Text(" ".into()));
            }
        }
    }
}
