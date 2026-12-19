mod card;
pub mod kitty;
pub mod palette;
pub mod rex;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub use card::{Action, Canvas, GUIDE};

pub const CLEAR: &str = "\x1b[0m";
pub const INK: &str = "\x1b[38;2;221;228;233m";
pub const SOFT: &str = "\x1b[38;2;146;161;178m";
pub const FAINT: &str = "\x1b[38;2;89;108;130m";
pub const SKY: &str = "\x1b[38;2;129;201;241m";
pub const MINT: &str = "\x1b[38;2;107;222;184m";
pub const LILAC: &str = "\x1b[38;2;183;167;251m";
pub const AMBER: &str = "\x1b[38;2;246;195;116m";
pub const ROSE: &str = "\x1b[38;2;248;145;156m";
pub const BOLD: &str = "\x1b[1m";
pub const FOCUS: &str = "\x1b[48;2;36;55;69m";
pub const PANEL: &str = "\x1b[48;2;28;37;49m";

pub fn clean(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c == '\n' || c == '\t' {
                c
            } else if c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            {
                '?'
            } else {
                c
            }
        })
        .collect()
}

pub fn single(text: &str) -> String {
    clean(text).replace(['\t', '\n'], " ")
}

pub fn clip(text: &str, limit: usize) -> String {
    let s = single(text);
    if s.width() <= limit {
        return s;
    }
    if limit == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut w = 0;
    for cluster in s.graphemes(true) {
        w += cluster.width();
        if w >= limit {
            break;
        }
        out.push_str(cluster);
    }
    out.push('…');
    out
}

fn cells(styled: &str) -> usize {
    styled
        .split('\x1b')
        .enumerate()
        .map(|(i, part)| {
            if i == 0 {
                part
            } else {
                part.split_once('m').map_or(part, |(_, s)| s)
            }
            .width()
        })
        .sum()
}

pub fn pad(text: &str, width: usize) -> String {
    let mut s = clip(text, width);
    s.push_str(&" ".repeat(width.saturating_sub(s.width())));
    s
}

pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(2);
    let mut rows = Vec::new();
    for line in clean(text).replace('\t', "    ").split('\n') {
        let mut col = 0;
        let mut row = String::new();
        for word in line.split_inclusive(' ') {
            let n = word.width();
            if n <= width && col + n > width && !row.is_empty() {
                rows.push(std::mem::take(&mut row));
                col = 0;
            }
            for cluster in word.graphemes(true) {
                let len = cluster.width();
                if col + len > width && !row.is_empty() {
                    rows.push(std::mem::take(&mut row));
                    col = 0;
                }
                row.push_str(cluster);
                col += len;
            }
        }
        rows.push(row);
    }
    rows
}

fn inline(text: &str) -> String {
    let mut s = String::new();
    for (i, part) in text.split('`').enumerate() {
        if i % 2 == 1 {
            s += SKY;
            s += part;
            s += CLEAR;
            continue;
        }
        let mut segments = part.split("**").peekable();
        if let Some(first) = segments.next() {
            s += first;
        }
        while let Some(bold) = segments.next() {
            if let Some(rest) = segments.next() {
                s += BOLD;
                s += bold;
                s += CLEAR;
                s += rest;
            } else {
                s += "**";
                s += bold;
            }
        }
    }
    s
}

pub fn markdown(text: &str, width: usize) -> Vec<String> {
    let mut code = None;
    let mut lines = vec![];
    for line in text.lines() {
        if let Some(lang) = line.trim_start().strip_prefix("```") {
            if code.take().is_none() {
                let label = clip(lang.trim(), width.saturating_sub(4));
                code = Some(label.clone());
                lines.push(format!("{FAINT}╭─ {SOFT}{label}{CLEAR}"));
            } else {
                lines.push(format!("{FAINT}╰──{CLEAR}"));
            }
            continue;
        }
        let (prefix, color, content) = if let Some(lang) = &code {
            let color = match (lang.as_str(), line.chars().next()) {
                ("diff", Some('+')) => MINT,
                ("diff", Some('-')) => ROSE,
                _ => INK,
            };
            ("│ ", color, line)
        } else if let Some(t) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            ("• ", MINT, t)
        } else if let Some(t) = line.strip_prefix("> ") {
            ("▎ ", SOFT, t)
        } else if line.starts_with('#') && line.trim_start_matches('#').starts_with(' ') {
            (" ", LILAC, line.trim_start_matches('#').trim_start())
        } else {
            ("", "", line)
        };
        for (i, row) in wrap(content, width.saturating_sub(prefix.width()))
            .into_iter()
            .enumerate()
        {
            let marker = if i == 0 || code.is_some() {
                prefix.to_string()
            } else {
                " ".repeat(prefix.width())
            };
            let body = if code.is_some() { row } else { inline(&row) };
            if marker.is_empty() {
                lines.push(body);
            } else if color == MINT && code.is_none() {
                lines.push(format!("{MINT}{marker}{CLEAR}{body}"));
            } else {
                lines.push(format!("{FAINT}{marker}{color}{body}{CLEAR}"));
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_splits_a_cluster_or_injects_control_sequences() {
        assert_eq!(clip("👩‍💻界no", 5), "👩‍💻界…");
        assert_eq!(single("a\x1b]52;\x07\nb"), "a?]52;? b");
        assert_eq!(wrap("abc🍂!", 4), ["abc", "🍂!"]);
    }
}
