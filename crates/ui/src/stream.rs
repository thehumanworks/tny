use super::{grid::Grid, inline::Text, *};

#[derive(Default)]
struct Markdown {
    copy: Option<CopyBlocks>,
    code: Option<(String, String)>,
    continuation: Option<Prefix>,
    table: Option<Grid>,
    tasks: bool,
    ui: Option<card::LiveFence>,
    archived: std::collections::BTreeSet<String>,
    #[cfg(feature = "terminal")]
    marked: Marked,
}

// Track offsets into the original reply. A partly committed line may be
// rewrapped many times before its closing fence or the next block arrives.
#[derive(Default)]
struct CopyBlocks {
    start: Option<usize>,
    buttons: Vec<CopyButton>,
}

impl CopyBlocks {
    fn finish(&mut self, text: &str, end: usize, width: usize, rows: &mut Vec<String>) {
        let Some(start) = self.start.take() else {
            return;
        };
        let body = text[start..end].trim_end_matches(['\n', '\r']);
        if !body.trim().is_empty() {
            let (line, button) = CopyButton::footer(width, rows.len(), body);
            rows.push(line);
            self.buttons.push(button);
        }
    }
}

#[cfg(feature = "terminal")]
#[derive(Default)]
struct Marked {
    enabled: bool,
    held: bool,
    // The suffix length identifies a source position even if earlier
    // Markdown has already been committed or reflowed at another width.
    previews: std::collections::BTreeMap<usize, (usize, document::Document)>,
}

#[derive(Default)]
struct Prefix {
    first: String,
    rest: String,
    base: &'static str,
}

fn item(line: &str) -> Option<&str> {
    line.strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("+ "))
}

fn task(line: &str) -> Option<(&str, bool)> {
    if let Some(rest) = line.strip_prefix("[ ] ") {
        return Some((rest, false));
    }
    line.strip_prefix("[x] ")
        .or_else(|| line.strip_prefix("[X] "))
        .map(|s| (s, true))
}

fn block(line: &str, width: usize) -> (Prefix, &str) {
    let line = line.strip_suffix("  ").unwrap_or(line);
    let start = line.trim_start_matches(' ');
    let indent = line.len() - start.len();
    let indent = " ".repeat(indent.min(width.saturating_sub(6)));
    let bullet = |marker: &str, color| {
        let rest = " ".repeat(indent.len() + marker.width() + 1);
        Prefix {
            first: format!("{indent}{color}{marker} {CLEAR}"),
            rest,
            base: "",
        }
    };
    if let Some(t) = item(start) {
        if let Some((label, checked)) = task(t) {
            return (
                if checked {
                    bullet("☑", MINT)
                } else {
                    bullet("☐", SKY)
                },
                label,
            );
        }
        return (bullet("•", MINT), t);
    }
    let number = start.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&number)
        && number + indent.len() + 4 <= width
        && let Some(t) = start[number..]
            .strip_prefix(". ")
            .or_else(|| start[number..].strip_prefix(") "))
    {
        return (bullet(&start[..number + 1], MINT), t);
    }
    if start.starts_with('>') && (start.len() == 1 || start.starts_with("> ")) {
        let bar = format!("{indent}{FAINT}▎ {CLEAR}");
        return (
            Prefix {
                first: bar.clone(),
                rest: bar,
                base: SOFT,
            },
            start[1..].trim_start(),
        );
    }
    let heading = start.trim_start_matches('#');
    let level = start.len() - heading.len();
    if (1..=6).contains(&level) && heading.starts_with(' ') {
        return (
            Prefix {
                first: if level <= 2 {
                    format!("{MINT}▎{CLEAR}")
                } else {
                    " ".into()
                },
                rest: " ".into(),
                base: if level <= 2 { BOLD } else { SKY },
            },
            heading.trim(),
        );
    }
    (Prefix::default(), line)
}

pub(crate) fn fence(line: &str) -> Option<(&str, &str)> {
    let s = line.trim_start();
    let c = s.chars().next()?;
    if !matches!(c, '\x60' | '~') {
        return None;
    }
    let rest = s.trim_start_matches(c);
    let n = s.len() - rest.len();
    (n >= 3).then(|| (&s[..n], rest.trim()))
}

fn rule(line: &str) -> bool {
    let line = line.trim();
    let Some(c @ ('-' | '*' | '_')) = line.chars().next() else {
        return false;
    };
    line.chars().all(|v| v == c || v == ' ') && line.matches(c).count() >= 3
}

