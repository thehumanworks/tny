use super::*;
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
struct Markdown {
    code: Option<String>,
    continuation: Option<(&'static str, &'static str)>,
}

impl Markdown {
    // Only the final word and grapheme can still change the preceding wrap.
    // Keep the last two rows editable. Consume text, not a row number, so the
    // rest of the line can be laid out at a different width after a resize.
    fn line(
        &mut self,
        line: &str,
        width: usize,
        finished: bool,
        out: &mut Vec<String>,
        live: &mut Vec<String>,
    ) -> String {
        if self.continuation.is_none()
            && let Some(lang) = line.trim_start().strip_prefix("```")
        {
            let label = clip(lang.trim(), width.saturating_sub(4));
            let row = if self.code.is_none() {
                format!("{FAINT}╭─ {SOFT}{label}{CLEAR}")
            } else {
                format!("{FAINT}╰──{CLEAR}")
            };
            if finished {
                if self.code.take().is_none() {
                    self.code = Some(label);
                }
                out.push(row);
            } else {
                live.push(row);
            }
            return if finished { String::new() } else { line.into() };
        }
        let first = self.continuation.is_none();
        let (prefix, color, content) = if let Some((prefix, color)) = self.continuation {
            (prefix, color, line)
        } else if let Some(lang) = &self.code {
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
        let rows = wrap(content, width.saturating_sub(prefix.width()));
        let stable = if finished {
            rows.len()
        } else {
            rows.len().saturating_sub(2)
        };
        let mut tail = String::new();
        for (i, row) in rows.into_iter().enumerate() {
            if i >= stable {
                tail += &row;
            }
            let marker = if (first && i == 0) || self.code.is_some() {
                prefix.to_string()
            } else {
                " ".repeat(prefix.width())
            };
            let body = if self.code.is_some() {
                row
            } else {
                inline(&row)
            };
            let dest = if i < stable { &mut *out } else { &mut *live };
            if marker.is_empty() {
                dest.push(body);
            } else if color == MINT && self.code.is_none() {
                dest.push(format!("{MINT}{marker}{CLEAR}{body}"));
            } else {
                dest.push(format!("{FAINT}{marker}{color}{body}{CLEAR}"));
            }
        }
        if finished {
            self.continuation = None;
        } else if stable != 0 {
            self.continuation = Some((prefix, color));
        } else {
            return line.into();
        }
        tail
    }
}

pub fn markdown(text: &str, width: usize) -> Vec<String> {
    let mut md = Markdown::default();
    let mut out = vec![];
    for line in text.lines() {
        md.line(line, width, true, &mut out, &mut Vec::new());
    }
    out
}

#[derive(Default)]
pub struct Stream {
    md: Markdown,
    pending: String,
    source: String,
    received: usize,
}

impl Stream {
    pub fn is_empty(&self) -> bool {
        self.source.is_empty()
    }

    pub fn push(&mut self, delta: &str) {
        self.source.push_str(delta);
    }

    /// Newly permanent rows and the editable tail for this frame.
    pub fn frame(&mut self, width: usize) -> (Vec<String>, Vec<String>) {
        self.render(width, false)
    }

    /// Flush only the unwritten suffix. A Lua controller can replace a reply.
    pub fn finish(&mut self, answer: Option<&str>, width: usize) -> Vec<String> {
        let mut stream = std::mem::take(self);
        if let Some(answer) = answer {
            if let Some(suffix) = answer.strip_prefix(&stream.source) {
                stream.push(suffix);
            } else {
                let mut canvas = Canvas::default();
                canvas.update(answer, true);
                return canvas.render(width);
            }
        }
        stream.render(width, true).0
    }

    fn render(&mut self, width: usize, done: bool) -> (Vec<String>, Vec<String>) {
        let width = width.clamp(12, 4096);
        self.pending.push_str(&self.source[self.received..]);
        self.received = self.source.len();
        let mut rest = self.pending.as_str();
        let mut out = vec![];
        let mut live = vec![];
        let mut tail = String::new();
        while !rest.is_empty() {
            let (line, after) = rest
                .split_once('\n')
                .map_or((rest, None), |(s, r)| (s, Some(r)));
            if self.md.continuation.is_none() && matches!(line.trim(), "~~~tny-ui" | "```tny-ui") {
                // Same-id updates inside a live card replace the preceding value.
                let mut end = line.len() + usize::from(after.is_some());
                let mut closed = false;
                for row in rest[end..].split_inclusive('\n') {
                    end += row.len();
                    if matches!(row.trim(), "~~~" | "```") && (done || row.ends_with('\n')) {
                        closed = true;
                        break;
                    }
                }
                let mut canvas = Canvas::default();
                canvas.update(&rest[..end], done || closed);
                if !done && !closed {
                    live = canvas.render(width);
                    tail = rest.into();
                    break;
                }
                out.extend(canvas.render(width));
                self.md = Markdown::default();
                rest = &rest[end..];
                continue;
            }
            let complete = after.is_some() || done;
            let pending = self.md.line(
                line.strip_suffix('\r').unwrap_or(line),
                width,
                complete,
                &mut out,
                &mut live,
            );
            let Some(next) = after else {
                if !complete {
                    tail = pending;
                }
                break;
            };
            rest = next;
        }
        self.pending = tail;
        (out, live)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_character_deltas_match_complete_markdown_and_live_cards() {
        let text = concat!(
            "# Title\nA very long **bold** paragraph with a longwordandthenawholelotmore ",
            "and a\t👩‍💻 callback and 中文 characters\n",
            "- A list item that continues well past the first line even at 45 columns\n",
            "```diff\n+new\n-old\n```\n\n~~~tny-ui\n",
            "{\"id\":\"r\",\"title\":\"old\",\"progress\":25}\n",
            "{\"id\":\"r\",\"title\":\"new\",\"progress\":100}\n~~~\n",
            "Thanks\n> A quotation with a lot more words than expected."
        );
        let mut full = Canvas::default();
        full.update(text, true);
        for width in [12, 19, 34, 54, 96] {
            let mut rows = vec![];
            let mut stream = Stream::default();
            for (i, ch) in text.char_indices() {
                stream.push(&text[i..i + ch.len_utf8()]);
                let (now, live) = stream.frame(width);
                assert!(!live.join("").contains("\"progress\""));
                rows.extend(now);
                assert!(stream.frame(width).0.is_empty());
            }
            rows.extend(stream.finish(Some(text), width));
            assert_eq!(rows, full.render(width));
            assert!(stream.is_empty());
        }
    }

    #[test]
    fn final_suffix_and_interrupted_text_are_not_lost_or_duplicated() {
        let mut stream = Stream::default();
        stream.push("already printed\nstill");
        assert_eq!(
            stream.frame(80),
            (vec!["already printed".into()], vec!["still".into()])
        );
        assert_eq!(
            stream.finish(Some("already printed\nstill here"), 80),
            ["still here"]
        );
        stream.push("keep me");
        assert_eq!(stream.finish(None, 80), ["keep me"]);
        stream.push("temporary");
        assert_eq!(stream.finish(Some("replaced"), 80), ["replaced"]);
    }
}
