use super::{Fence, MAX_SOURCE};
use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag};
use std::ops::Range;

/// Pulldown's fenced blocks include unclosed blocks at EOF. Check the original
/// delimiters too, and require the literal language name (no entity escapes).
fn candidate(source: &str, range: Range<usize>) -> Option<Fence> {
    let (open, rest) = source[range.clone()].split_once('\n')?;
    let marker = open.chars().next()?;
    let info = open.trim_start_matches(marker);
    let runs = open.len() - info.len();
    if info.trim_matches([' ', '\t', '\r']) != "tny-md" {
        return None;
    }
    let (body, close) = rest.rsplit_once('\n')?;
    let close = close.trim_end_matches([' ', '\t', '\r']);
    let run = close.trim_start_matches(' ');
    if close.len() - run.len() > 3
        || run.len() < runs
        || !run.bytes().all(|b| b == marker as u8)
        || body.len() + 1 > MAX_SOURCE
    {
        return None;
    }

    let start = source[..range.start].rfind('\n').map_or(0, |i| i + 1);
    if !source[start..range.start].bytes().all(|b| b == b' ') {
        return None;
    }
    let suffix = &source[range.end..];
    let end = range.end
        + if suffix.starts_with("\r\n") {
            2
        } else {
            usize::from(suffix.starts_with('\n'))
        };
    Some(Fence {
        range: start..end,
        source: rest[..body.len() + 1].to_owned(),
    })
}

pub(super) fn fences(source: &str) -> Vec<Fence> {
    let mut found = Vec::new();
    let mut depth = 0;
    for (event, range) in Parser::new(source).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0
                    && matches!(tag, Tag::CodeBlock(CodeBlockKind::Fenced(_)))
                    && let Some(block) = candidate(source, range)
                {
                    found.push(block);
                }
                depth += 1;
            }
            Event::End(_) => depth -= 1,
            _ => {}
        }
    }
    found
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Context {
    Prose,
    Indented,
    Code,
    Ambiguous,
}

// A possible list prefix, including nested quotes and ordered markers. Be
// conservative about spacing here: CommonMark's tab stops and interruption
// rules depend on containers that are absent in the layout-normalized view.
fn list_fence(line: &str) -> bool {
    let marker = line.trim_start_matches(|c: char| {
        c.is_ascii_digit() || matches!(c, ' ' | '\t' | '>' | '-' | '+' | '*' | '.' | ')')
    });
    marker.len() != line.len()
        && (marker.starts_with("~~~")
            || (marker.starts_with("```") && !marker.trim_start_matches('`').contains('`')))
}

// Measure the original ASCII container prefix, including four-column tab
// stops. A marker at least four columns past the opener cannot close it.
fn overindented_close(source: &str, block: &str, offsets: &[usize]) -> bool {
    let Some((_, last)) = block.rsplit_once('\n') else {
        return false;
    };
    let closing = last.trim_start_matches([' ', '\t', '>']);
    let run = closing.trim_end_matches([' ', '\t']);
    if run.len() < 3 || !run.bytes().all(|b| b == block.as_bytes()[0]) {
        return false;
    }
    let column = |pos: usize| {
        let line = source[..pos].rsplit('\n').next().unwrap_or_default();
        line.bytes().fold(0, |col, b| match b {
            b'\t' => col + (4 - col % 4),
            _ => col + 1,
        })
    };
    column(offsets[block.len() - closing.len()]) >= column(offsets[0]) + 4
}

