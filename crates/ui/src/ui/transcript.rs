//! A complete, non-interactive reading of the document. No cursor state,
//! viewport, image bytes, color palette or terminal commands are involved.

use super::{Completion, Kind, Node, Session, control::display, key};
use unicode_segmentation::UnicodeSegmentation;

impl Session {
    /// Text for pipes, logs and inert previews. Generated punctuation is ASCII.
    /// Width is a wrapping hint. Preserve even a grapheme wider than the hint.
    /// This does not scroll the session or replace its live hit targets.
    pub fn transcript(&self, width: usize) -> Vec<String> {
        if matches!(self.completion, Some(Completion::Cancelled)) {
            return vec!["Cancelled".into()];
        }
        let mut lines = Vec::new();
        self.describe(self.document.nodes(), &mut lines);
        let mut output = Vec::new();
        for line in lines {
            for row in crate::wrap(&line, width.min(1024)) {
                if width < 2 && !row.is_empty() {
                    output.extend(row.graphemes(true).map(str::to_owned));
                } else {
                    output.push(row);
                }
            }
        }
        output
    }

    pub(super) fn describe(&self, nodes: &[Node], lines: &mut Vec<String>) {
        for node in nodes {
            let bound = || self.control(&node.attrs["for"]).expect("validated binding");
            match node.kind {
                Kind::Markdown => lines.push(node.text.trim_matches('\n').to_owned()),
                Kind::Stack | Kind::Form | Kind::Row => self.describe(&node.children, lines),
                Kind::When => {
                    if bound().value == true {
                        self.describe(&node.children, lines);
                    }
                }
                Kind::Box => {
                    if let Some(title) = node.attr("title") {
                        lines.push(title.into());
                    }
                    self.describe(&node.children, lines);
                }
                Kind::Divider => lines.push(String::new()),
                Kind::Text => lines.push(node.text.clone()),
                Kind::Image => lines.push(format!("Image - {}", node.attrs["alt"])),
                Kind::Series => {
                    let unit = &node.attrs["unit"];
                    lines.push(format!("{} ({unit})", node.attrs["label"]));
                    let Some(data) = self.document.series(node) else {
                        lines.push("Missing local samples".into());
                        continue;
                    };
                    let range = crate::chart::Range::of(&data.values, 0, data.values.len());
                    lines.push(data.summary(range, unit));
                    if let Some(field) = node.attr("id").and_then(|id| self.control(id)) {
                        lines.push(
                            field
                                .sample_summary()
                                .unwrap_or_else(|| "No selection".into()),
                        );
                    } else if node.attr("ref").is_none() {
                        for (id, value) in data.ids.iter().zip(&data.values) {
                            lines.push(format!("{id} = {value} {unit}"));
                        }
                    }
                }
                Kind::Progress => lines.push(format!(
                    "{} = {}%",
                    node.attrs["label"], node.attrs["value"]
                )),
                Kind::Output => lines.push(display(&bound().value)),
                Kind::Button => lines.push(format!("{} ({})", node.text, node.attrs["action"])),
                Kind::Input | Kind::Check | Kind::Slider | Kind::Choice => {
                    let c = self.control(key(node)).expect("validated field");
                    let label = node.attr("label").unwrap_or(&node.text);
                    let value = display(&c.value);
                    match node.kind {
                        Kind::Input => {
                            let suffix = if node.attr("required").is_some() {
                                " (required)"
                            } else {
                                ""
                            };
                            lines.push(format!("{label}{suffix} = {value}"));
                        }
                        Kind::Slider => {
                            let (lo, hi) = c.bounds();
                            lines.push(format!("{label} = {value} (range {lo} to {hi})"));
                        }
                        Kind::Choice => {
                            let mut selected = "no selection".to_owned();
                            let mut options = Vec::new();
                            for option in &node.children {
                                let key = &option.attrs["value"];
                                let item = if key == &option.text {
                                    key.clone()
                                } else {
                                    format!("{} ({key})", option.text)
                                };
                                if c.value.as_str() == Some(key) {
                                    selected = item.clone();
                                }
                                options.push(item);
                            }
                            lines.push(format!("{label} = {selected}"));
                            lines.push(format!("Options - {}", options.join(", ")));
                        }
                        _ => lines.push(format!("{label} = {value}")),
                    }
                    if let Some(message) = c.notice() {
                        lines.push(message.replace(" · ", " - "));
                    }
                }
                Kind::Option => unreachable!("only a choice describes its options"),
            }
        }
    }
}