impl Markdown {
    fn code_marker(&mut self, line: &str, width: usize, finished: bool) -> Option<String> {
        let (marker, lang) = fence(line)?;
        if let Some((open, _)) = &self.code {
            if !marker.starts_with(open) || !lang.is_empty() {
                return None;
            }
            if finished {
                self.code = None;
            }
            return Some(format!("{FAINT}╰──{CLEAR}"));
        }
        let label = clip(lang, width.saturating_sub(4));
        if finished {
            self.code = Some((marker.into(), label.clone()));
        }
        Some(format!("{FAINT}╭─ {SOFT}{label}{CLEAR}"))
    }

    fn line(
        &mut self,
        line: &str,
        width: usize,
        finished: bool,
        out: &mut Vec<String>,
        live: &mut Vec<String>,
    ) -> String {
        let mut emit = |rows: Vec<String>| {
            if finished {
                out.extend(rows);
                String::new()
            } else {
                live.extend(rows);
                line.into()
            }
        };
        if self.continuation.is_none() {
            if let Some(row) = self.code_marker(line, width, finished) {
                return emit(vec![row]);
            }
            if self.code.is_none() && rule(line) {
                return emit(vec![format!("{FAINT}{}{CLEAR}", "─".repeat(width))]);
            }
        }

        let continuing = self.continuation.is_some();
        let (prefix, content) = if let Some(prefix) = self.continuation.take() {
            (prefix, line)
        } else if let Some((_, lang)) = &self.code {
            let base = match (lang.as_str(), line.chars().next()) {
                ("diff", Some('+')) => MINT,
                ("diff", Some('-')) => ROSE,
                _ => INK,
            };
            let marker = format!("{FAINT}│ {CLEAR}");
            (
                Prefix {
                    first: marker.clone(),
                    rest: marker,
                    base,
                },
                line,
            )
        } else {
            block(line, width)
        };
        let available = width.saturating_sub(cells(&prefix.first));
        let body = content.replace('\t', "    ");
        let text = if self.code.is_none() {
            Text::parse(&body)
        } else {
            Text::literal(&body)
        };
        let mut rows = text.rows(available, prefix.base);
        let mut stable = rows.len();
        let mut tail = String::new();
        if !finished {
            // The last word or grapheme can still move by one line. Split a
            // styled paragraph only where the suffix is still source text.
            stable = rows.len().saturating_sub(2);
            if stable != 0 {
                tail = wrap(text.plain(), available)[stable..].concat();
                if self.code.is_none()
                    && (item(line.trim_start()).and_then(task).is_some()
                        || !body.ends_with(&tail)
                        || text.plain().contains(['*', '~', '[', '\x60', '|'])
                        || text.plain().contains(" _")
                        || text.plain().starts_with('_'))
                {
                    stable = 0;
                }
            }
        }
        for (i, row) in rows.iter_mut().enumerate() {
            row.insert_str(0, if i == 0 { &prefix.first } else { &prefix.rest });
        }
        live.extend(rows.drain(stable..));
        out.extend(rows);
        if !finished {
            if stable == 0 {
                if continuing {
                    self.continuation = Some(prefix);
                }
                return line.to_owned();
            }
            self.continuation = Some(Prefix {
                first: prefix.rest.clone(),
                ..prefix
            });
        }
        tail
    }
}

pub fn markdown(text: &str, width: usize) -> Vec<String> {
    let mut md = Markdown::default();
    md.render(text, text, width.clamp(8, 4096), true, None).0
}

pub(crate) fn framed_markdown(text: &str, width: usize) -> Layout {
    let mut md = Markdown {
        copy: Some(CopyBlocks::default()),
        ..Markdown::default()
    };
    let rows = md.render(text, text, width, true, None).0;
    Layout {
        rows,
        copies: md.copy.unwrap().buttons,
        ..Layout::default()
    }
}

#[derive(Default)]
pub struct Stream {
    pub card: Canvas,
    // Until controls appear, static cards belong to frame().1 alone.
    // They can still be replaced by a later fence with the same ID.
    display: Canvas,
    md: Markdown,
    pending: String,
    source: String,
    received: usize,
}

impl Stream {
    /// Opt into frame buttons for a host that handles physical copy clicks.
    pub fn with_copy() -> Self {
        let mut stream = Self::default();
        stream.md.copy = Some(CopyBlocks::default());
        stream
    }

    /// Take the buttons for the permanent rows returned by the last render.
    pub fn take_copies(&mut self) -> Vec<CopyButton> {
        self.md
            .copy
            .as_mut()
            .map_or_else(Vec::new, |c| std::mem::take(&mut c.buttons))
    }

    pub fn is_empty(&self) -> bool {
        self.source.is_empty()
    }

    pub fn push(&mut self, delta: &str) {
        self.source.push_str(delta);
    }

