use super::{inline::Text, *};
use pulldown_cmark::Alignment;

pub(crate) struct Grid {
    headers: Vec<Text>,
    align: Vec<Alignment>,
    widths: Vec<usize>,
    width: usize,
}

// Keep backslash escapes for the inline parser. Also accept literal pipes
// between backticks, common in generated tables containing shell examples.
fn fields(line: &str) -> Vec<&str> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let mut cells = Vec::new();
    let mut start = 0;
    let mut ticks = 0;
    let mut chars = line.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' if ticks == 0 => {
                chars.next();
            }
            '\x60' => {
                let mut count = 1;
                while chars.next_if(|(_, c)| *c == '\x60').is_some() {
                    count += 1;
                }
                if ticks == 0 {
                    ticks = count;
                } else if ticks == count {
                    ticks = 0;
                }
            }
            '|' if ticks == 0 => {
                cells.push(line[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    if start < line.len() {
        cells.push(line[start..].trim());
    }
    cells
}

fn alignment(field: &str) -> Option<Alignment> {
    let line = field.strip_prefix(':').unwrap_or(field);
    let line = line.strip_suffix(':').unwrap_or(line);
    if line.is_empty() || !line.bytes().all(|b| b == b'-') {
        return None;
    }
    Some(match (field.starts_with(':'), field.ends_with(':')) {
        (true, true) => Alignment::Center,
        (false, true) => Alignment::Right,
        (true, false) => Alignment::Left,
        _ => Alignment::None,
    })
}

impl Grid {
    pub fn markdown(header: &str, rule: &str, width: usize) -> Option<Self> {
        if !rule.contains('|') || !rule.contains('-') {
            return None;
        }
        let align = fields(rule)
            .into_iter()
            .map(alignment)
            .collect::<Option<Vec<_>>>()?;
        let headers = fields(header);
        if !(1..=32).contains(&headers.len()) || headers.len() != align.len() {
            return None;
        }
        let headers = headers.into_iter().map(Text::parse).collect();
        Some(Self::new(headers, align, width))
    }

    fn new(headers: Vec<Text>, align: Vec<Alignment>, width: usize) -> Self {
        let mut grid = Self {
            headers,
            align,
            width: 0,
            widths: Vec::new(),
        };
        grid.resize(width);
        grid
    }

    // Freeze the column geometry from the header. A new token in a later
    // row must never move text that's already in native scrollback.
    pub fn resize(&mut self, width: usize) {
        if self.width == width {
            return;
        }
        self.width = width;
        let n = self.headers.len();
        let space = width.saturating_sub((n - 1) * 3);
        self.widths.clear();
        if space < n * 6 {
            return;
        }
        self.fit(&[]);
    }

    fn fit(&mut self, rows: &[Vec<Text>]) {
        let n = self.headers.len();
        let space = self.width - (n - 1) * 3;
        let mut natural: Vec<_> = self.headers.iter().map(Text::width).collect();
        for row in rows {
            for (size, cell) in natural.iter_mut().zip(row) {
                *size = (*size).max(cell.width());
            }
        }
        self.widths.clear();
        let mut left = space;
        // Start balanced. Let wide headers take spare space from short ones.
        for i in 0..n {
            self.widths.push(left.div_ceil(n - i));
            left -= self.widths[i];
        }
        for (i, &need) in natural.iter().enumerate() {
            for (j, &other) in natural.iter().enumerate() {
                let spare = self.widths[j].saturating_sub(other.max(6));
                let take = spare.min(need.saturating_sub(self.widths[i]));
                self.widths[i] += take;
                self.widths[j] -= take;
            }
        }
    }

    pub fn header(&self) -> Vec<String> {
        if self.widths.is_empty() {
            return Vec::new();
        }
        let mut rows = self.row(&self.headers, true);
        let rule = self
            .widths
            .iter()
            .map(|n| "─".repeat(*n))
            .collect::<Vec<_>>()
            .join("─┼─");
        rows.push(format!("{FAINT}{rule}{CLEAR}"));
        rows
    }

    pub fn body(&self, raw: &str) -> Vec<String> {
        let row = fields(raw).into_iter().map(Text::parse).collect::<Vec<_>>();
        self.row(&row, false)
    }

    fn row(&self, row: &[Text], header: bool) -> Vec<String> {
        let mut rows = Vec::new();
        if self.widths.is_empty() || row.len() > self.widths.len() {
            // On narrow screens show one record at a time with its field names.
            for (i, value) in row.iter().enumerate() {
                if let Some(key) = self.headers.get(i) {
                    rows.extend(key.rows(self.width, SKY));
                }
                for line in value.rows(self.width.saturating_sub(2), INK) {
                    rows.push(format!("  {line}"));
                }
            }
            rows.push(format!("{FAINT}{}{CLEAR}", "─".repeat(self.width)));
            return rows;
        }
        let base = if header { SKY } else { INK };
        let columns = self
            .widths
            .iter()
            .enumerate()
            .map(|(i, &w)| {
                row.get(i).map_or_else(Vec::new, |cell| {
                    let mut spans = cell.rows(w, base);
                    // Percentages already supply a scale. Preserve the exact label
                    // and never infer a scale for bare numbers, years or identifiers.
                    if !header
                        && w >= 14
                        && spans.len() == 1
                        && cell.width() <= 7
                        && let Some(p) = cell
                            .plain()
                            .strip_suffix('%')
                            .and_then(|s| s.trim().parse::<f64>().ok())
                        && (0.0..=100.0).contains(&p)
                    {
                        spans[0] = format!(
                            "{}{}{}",
                            card::bar(p / 100., w - 8),
                            " ".repeat(8 - cell.width()),
                            spans[0]
                        );
                    }
                    spans
                })
            })
            .collect::<Vec<_>>();
        let height = columns.iter().map(Vec::len).max().unwrap_or(0);
        for y in 0..height {
            let mut line = String::new();
            for (i, column) in columns.iter().enumerate() {
                if i != 0 {
                    line.push_str(&format!("{FAINT} │ {CLEAR}"));
                }
                let cell = column.get(y).map_or("", String::as_str).trim_end();
                let pad = self.widths[i].saturating_sub(cells(cell));
                let left = match self.align[i] {
                    Alignment::Right => pad,
                    Alignment::Center => pad / 2,
                    _ => 0,
                };
                line.push_str(&" ".repeat(left));
                line.push_str(cell);
                line.push_str(&" ".repeat(pad - left));
            }
            rows.push(line);
        }
        rows
    }

    pub fn card(mut table: Vec<Vec<Text>>, width: usize) -> Vec<String> {
        let n = table.iter().map(Vec::len).max().unwrap_or(0);
        if n == 0 {
            return vec![];
        }
        let mut headers = table.remove(0);
        headers.resize_with(n, Text::default);
        let mut grid = Self::new(headers, vec![Alignment::None; n], width);
        if !grid.widths.is_empty() {
            grid.fit(&table);
        }
        let mut rows = grid.header();
        for row in table {
            rows.extend(grid.row(&row, false));
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(s: &str) -> String {
        s.split('\x1b')
            .map(|span| span.split_once('m').map_or(span, |(_, s)| s))
            .collect()
    }

    #[test]
    fn mobile_header_wraps_without_clipping_and_streams_before_completion() {
        let table = "\
| When you're asking about… | I can present… |
|---|---|
| Changing values over time | Trend charts |
| Long-running operations | Progress indicators |
| Ongoing tasks | Updated UI components |
";
        let rows = markdown(table, 47);
        let actual = rows.iter().map(|s| plain(s)).collect::<Vec<_>>();
        assert_eq!(actual[2], "Changing values over time │ Trend charts       ");
        assert_eq!(actual[3], "Long-running operations   │ Progress indicators");
        assert_eq!(actual[5].trim(), "│ components");
        for width in [12, 22, 33, 47, 128] {
            let mut s = Stream::default();
            let mut written = vec![];
            for c in table.chars() {
                s.push(&c.to_string());
                let (out, live) = s.frame(width);
                for row in out.iter().chain(&live) {
                    assert!(cells(row) <= width, "{row:?}");
                }
                written.extend(out);
            }
            assert_eq!(written, markdown(table, width));
            assert!(s.finish(None, width).is_empty());
        }
    }

    #[test]
    fn a_long_bare_first_cell_is_never_committed_as_prose() {
        let table = "Region | Count\n:--- | ---:\nA very long first cell that has no leading pipe and wraps | 42\n";
        let mut s = Stream::default();
        let mut rows = Vec::new();
        for ch in table.chars() {
            s.push(&ch.to_string());
            rows.extend(s.frame(16).0);
        }
        rows.extend(s.finish(None, 16));
        assert_eq!(rows, markdown(table, 16));
    }

    #[test]
    fn escaped_pipes_alignment_and_stacked_records() {
        let table =
            "Name | Value | Notes\n:-- | :-: | --:\n**α** | A\\|B | \x60a|b\x60\n🚀 | 10 | 🇵🇹\n";
        let rows = markdown(table, 36);
        assert!(rows[2].contains(BOLD) && rows[2].contains(SKY));
        assert_eq!(plain(&rows[2]), "α          │    A|B     │        a|b");
        for width in 12..80 {
            let rows = markdown(table, width);
            assert!(rows.iter().all(|r| cells(r) <= width));
            let view = plain(&rows.join("\n"));
            for label in [
                "Name", "Value", "Notes", "α", "A|B", "a|b", "🚀", "10", "🇵🇹",
            ] {
                assert!(view.contains(label), "{width} {label}\n{view}");
            }
        }
    }

    #[test]
    fn preserves_literals_and_inline_styles_across_wrapping() {
        let text = "~~~sh\na | b\n---|---\n**verbatim**\n~~~\n\n- [x] **alpha bravo charlie delta**\n1. *first* ~~old~~\n[Rex](https://example.com)\n---\n";
        let raw = markdown(text, 16);
        let joined = raw.join("\n");
        assert!(raw.iter().all(|row| cells(row) <= 16));
        assert!(joined.matches(BOLD).count() >= 2);
        for label in [
            "a | b",
            "---|---",
            "**verbatim**",
            "☑",
            "1.",
            "\x1b[3mfirst",
            "\x1b[9mold",
            "Rex",
            "─────",
        ] {
            assert!(joined.contains(label), "{label:?} in {joined:?}");
        }
        assert!(!joined.contains("[Rex]"));
        assert_eq!(
            markdown("a | b\nnot | a | table", 80),
            ["a | b", "not | a | table"]
        );
        let injection =
            markdown("**&#27;[2J** | <br/>\n---|---\n\x1b]52;|[ok](url)", 38).join("\n");
        assert!(!injection.contains("\x1b[2J") && !injection.contains("\x1b]52;"));
    }
}
