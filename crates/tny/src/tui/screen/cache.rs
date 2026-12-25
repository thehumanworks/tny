//! Export a breadth-first tree of real Responses usage and rendered TUI rows.
//! TLC independently folds the reports along each path in Cache.tla.
use super::{CLEAR, SOFT, stats};
use crate::{config::Wire, metrics::Meter};
use serde_json::json;
use std::{fmt::Write, time::Duration};

const DEPTH: usize = 3;
// Input, cached, written. -1 denotes a missing field or a lost report.
const REPORTS: &[(i32, i32, i32)] = &[
    (2, 0, 2),
    (3, 1, 1),
    (5, 5, 0),
    (3, -1, 1),
    (5, 2, -1),
    (-1, -1, -1),
    (0, 0, 0),
    (2, 3, 0),
    (5, 2, 4),
    (3000, 1, 0),
    (3000, 2999, 0),
    (16, 1, 0),
];

fn count(n: Option<u64>) -> String {
    n.map_or_else(|| "-1".into(), |v| v.to_string())
}

fn observe(mut path: usize, length: usize) -> String {
    let mut meter = Meter::new();
    for remaining in (0..length).rev() {
        let block = REPORTS.len().pow(remaining as u32);
        let (input, read, write) = REPORTS[path / block];
        path %= block;
        let mut report = json!({});
        if input >= 0 {
            report = json!({"input_tokens":input,"output_tokens":1,"input_tokens_details":{}});
            if read >= 0 {
                report["input_tokens_details"]["cached_tokens"] = json!(read);
            }
            if write >= 0 {
                report["input_tokens_details"]["cache_write_tokens"] = json!(write);
            }
        }
        meter.request(Wire::Responses, Duration::ZERO, &report);
    }
    let usage = meter.finish();
    let line = usage.line();
    let cache = |width| {
        let rows = stats(&line, width);
        let text: String = rows
            .iter()
            .map(|row| {
                row.trim_start()
                    .strip_prefix(SOFT)
                    .unwrap()
                    .strip_suffix(CLEAR)
                    .unwrap()
            })
            .collect();
        text.split_once("cache ").unwrap().1.to_owned()
    };
    let label = cache(160);
    assert_eq!(cache(32), label);
    format!(
        "<<{},{},{},{},{label:?}>>",
        usage.input_tokens,
        count(usage.cached_input_tokens),
        count(usage.uncached_input_tokens),
        count(usage.cache_write_tokens)
    )
}

#[test]
fn cache_observations() {
    let Some(file) = std::env::var_os("TNY_CACHE_TLA") else {
        return;
    };
    let mut module = String::from("---- MODULE RustCache ----\nEXTENDS Integers\n");
    writeln!(module, "Depth == {DEPTH}").unwrap();
    let reports = REPORTS
        .iter()
        .map(|(n, r, w)| format!("<<{n},{r},{w}>>"))
        .collect::<Vec<_>>();
    writeln!(module, "Reports == <<{}>>", reports.join(",")).unwrap();
    module.push_str("Observed == <<\n");
    for length in 0..=DEPTH {
        for path in 0..REPORTS.len().pow(length as u32) {
            if length + path > 0 {
                module.push_str(",\n");
            }
            module.push_str(&observe(path, length));
        }
    }
    module.push_str("\n>>\n====\n");
    std::fs::write(file, module).unwrap();
}
