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
