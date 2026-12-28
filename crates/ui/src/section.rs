//! Host-owned controls. Only the host can act on a pointer event in a painted frame.
use crate::{BOLD, CLEAR, FAINT, INK, LILAC, MINT, PANEL, ROSE, SKY, cells, clip, wrap};
use std::sync::Arc;

/// Coordinates are zero-based cells. The payload is independent of wrapping and styling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyButton {
    pub row: usize,
    pub column: usize,
    pub text: Arc<str>,
}

impl CopyButton {
    pub const LABEL: &'static str = "[Copy]";

    pub fn at(&self, x: usize, y: usize) -> bool {
        self.row == y && (self.column..self.column + Self::LABEL.len()).contains(&x)
    }

    pub(crate) fn footer(width: usize, row: usize, text: &str) -> (String, Self) {
        let column = width.saturating_sub(Self::LABEL.len() + 1).max(1);
        let rule = "─".repeat(column - 1);
        let line = format!(
            "{FAINT}╰{rule}{PANEL}{SKY}{}{CLEAR}{FAINT}╯{CLEAR}",
            Self::LABEL
        );
        (
            line,
            Self {
                row,
                column,
                text: text.into(),
            },
        )
    }
}

/// A read-only disclosure, constructed from host events without parsing model markup.
#[derive(Clone)]
pub struct Section {
    title: Arc<str>,
    color: &'static str,
    text: Arc<str>,
}

impl Section {
    pub fn reasoning(summary: &str) -> Self {
        Self {
            title: format!(
                "Reasoning · {}",
                summary.trim().lines().next().unwrap_or_default()
            )
            .into(),
            color: LILAC,
            text: summary.into(),
        }
    }

    pub fn terminal(command: &str, output: &str, ok: bool) -> Self {
        let mut lines = output.lines();
        let status = lines.next().unwrap_or_default();
        let first = command.lines().next().unwrap_or_default();
        let mut title = format!("{} {status} · $ {first}", if ok { "✓" } else { "!" });
        if let Some(preview) = lines.find(|line| !line.trim().is_empty()) {
            title.push_str(" · ");
            title.push_str(&clip(preview, 4096));
        }
        Self {
            title: title.into(),
            color: if ok { MINT } else { ROSE },
            text: format!("$ {command}\n{output}").into(),
        }
    }

    pub fn header(&self, width: usize, expanded: bool) -> (String, CopyButton) {
        let arrow = if expanded { "▾" } else { "▸" };
        let label = CopyButton::LABEL;
        let column = width.saturating_sub(label.len() + 1).max(3);
        let title = clip(&self.title, column.saturating_sub(4));
        let rule = "─".repeat(column.saturating_sub(cells(&title) + 4));
        let line = format!(
            "{FAINT}╭{}{BOLD}{}{CLEAR} {INK}{title} {FAINT}{rule}{PANEL}{SKY}{label}{CLEAR}{FAINT}╮{CLEAR}",
            self.color, arrow
        );
        (
            line,
            CopyButton {
                row: 0,
                column,
                text: self.text.clone(),
            },
        )
    }

    pub fn body(&self, width: usize) -> Vec<String> {
        let mut rows: Vec<_> = wrap(&self.text, width.saturating_sub(2))
            .into_iter()
            .map(|row| format!("{FAINT}│ {INK}{row}{CLEAR}"))
            .collect();
        rows.push(format!("{FAINT}╰──{CLEAR}"));
        rows
    }
}
