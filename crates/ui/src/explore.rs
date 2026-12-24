//! Stdin is the only data source. Only the chosen metric and stable IDs
//! enter the portable engine. No record contents are interpolated in markup.
use crate::{LIMIT, cli, display, output};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    io::{self, IsTerminal},
};
use tny_ui::{
    document::{self, MAX_SAMPLES},
    ui::{Images, Session, Theme},
};

fn measurements(field: &str, lines: &[&str]) -> Result<(Vec<String>, Vec<f64>)> {
    let mut ids = Vec::new();
    let mut values = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, line) in lines.iter().enumerate() {
        let row = i + 1;
        ensure!(
            row <= MAX_SAMPLES,
            "row {row} exceeds the {MAX_SAMPLES} sample limit"
        );
        ensure!(line.len() <= 16384, "row {row} exceeds 16384 bytes");
        let record: Value =
            serde_json::from_str(line).map_err(|_| anyhow::anyhow!("row {row}: invalid JSON"))?;
        let id = record["id"]
            .as_str()
            .with_context(|| format!("row {row}: expected a string id"))?;
        ensure!(
            (1..=64).contains(&id.len())
                && id.trim() == id
                && document::safe_text(id)
                && !id.contains(['"', '\\']),
            "row {row}: use a single-line id of 1 to 64 bytes without quotes or backslashes"
        );
        ensure!(seen.insert(id.to_owned()), "row {row}: duplicate id");
        let value = record[field]
            .as_f64()
            .filter(|n| n.is_finite())
            .with_context(|| format!("row {row}: expected a finite number in {field}"))?;
        ids.push(id.to_owned());
        values.push(value);
    }
    ensure!(
        !ids.is_empty(),
        "expected 1 to {MAX_SAMPLES} JSON Lines records"
    );
    Ok((ids, values))
}

pub fn run(args: &[String]) -> Result<()> {
    let (mut field, mut unit, mut width, mut revision) = (None, None, None, None);
    let mut select = false;
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--field" if field.is_none() => field = Some(args.next().context("missing field")?),
            "--unit" if unit.is_none() => unit = Some(args.next().context("missing unit")?),
            "--width" if width.is_none() => {
                width = Some(args.next().context("missing width")?.parse::<usize>()?)
            }
            "--revision" if revision.is_none() => {
                revision = Some(args.next().context("missing revision")?.parse::<u64>()?)
            }
            "--select" if !select => select = true,
            _ => bail!(
                "expected --field KEY --unit UNIT [--width COLUMNS | --select [--revision N]]"
            ),
        }
    }
    let field = field.context("supply --field KEY")?;
    let unit = unit.context("supply --unit UNIT")?;
    for value in [field, unit] {
        ensure!(
            document::safe_text(value) && !value.contains(['"', '<', '>']),
            "use plain field and unit names"
        );
    }
    ensure!(
        width.is_none_or(|w| !select && (1..=1024).contains(&w)),
        "use --width 1 to 1024 for a static chart"
    );
    ensure!(
        revision.is_none_or(|r| select && r > 0),
        "use a positive --revision with --select"
    );
    let attrs = format!(r#"label="{field}" unit="{unit}" ref="stdin""#);
    let source = if select {
        format!(
            r#"<form id="explore"><series id="sample" {attrs}/><button action="submit">Submit sample</button></form>"#
        )
    } else {
        format!("<series {attrs}/>")
    };
    let mut doc = document::snippet(&source)?;
    let input = cli::bytes("-", LIMIT)?;
    let lines: Vec<_> = std::str::from_utf8(&input)
        .context("expected UTF-8 JSON Lines")?
        .lines()
        .take(MAX_SAMPLES + 1)
        .collect();
    let (ids, values) = measurements(field, &lines)?;
    let count = ids.len();
    doc.bind_series("stdin", ids, values)
        .map_err(anyhow::Error::msg)?;
    let revision = revision.unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as u64
    });
    let mut session = Session::new(doc, "stdin", revision);
    let theme = Theme::default();
    if select {
        #[cfg(unix)]
        {
            let result = crate::blocking(crate::viewer::review(
                session,
                theme,
                display::ImageMode::Text,
                false,
                Some(&lines),
            ))?;
            let receipt = if result["status"] == "submitted" {
                serde_json::json!({"status":"submitted","dataset":"stdin","revision":revision,"values":result["values"]})
            } else {
                serde_json::json!({"status":"cancelled"})
            };
            return Ok(output(&receipt.to_string())?);
        }
        #[cfg(not(unix))]
        bail!("interactive selection needs Unix");
    }
    let width = width.unwrap_or_else(|| display::dimensions(io::stdout().is_terminal()).0);
    let frame = session.render(width, usize::MAX, &theme, Images::Text);
    let mut rows = frame.plain();
    rows.extend(tny_ui::wrap(&format!("{count} samples"), width));
    output(&rows.join("\n"))?;
    Ok(())
}
