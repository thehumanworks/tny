//! Compile a complete, untrusted tny Markdown document into data.
//!
//! A host should call [fences] on a **finished** reply and [parse] each candidate
//! independently. Only open controls in a fresh, explicitly owned interaction.
//! Replaying the same source does not restore an interaction.

mod components;
mod markdown;
mod parser;

pub use components::{Kind, registry};
use serde::Serialize;
use std::{collections::BTreeMap, fmt, ops::Range};

/// Maximum byte length including version header and line endings.
pub const MAX_SOURCE: usize = 16_384;
pub const MAX_LABEL: usize = 512;
pub const MAX_ANSWER: usize = 1024;
pub const MAX_SAMPLES: usize = 10_000;

/// Optional authoring instructions. Include only when the host supports
/// finished Markdown responses and has a user-owned interaction surface.
pub const GUIDE: &str = r#"For editable forms, use a complete top-level tny-md fence. Mix Markdown with one form per fence. Use double quotes and short unique IDs. Inputs, checkboxes, choices and integer sliders return data only. Never request credentials or put commands, file paths or scripts in a form.
~~~tny-md
---
tny: 1
---
## Review the proof
<form id="proof">
  <input id="title" label="Title" required />
  <check id="credit">Include the photo credit</check>
  <button action="submit">Review</button>
</form>
~~~"#;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    #[serde(skip)]
    snapshot: Option<(String, std::sync::Arc<crate::chart::Series>)>,
    version: u8,
    nodes: Vec<Node>,
    form_id: String,
}

impl Document {
    /// Bind one local trend before opening or replacing a session. Only the
    /// reference is serialized. A host must supply fresh data for a new source.
    pub fn bind_series(
        &mut self,
        name: &str,
        ids: Vec<String>,
        values: Vec<f64>,
    ) -> Result<(), &'static str> {
        fn references(nodes: &[Node], name: &str) -> usize {
            nodes
                .iter()
                .map(|node| {
                    usize::from(node.kind == Kind::Series && node.attr("ref") == Some(name))
                        + references(&node.children, name)
                })
                .sum()
        }
        if self.snapshot.is_some() || references(self.nodes(), name) != 1 {
            return Err("Bind one snapshot to a single matching series field.");
        }
        if values.len() > MAX_SAMPLES {
            return Err("Use at most 10000 local samples.");
        }
        self.snapshot = Some((name.into(), crate::chart::Series::new(ids, values)?.into()));
        Ok(())
    }

    pub fn version(&self) -> u8 {
        self.version
    }

    pub(crate) fn series(&self, node: &Node) -> Option<std::sync::Arc<crate::chart::Series>> {
        match (node.kind, node.attr("ref")) {
            (Kind::Series, Some(name)) => self
                .snapshot
                .as_ref()
                .filter(|(key, _)| key == name)
                .map(|(_, data)| data.clone()),
            (Kind::Series, None) => Some(
                crate::chart::Series::inline(node)
                    .expect("validated series")
                    .into(),
            ),
            _ => None,
        }
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// Standalone buttons use the implicit form named "reply".
    pub fn form_id(&self) -> &str {
        &self.form_id
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Node {
    pub kind: Kind,
    pub attrs: BTreeMap<String, String>,
    pub children: Vec<Node>,
    /// Raw Markdown or the plain text of a label. No executable content.
    pub text: String,
}

impl Node {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.get(name).map(String::as_str)
    }
}

/// One-based line and Unicode scalar column in the input to the compiler.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub code: String,
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl Diagnostic {
    fn at(source: &str, pos: usize, code: &str, message: impl Into<String>) -> Self {
        let before = &source[..pos];
        Self {
            code: code.into(),
            line: before.bytes().filter(|&b| b == b'\n').count() + 1,
            column: before
                .rsplit('\n')
                .next()
                .unwrap_or_default()
                .chars()
                .count()
                + 1,
            message: message.into(),
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{} {} {}",
            self.line, self.column, self.code, self.message
        )
    }
}

impl std::error::Error for Diagnostic {}

/// A syntactic candidate. Validate its source separately with [parse].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Fence {
    /// Byte range including marker lines and any final newline in the host reply.
    pub range: Range<usize>,
    pub source: String,
}

/// Find closed, top-level tny-md fences. Call on a complete host reply.
pub fn fences(source: &str) -> Vec<Fence> {
    markdown::fences(source)
}

/// Check that the value is in the inclusive percentage range.
pub fn valid_progress(n: f64) -> bool {
    (0.0..=100.0).contains(&n)
}

fn safe_char(c: char) -> bool {
    !c.is_control()
        && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Check terminal safety and a single line. Callers enforce their field's byte limit.
pub fn safe_text(text: &str) -> bool {
    text.chars().all(safe_char)
}

/// Compile a complete UTF-8 file with a required version header.
pub fn parse(source: &str) -> Result<Document, Diagnostic> {
    parser::compile(source, true)
}

/// Compile isolated text. The header may be omitted, implying version 1.
pub fn snippet(source: &str) -> Result<Document, Diagnostic> {
    parser::compile(source, false)
}
