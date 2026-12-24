use super::components::{COMPONENTS, Component, Content};
use super::*;
use std::collections::BTreeSet;

const HEADER: &str = "---\ntny: 1\n---";
const SPACE: [char; 3] = [' ', '\t', '\n'];

pub(super) fn compile(raw: &str, header: bool) -> Result<Document, Diagnostic> {
    if raw.len() > MAX_SOURCE {
        return Err(Diagnostic::at(
            raw,
            0,
            "T120",
            "Use at most 16,384 UTF-8 bytes per document.",
        ));
    }
    let source = raw.replace("\r\n", "\n");
    if let Some(at) = source.find(|c| !matches!(c, '\n' | '\t') && !safe_char(c)) {
        return Err(Diagnostic::at(
            &source,
            at,
            "T110",
            "Remove terminal controls, direction marks and special line separators.",
        ));
    }

    let body = if let Some(rest) = source.strip_prefix(HEADER)
        && (rest.is_empty() || rest.starts_with('\n'))
    {
        rest.strip_prefix('\n').unwrap_or(rest)
    } else if header || source.starts_with("---\n") {
        let at = if source.starts_with("---\n") { 4 } else { 0 };
        return Err(Diagnostic::at(
            &source,
            at,
            "T100",
            "Start with three lines containing ---, tny: 1 and ---.",
        ));
    } else {
        &source
    };
    let start = source.len() - body.len();
    let mut parser = Parser {
        source: &source,
        pos: start,
        start,
        literal: markdown::literals(body),
        parents: Vec::new(),
        count: 0,
        form_id: None,
        standalone: None,
        ids: BTreeSet::new(),
        fields: BTreeMap::new(),
        bindings: Vec::new(),
    };
    let nodes = parser.sequence(start)?;
    if nodes.is_empty() {
        return Err(parser.error(start, "T111", "Add text or a component."));
    }
    parser.finish()?;
    Ok(Document {
        snapshot: None,
        version: 1,
        form_id: parser.form_id.unwrap_or_else(|| "reply".to_owned()),
        nodes,
    })
}

struct Parser<'a> {
    source: &'a str,
    pos: usize,
    start: usize,
    literal: Vec<markdown::Context>,
    parents: Vec<Kind>,
    count: usize,
    form_id: Option<String>,
    standalone: Option<usize>,
    ids: BTreeSet<String>,
    fields: BTreeMap<String, Kind>,
    bindings: Vec<(usize, Kind, String)>,
}

impl<'a> Parser<'a> {
    fn error(&self, pos: usize, code: &str, message: impl Into<String>) -> Diagnostic {
        Diagnostic::at(self.source, pos, code, message)
    }

