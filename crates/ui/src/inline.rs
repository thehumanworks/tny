use super::*;
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};

/// Keep styling out of the cell count. Each wrapped row is independently printable.
#[derive(Default)]
pub(crate) struct Text {
    plain: String,
    spans: Vec<(usize, String)>,
}

impl Text {
    pub fn literal(value: &str) -> Self {
        Self {
            plain: single(value),
            spans: vec![],
        }
    }

    pub fn parse(value: &str) -> Self {
        if !value.contains(['*', '_', '~', '[', '<', '&', '\x60', '\\']) {
            return Self::literal(value);
        }
        // A sentinel forces paragraph parsing even for cells beginning with
        // e.g. "#", "1." or indentation. The outer renderer owns block layout.
        let source = format!("x {}", single(value));
        let mut sentinel = true;
        let mut text = Self::default();
        let mut styles = Vec::new();
        let mut links = Vec::new();
        for event in Parser::new_ext(&source, Options::ENABLE_STRIKETHROUGH) {
            match event {
                Event::Start(Tag::Strong) => styles.push(BOLD),
                Event::Start(Tag::Emphasis) => styles.push("\x1b[3m"),
                Event::Start(Tag::Strikethrough) => styles.push("\x1b[9m"),
                Event::Start(
                    Tag::Link {
                        link_type,
                        dest_url,
                        ..
                    }
                    | Tag::Image {
                        link_type,
                        dest_url,
                        ..
                    },
                ) => {
                    styles.push("\x1b[4m");
                    styles.push(SKY);
                    links.push((text.plain.len(), link_type, dest_url));
                }
                Event::End(TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough) => {
                    styles.pop();
                }
                Event::End(TagEnd::Link | TagEnd::Image) => {
                    styles.pop();
                    styles.pop();
                    if let Some((start, kind, url)) = links.pop()
                        && !matches!(kind, LinkType::Autolink | LinkType::Email)
                        && !url.is_empty()
                        && text.plain[start..] != *url
                    {
                        text.push(&format!(" ({url})"), &[SOFT]);
                    }
                }
                Event::Text(s) => {
                    let s = if std::mem::take(&mut sentinel) {
                        s.strip_prefix("x ").unwrap_or(&s)
                    } else {
                        &s
                    };
                    text.push(s, &styles);
                }
                Event::Code(s) => {
                    styles.push(SKY);
                    text.push(&s, &styles);
                    styles.pop();
                }
                Event::InlineHtml(s) if matches!(s.as_ref(), "<br>" | "<br/>" | "<br />") => {
                    text.plain.push('\n')
                }
                Event::InlineHtml(s) | Event::Html(s) => text.push(&s, &styles),
                _ => {}
            }
        }
        text
    }

    fn push(&mut self, part: &str, style: &[&str]) {
        if !part.is_empty() {
            self.spans.push((
                self.plain.len(),
                style[style.len().saturating_sub(8)..].concat(),
            ));
            self.plain.push_str(&single(part));
        }
    }

    pub fn plain(&self) -> &str {
        &self.plain
    }

    pub fn width(&self) -> usize {
        self.plain
            .lines()
            .map(UnicodeWidthStr::width)
            .max()
            .unwrap_or(0)
    }

    pub fn rows(&self, width: usize, base: &str) -> Vec<String> {
        let mut offset = 0;
        let mut spans = self.spans.iter().peekable();
        let mut style = "";
        wrap(&self.plain, width)
            .into_iter()
            .map(|row| {
                let end = offset + row.len();
                let mut body = String::new();
                while offset < end {
                    while let Some((_, code)) = spans.next_if(|(start, _)| *start <= offset) {
                        style = code;
                    }
                    let next = spans.peek().map_or(end, |(n, _)| end.min(*n));
                    if !base.is_empty() || !style.is_empty() {
                        body.push_str(base);
                        body.push_str(style);
                        body.push_str(&self.plain[offset..next]);
                        body.push_str(CLEAR);
                    } else {
                        body.push_str(&self.plain[offset..next]);
                    }
                    offset = next;
                }
                if self.plain.as_bytes().get(offset) == Some(&b'\n') {
                    offset += 1;
                }
                body
            })
            .collect()
    }
}