    /// Move the current controls into history after a human sends their draft.
    /// A late continuation cannot reopen them in the same response. Unrelated
    /// cards and subsequent responses can still present new controls.
    pub fn take_card(&mut self) -> Canvas {
        let card = std::mem::take(&mut self.card);
        if !self.is_empty() {
            self.md
                .archived
                .extend(card.control_ids().map(str::to_owned));
        }
        card
    }

    /// Newly permanent rows and the editable tail for this frame.
    pub fn frame(&mut self, width: usize) -> (Vec<String>, Vec<String>) {
        self.render(width, false)
    }

    /// Like [Stream::frame], but hold a possible tny-md fence until the
    /// complete reply can establish its exact Markdown context.
    #[cfg(feature = "terminal")]
    pub fn marked_frame(&mut self, width: usize) -> (Vec<String>, Vec<String>) {
        self.md.marked.enabled = true;
        if self.md.marked.held {
            return (Vec::new(), self.display.render(width));
        }
        self.frame(width)
    }

    /// Render complete documents in source order. Only a trusted host may
    /// bind an occurrence to input. An interruption yields no live reviews.
    #[cfg(feature = "terminal")]
    pub fn finish_marked(
        &mut self,
        answer: Option<&str>,
        width: usize,
    ) -> (Vec<String>, Vec<document::Document>) {
        let source = answer.unwrap_or(&self.source);
        let mut documents = Vec::new();
        if source.contains("tny-md") {
            for fence in document::fences(source) {
                if let Ok(doc) = document::parse(&fence.source) {
                    self.md.marked.previews.insert(
                        source.len() - fence.range.start,
                        (fence.range.len(), doc.clone()),
                    );
                    if answer.is_some() {
                        documents.push(doc);
                    }
                }
            }
        }
        (self.finish(answer, width), documents)
    }

    /// Flush only the unwritten suffix. A Lua controller can replace a reply.
    pub fn finish(&mut self, answer: Option<&str>, width: usize) -> Vec<String> {
        let mut stream = std::mem::take(self);
        if let Some(answer) = answer {
            if let Some(suffix) = answer.strip_prefix(&stream.source) {
                stream.push(suffix);
            } else {
                let mut replacement = Self::default();
                replacement.md.copy = stream.md.copy.map(|_| CopyBlocks::default());
                replacement.md.archived = stream.md.archived;
                #[cfg(feature = "terminal")]
                {
                    replacement.md.marked = stream.md.marked;
                }
                replacement.push(answer);
                let rows = replacement.render(width, true).0;
                self.md.copy = replacement.md.copy;
                stream.card.replace_from(replacement.card);
                self.card = stream.card;
                return rows;
            }
        }
        let rows = stream.render(width, true).0;
        self.md.copy = stream.md.copy;
        self.card = stream.card;
        rows
    }

    fn render(&mut self, width: usize, done: bool) -> (Vec<String>, Vec<String>) {
        self.pending.push_str(&self.source[self.received..]);
        self.received = self.source.len();
        if self.display.has_blocks() {
            self.card.take_display(&mut self.display);
        }
        let (mut out, mut live, tail) = self.md.render(
            &self.pending,
            &self.source,
            width.clamp(12, 4096),
            done,
            Some(&mut self.card),
        );
        if self.card.has_blocks() && self.card.controls() == 0 {
            self.display.take_display(&mut self.card);
            if done {
                if let Some(copy) = &mut self.md.copy {
                    let mut view = self.display.chat_copyable(width, usize::MAX, 0);
                    for button in &mut view.copies {
                        button.row += out.len();
                    }
                    copy.buttons.extend(view.copies);
                    out.extend(view.rows);
                } else {
                    out.extend(self.display.render(width));
                }
            } else {
                live.splice(0..0, self.display.render(width));
            }
        }
        self.pending = tail;
        (out, live)
    }
}