    fn rest(&self) -> &'a str {
        &self.source[self.pos..]
    }

    fn spaces(&mut self) -> bool {
        let old = self.pos;
        self.pos = self.source.len() - self.rest().trim_start_matches(SPACE).len();
        self.pos != old
    }

    fn take(&mut self, s: &str) -> bool {
        if self.rest().starts_with(s) {
            self.pos += s.len();
            true
        } else {
            false
        }
    }

    fn name(&mut self) -> &'a str {
        let at = self.pos;
        self.pos += self
            .rest()
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
            .count();
        &self.source[at..self.pos]
    }

    /// Keep comparisons, escaped brackets and Markdown autolinks as prose.
    fn prose(&mut self) -> &'a str {
        let at = self.pos;
        while let Some(i) = self.rest().find('<') {
            self.pos += i;
            let tail = &self.rest()[1..];
            let escaped = self.source[..self.pos]
                .bytes()
                .rev()
                .take_while(|b| *b == b'\\')
                .count()
                % 2
                != 0;
            let tag = tail
                .as_bytes()
                .first()
                .is_some_and(|b| b.is_ascii_alphabetic() || b"/!?".contains(b));
            if tag
                && !escaped
                && self.literal[self.pos - self.start] != markdown::Context::Code
                && !autolink(tail)
            {
                return &self.source[at..self.pos];
            }
            self.pos += 1;
        }
        self.pos = self.source.len();
        &self.source[at..]
    }

    fn reserve(&mut self, at: usize) -> Result<(), Diagnostic> {
        if self.count == 256 || self.parents.len() == 12 {
            return Err(self.error(
                at,
                "T120",
                "Use at most 256 nodes and 12 levels of nesting.",
            ));
        }
        self.count += 1;
        Ok(())
    }

    fn sequence(&mut self, opened: usize) -> Result<Vec<Node>, Diagnostic> {
        let mut nodes = Vec::new();
        loop {
            let at = self.pos;
            let text = self.prose();
            if !text.trim().is_empty() {
                if self.parents.last() == Some(&Kind::Choice) {
                    return Err(self.error(at, "T114", "Put each choice label inside <option>."));
                }
                self.reserve(at)?;
                nodes.push(Node {
                    kind: Kind::Markdown,
                    text: text.to_owned(),
                    children: Vec::new(),
                    attrs: BTreeMap::new(),
                });
            }
            if self.rest().is_empty() || self.rest().starts_with("</") {
                if let Some(&parent) = self.parents.last() {
                    self.close(parent, opened)?;
                } else if !self.rest().is_empty() {
                    return Err(self.error(self.pos, "T101", "Remove the unmatched closing tag."));
                }
                return Ok(nodes);
            }
            nodes.push(self.element()?);
        }
    }

    fn close(&mut self, kind: Kind, opened: usize) -> Result<(), Diagnostic> {
        let at = self.pos;
        if self.take("</") && self.name() == kind.as_str() {
            self.spaces();
            if self.take(">") {
                return Ok(());
            }
        }
        Err(self.error(
            if at == self.source.len() { opened } else { at },
            "T101",
            format!("Close <{}> with </{}>.", kind.as_str(), kind.as_str()),
        ))
    }

    fn element(&mut self) -> Result<Node, Diagnostic> {
        let at = self.pos;
        self.reserve(at)?;
        let context = self.literal[at - self.start];
        if context == markdown::Context::Ambiguous
            || (context == markdown::Context::Indented && self.parents.is_empty())
        {
            return Err(self.error(at, "T109", "Move the component to the left margin or put this example in a Markdown code span or fence."));
        }
        self.pos += 1; // '<'
        let name = self.name();
        let spec = COMPONENTS
            .iter()
            .find(|c| c.tag.as_str() == name)
            .ok_or_else(|| {
                self.error(
                    at,
                    "T101",
                    "Use a registered component or quote the example as Markdown code.",
                )
            })?;
        let mut node = Node {
            kind: spec.tag,
            attrs: self.attributes(spec)?,
            children: Vec::new(),
            text: String::new(),
        };
        self.validate(at, &node)?;
        match spec.kind {
            Content::Leaf => {}
            Content::Label => {
                let text = self.prose();
                if text.trim().is_empty() || !safe_text(text) || !self.rest().starts_with("</") {
                    return Err(self.error(
                        at,
                        "T112",
                        "Use a single line of plain text as the label and close its tag.",
                    ));
                }
                if text.len() > MAX_LABEL {
                    return Err(self.error(at, "T120", "Keep the label within 512 UTF-8 bytes."));
                }
                node.text = text.trim().to_owned();
                self.close(spec.tag, at)?;
            }
            Content::Container => {
                self.parents.push(spec.tag);
                node.children = self.sequence(at)?;
                self.parents.pop();
                if spec.tag == Kind::Choice {
                    let options: BTreeSet<_> = node
                        .children
                        .iter()
                        .filter_map(|n| n.attr("value"))
                        .collect();
                    if options.is_empty() || options.len() != node.children.len() {
                        return Err(self.error(at, "T113", "Add options with unique values."));
                    }
                    if node.attr("value").is_some_and(|v| !options.contains(v)) {
                        return Err(self.error(
                            at,
                            "T113",
                            "Select a value from this choice's options or omit the default.",
                        ));
                    }
                }
            }
        }
        Ok(node)
    }

    fn attributes(&mut self, spec: &Component) -> Result<BTreeMap<String, String>, Diagnostic> {
        let mut attrs = BTreeMap::new();
        loop {
            let gap = self.spaces();
            let leaf = self.take("/>");
            if leaf || self.take(">") {
                if leaf != (spec.kind == Content::Leaf) {
                    return Err(self.error(
                        self.pos - 1,
                        "T101",
                        if leaf {
                            "Use a separate closing tag."
                        } else {
                            "Close this tag with />."
                        },
                    ));
                }
                return Ok(attrs);
            }
            let at = self.pos;
            let key = self.name();
            if !gap || key.is_empty() {
                return Err(self.error(
                    at,
                    "T106",
                    "Separate attributes with spaces and close the tag.",
                ));
            }
            if !spec.attributes.contains(&key) {
                return Err(self.error(
                    at,
                    "T106",
                    format!(
                        "Remove this unknown attribute from <{}>.",
                        spec.tag.as_str()
                    ),
                ));
            }
            if attrs.contains_key(key) {
                return Err(self.error(
                    at,
                    "T104",
                    format!("Remove the duplicate {key} attribute."),
                ));
            }
            let value = if matches!(key, "checked" | "required") {
                if self.rest().trim_start_matches(SPACE).starts_with('=') {
                    return Err(self.error(at, "T106", format!("Write {key} as a bare flag.")));
                }
                "true"
            } else {
                self.spaces();
                if !self.take("=") {
                    return Err(self.error(
                        at,
                        "T106",
                        format!("Give {key} a double-quoted value."),
                    ));
                }
                self.spaces();
                let quoted = self.take("\"");
                let Some((value, _)) = self.rest().split_once('"') else {
                    return Err(self.error(at, "T106", "Close the double-quoted value."));
                };
                if !quoted || value.contains(['<', '>']) || !safe_text(value) {
                    return Err(self.error(
                        at,
                        "T106",
                        "Use double quotes and a single line without angle brackets.",
                    ));
                }
                self.pos += value.len() + 1;
                value
            };
            attrs.insert(key.to_owned(), value.to_owned());
        }
    }
}

fn autolink(tail: &str) -> bool {
    use pulldown_cmark::{Event, LinkType, Parser, Tag};
    let Some(end) = tail.find(['>', '<', '\n', '\t', ' ']) else {
        return false;
    };
    if !tail[..end].contains(['@', ':']) || tail.as_bytes()[end] != b'>' {
        return false;
    }
    let link = format!("<{}", &tail[..=end]);
    Parser::new(&link).any(|e| {
        matches!(
            e,
            Event::Start(Tag::Link {
                link_type: LinkType::Autolink | LinkType::Email,
                ..
            })
        )
    })
}

mod validation;