/// UI tags must not start HTML blocks, which would swallow adjacent code
/// examples. Hide '<' without changing byte offsets for Markdown's code parser.
pub(super) fn literals(body: &str) -> Vec<Context> {
    let mut literal = vec![Context::Prose; body.len()];
    if !body.contains('<') {
        return literal;
    }
    let mut masked = body.replace('<', "x");
    // Backticks inside an attribute belong to the value. If allowed to open
    // a Markdown span, one could consume the next example's opening backtick
    // and turn the quoted example into a live button.
    for (at, _) in body.match_indices('<') {
        let tail = &body[at + 1..];
        if !tail.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) {
            continue;
        }
        if let Some(end) = tail.find(['<', '>'])
            && tail.as_bytes()[end] == b'>'
        {
            for (offset, _) in tail[..end].match_indices('`') {
                let i = at + 1 + offset;
                masked.replace_range(i..i + 1, "x");
            }
        }
    }
    // An indented Markdown block is ambiguous at the root. Within layouts,
    // indentation is formatting, even after a blank line or a heading.
    let mut openers = Vec::new();
    for (event, range) in Parser::new(&masked).into_offset_iter() {
        match event {
            Event::Code(_) => literal[range].fill(Context::Code),
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(_))) => {
                openers.push(range.start);
                literal[range].fill(Context::Code);
            }
            Event::Start(Tag::CodeBlock(CodeBlockKind::Indented)) => {
                literal[range].fill(Context::Indented);
            }
            _ => {}
        }
    }

    // CommonMark stops looking for spans and fences inside indented blocks.
    // Parse again without layout whitespace. Keep a byte map so tabs, Unicode
    // and every character of the original Markdown and diagnostics survive.
    let mut flat = String::with_capacity(body.len());
    let mut offsets = Vec::with_capacity(body.len());
    let mut openers = openers.into_iter().peekable();
    let mut uncertain = Vec::new();
    let mut end = 0;
    for line in masked.split_inclusive('\n') {
        end += line.len();
        // Remove a list marker from the opening line along with the
        // continuation indentation. Otherwise the closing fence starts a
        // new code block in the normalized Markdown.
        let mut text = if let Some(start) = openers.next_if(|&start| start < end) {
            &masked[start..end]
        } else {
            line.trim_start_matches([' ', '\t'])
        };
        while let Some(quoted) = text.strip_prefix('>') {
            text = quoted.trim_start_matches([' ', '\t']);
        }
        // Keep the quote depth. Inside a fenced example a quoted marker
        // is literal and must not be promoted to the closing delimiter.
        let start = end - line.len();
        for (index, _) in masked[start..end - text.len()].match_indices('>') {
            flat.push('>');
            offsets.push(start + index);
        }
        // Never strip list markers discovered only after dedenting. They
        // may be literal lines inside a larger example.
        if list_fence(text) {
            uncertain.push(end - text.len());
        }
        flat.push_str(text);
        offsets.extend(end - text.len()..end);
    }
    if flat.len() == masked.len() {
        // Any remaining indented block is inside a Markdown list.
        for item in &mut literal {
            if *item == Context::Indented {
                *item = Context::Ambiguous;
            }
        }
    } else {
        // Require the two passes to agree about code boundaries in both
        // directions. Only an indented block needs the second pass to
        // decide whether it contains a span, a fence or a live component.
        for item in &mut literal {
            if *item == Context::Code {
                *item = Context::Ambiguous;
            }
        }
        for (event, range) in Parser::new(&flat).into_offset_iter() {
            let context = match event {
                Event::Code(_) => Context::Code,
                Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(_))) => {
                    // A false close reverses the meaning of later delimiters.
                    // Reject subsequent tags instead of hiding a required field
                    // or promoting a literal example to a control.
                    if overindented_close(&masked, &flat[range.clone()], &offsets[range.clone()]) {
                        literal[offsets[range.start]..].fill(Context::Ambiguous);
                        break;
                    }
                    Context::Code
                }
                // A further indentation level belonging to a Markdown list or
                // quote has no unambiguous component interpretation.
                Event::Start(Tag::CodeBlock(CodeBlockKind::Indented)) => Context::Ambiguous,
                _ => continue,
            };
            for &offset in &offsets[range] {
                literal[offset] = match (literal[offset], context) {
                    (Context::Prose, Context::Code) => Context::Ambiguous,
                    _ => context,
                };
            }
        }
    }
    // A marker covered by an existing code range is literal. Outside one,
    // its continuation indentation is gone and closing fences can be paired
    // backwards. No subsequent component boundary is trustworthy in that case.
    if let Some(at) = uncertain
        .into_iter()
        .find(|&at| literal[at] != Context::Code)
    {
        literal[at..].fill(Context::Ambiguous);
    }
    literal
}