impl Markdown {
    fn render(
        &mut self,
        mut rest: &str,
        source: &str,
        width: usize,
        done: bool,
        mut cards: Option<&mut Canvas>,
    ) -> (Vec<String>, Vec<String>, String) {
        let mut out = vec![];
        if let Some(copy) = &mut self.copy {
            copy.buttons.clear();
        }
        let mut live = vec![];
        let mut tail = String::new();
        while !rest.is_empty() {
            let (line, after) = rest
                .split_once('\n')
                .map_or((rest, None), |(s, r)| (s, Some(r)));
            let line = line.strip_suffix('\r').unwrap_or(line);
            let complete = after.is_some() || done;
            if let (Some(ui), Some(active)) = (&mut self.ui, cards.as_deref_mut()) {
                if complete
                    && fence(line).is_some_and(|(close, lang)| {
                        close.starts_with(&ui.marker) && lang.is_empty()
                    })
                {
                    ui.reject(active);
                    self.ui = None;
                } else {
                    ui.line(line, complete, active, &self.archived);
                }
                if !complete {
                    tail = rest.into();
                    break;
                }
                rest = after.unwrap_or_default();
                continue;
            }
            let plain = self.code.is_none() && self.continuation.is_none();
            let offset = source.len().saturating_sub(rest.len());
            if let Some(active) = cards.as_deref_mut() {
                let append = complete && std::mem::take(&mut self.tasks);
                #[cfg(feature = "terminal")]
                {
                    if !done
                        && self.marked.enabled
                        && plain
                        && matches!(fence(line), Some((_, "tny-md")))
                    {
                        self.marked.held = true;
                        tail = rest.into();
                        break;
                    }
                    if let Some((n, doc)) = self.marked.previews.remove(&rest.len()) {
                        if let Some(copy) = &mut self.copy {
                            copy.finish(source, offset, width, &mut out);
                        }
                        self.table = None;
                        active.preview(doc);
                        rest = &rest[n..];
                        continue;
                    }
                }
                if complete
                    && plain
                    && let Some((label, checked)) = item(line.trim_start()).and_then(task)
                    && active.task(label, checked, append)
                {
                    if let Some(copy) = &mut self.copy {
                        copy.finish(source, offset, width, &mut out);
                    }
                    self.table = None;
                    self.tasks = true;
                    rest = after.unwrap_or_default();
                    continue;
                }
                if plain && let Some((marker, "tny-ui")) = fence(line) {
                    if !complete {
                        tail = rest.into();
                        break;
                    }
                    self.table = None;
                    if let Some(copy) = &mut self.copy {
                        copy.finish(source, offset, width, &mut out);
                    }
                    self.ui = Some(card::LiveFence::new(marker));
                    rest = after.unwrap_or_default();
                    continue;
                }
                if active.has_blocks() {
                    // Preserve Markdown verbatim after a card. Only track
                    // fences here so code examples cannot become controls.
                    if !complete {
                        tail = rest.into();
                        live.extend(markdown(line, width));
                        break;
                    }
                    self.code_marker(line, width, true);
                    let next = after.unwrap_or_default();
                    active.append_prose(&rest[..rest.len() - next.len()]);
                    rest = next;
                    continue;
                }
            }
            if let Some(grid) = &mut self.table {
                // A bare first column may span many lines before its first
                // delimiter arrives. Keep it in the grid until the row ends.
                if (line.contains('|') || !complete) && fence(line).is_none() {
                    grid.resize(width);
                    if let Some(next) = after {
                        out.extend(grid.body(line));
                        rest = next;
                        continue;
                    }
                    if done {
                        out.extend(grid.body(line));
                    } else {
                        live.extend(grid.body(line));
                        tail = rest.into();
                    }
                    break;
                }
                if complete {
                    self.table = None;
                    if let Some(copy) = &mut self.copy {
                        copy.finish(source, offset, width, &mut out);
                    }
                }
            }
            if plain
                && line.contains('|')
                && let Some(next) = after
            {
                let (rule, body) = next
                    .split_once('\n')
                    .map_or((next, None), |(s, r)| (s, Some(r)));
                if !done
                    && body.is_none()
                    && rule
                        .chars()
                        .all(|c| c.is_whitespace() || matches!(c, '-' | ':' | '|'))
                {
                    if let Some(grid) = Grid::markdown(line, rule, width) {
                        live.extend(grid.header());
                    } else {
                        self.line(line, width, true, &mut live, &mut vec![]);
                    }
                    tail = rest.into();
                    break;
                }
                if let Some(grid) = Grid::markdown(line, rule, width) {
                    if let Some(copy) = &mut self.copy {
                        copy.finish(source, offset, width, &mut out);
                        copy.start = Some(offset);
                    }
                    out.extend(grid.header());
                    self.table = Some(grid);
                    rest = body.unwrap_or_default();
                    continue;
                }
            }
            let was_code = self.code.is_some();
            if let Some(copy) = &mut self.copy
                && plain
                && !line.trim().is_empty()
            {
                if fence(line).is_some() {
                    copy.finish(source, offset, width, &mut out);
                } else {
                    copy.start.get_or_insert(offset);
                }
            }
            let pending = self.line(line, width, complete, &mut out, &mut live);
            if let Some(copy) = &mut self.copy
                && complete
            {
                if !was_code && self.code.is_some() {
                    copy.start = Some(source.len() - after.unwrap_or_default().len());
                } else if was_code && self.code.is_none() {
                    out.pop();
                    copy.finish(source, offset, width, &mut out);
                }
            }
            let Some(next) = after else {
                if !complete {
                    tail = pending;
                }
                break;
            };
            rest = next;
        }
        if done && let Some(copy) = &mut self.copy {
            copy.finish(source, source.len(), width, &mut out);
        }
        (out, live, tail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_preserves_source_across_stream_boundaries() {
        let prose = "A long **paragraph** with a wide 界 character";
        let code = "  let café = 42;\n\tprintln!(\"hello\");";
        let table = "| Name | Value |\n| --- | --- |\n| a | 10 |";
        let answer = format!("{prose}\n~~~rust\n{code}\n~~~\n{table}\n\nDone");
        for (at, _) in answer.char_indices() {
            let mut stream = Stream::with_copy();
            stream.push(&answer[..at]);
            let (first, _) = stream.frame(16);
            let mut buttons = stream.take_copies();
            for b in &buttons {
                assert!(first[b.row].contains(CopyButton::LABEL));
            }
            stream.push(&answer[at..]);
            let last = stream.finish(None, 25);
            let remaining = stream.take_copies();
            for b in &remaining {
                assert!(last[b.row].contains(CopyButton::LABEL));
            }
            buttons.extend(remaining);
            let texts: Vec<&str> = buttons.iter().map(|b| b.text.as_ref()).collect();
            assert_eq!(texts, [prose, code, table, "Done"], "split at {at}");
        }
    }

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

#[test]
fn markdown_can_supply_controls_without_a_card_and_never_from_code() {
    let source = "Coverage | Tests\n:---|---:\nunit | 62.5%\nuntouched | 2026\n\n- [ ] **Lint**\n- [x] Build\n\n\x60\x60\x60\x60md\n~~~tny-ui\n{\"id\":\"bad\",\"choices\":[[\"wrong\",\"do not draft\"]]}\n~~~\n- [ ] Example\n\x60\x60\x60\x60\n";
    let mut stream = Stream::default();
    let mut rows = vec![];
    for c in source.chars() {
        stream.push(&c.to_string());
        rows.extend(stream.frame(47).0);
    }
    rows.extend(stream.finish(Some(source), 47));
    assert!(
        rows.iter()
            .any(|row| row.contains("62.5%") && row.contains("━"))
    );
    assert!(
        rows.iter()
            .any(|row| row.contains("2026") && !row.contains('━'))
    );
    rows.extend(stream.card.render(47));
    assert!(rows.iter().any(|row| row.contains("- [ ] Example")));
    assert_eq!(stream.card.controls(), 2);
    let live = stream.card.layout(47, 12);
    assert!(live.rows[1].contains("☐ Lint"));
    assert_eq!(
        stream.card.touch(live.hits[0], 5, false).as_deref(),
        Some("Lint, Build")
    );
    assert!(stream.card.render(47)[1].contains("☑ Lint"));
}

#[test]
fn interactive_stream_replaces_live_controls_and_preserves_edits() {
    let mut stream = Stream::default();
    let start = "~~~tny-ui\n{\"id\":\"work\",\"title\":\"Initial\",\"slider\":{\"name\":\"Work\",\"min\":1,\"max\":8,\"value\":2}}\n";
    stream.push(start);
    let (stable, live) = stream.frame(48);
    assert!(stable.is_empty() && live.is_empty());
    let hit = stream.card.layout(48, 10).hits[0];
    assert_eq!(
        stream.card.touch(hit, 45, false).as_deref(),
        Some("Work = 8")
    );
    stream.push(&format!(
        "{}~~~\n",
        start
            .lines()
            .nth(1)
            .unwrap()
            .replace("Initial", "Updated")
            .replace("\"max\":8", "\"max\":6")
            + "\n"
    ));
    assert!(stream.finish(None, 48).is_empty());
    let view = stream.card.render(48).join("\n");
    assert!(view.contains("Updated") && !view.contains("Initial") && view.contains("‹ 6 ›"));
}

#[test]
fn finished_progress_retires_the_live_controls_for_the_same_id() {
    let mut s = Stream::default();
    s.push("~~~tny-ui\n{\"id\":\"batch\",\"choices\":[[\"Stop\",\"Interrupt\"]]}\n");
    s.frame(42);
    s.card.focus();
    assert!(s.card.focused());
    s.push("{\"id\":\"batch\",\"progress\":100}\n~~~\n");
    assert!(s.finish(None, 42).join("").contains("100%"));
    assert_eq!(s.card.controls(), 0);
    assert!(!s.card.focused());
}
