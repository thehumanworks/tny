use crate::config::Config;
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::Duration,
};
use tny_kernel::store;

fn local(path: &Path) -> Result<String> {
    let mut buf = String::new();
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    ensure!(file.metadata()?.is_file(), "not a regular file");
    file.take(65537).read_to_string(&mut buf)?;
    ensure!(
        buf.len() <= 65536 && !buf.chars().any(|c| c.is_control() && !"\t\r\n".contains(c)),
        "invalid content"
    );
    Ok(buf.trim_end().replace("\r\n", "\n"))
}

fn locations(cfg: &Config, folder: &str) -> [PathBuf; 2] {
    [&cfg.home, &cfg.cwd].map(|p| p.join(".agents").join(folder))
}

fn asset(root: &Path, name: &str, skill: bool) -> PathBuf {
    if skill {
        root.join(name).join("SKILL.md")
    } else {
        root.join(format!("{name}.md"))
    }
}

fn path_for(cfg: &Config, name: &str, skill: bool) -> Option<PathBuf> {
    store::name(name).ok()?;
    let folder = if skill { "skills" } else { "prompts" };
    locations(cfg, folder).into_iter().rev().find_map(|root| {
        let path = asset(&root, name, skill);
        (path.exists() && (!skill || !root.join(name).is_symlink())).then_some(path)
    })
}

pub fn prompt(cfg: &Config, name: &str) -> Result<String> {
    let file = path_for(cfg, name, false).context("unknown command")?;
    local(&file).context("cannot read prompt")
}

#[derive(Default)]
pub struct Assets {
    pub skills: BTreeMap<String, String>,
    pub prompts: Vec<String>,
}

impl Assets {
    pub fn scan(cfg: &Config) -> Self {
        let mut found = Self::default();
        for (folder, skill) in [("prompts", false), ("skills", true)] {
            for root in locations(cfg, folder) {
                let Ok(entries) = fs::read_dir(&root) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let Ok(file) = entry.file_name().into_string() else {
                        continue;
                    };
                    let Some(name) = (if skill {
                        Some(file.as_str())
                    } else {
                        file.strip_suffix(".md")
                    }) else {
                        continue;
                    };
                    if store::name(name).is_err() {
                        continue;
                    }
                    if skill {
                        if entry.path().is_symlink() {
                            continue;
                        }
                        if let Ok(s) = local(&asset(&root, name, true)) {
                            let desc = s
                                .lines()
                                .take(12)
                                .find_map(|line| line.strip_prefix("description:"))
                                .unwrap_or("skill")
                                .trim();
                            found
                                .skills
                                .insert(name.into(), desc.chars().take(120).collect());
                        }
                    } else {
                        found.prompts.push(format!("/{name}"));
                    }
                }
            }
        }
        found.prompts.sort();
        found.prompts.dedup();
        found
    }
}

pub fn expand(cfg: &Config, mut text: String) -> Result<String> {
    let mut used = BTreeSet::new();
    let mut extra = String::new();
    let visible = text.split("\n\n<tny-context>").next().unwrap_or_default();
    let visible = visible
        .split_once("\nEnd of quote\n")
        .map_or(visible, |(_, tail)| tail);
    for (i, _) in visible.match_indices('$') {
        if i > 0 && !visible[..i].ends_with(|c: char| c.is_whitespace() || "([{".contains(c)) {
            continue;
        }
        let name = visible[i + 1..]
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
            .next()
            .unwrap_or_default();
        if !used.insert(name) {
            continue;
        }
        if let Some(file) = path_for(cfg, name, true) {
            let s = local(&file).context("cannot read skill")?;
            extra.push_str(&format!("\nSkill {name}\n{s}\n"));
            ensure!(extra.len() <= 512 << 10, "skill context too large");
        }
    }
    if !extra.is_empty() {
        text.push_str("\n\n<tny-context>");
        text.push_str(&extra);
        text.push_str("</tny-context>");
    }
    Ok(text)
}

pub struct Form {
    pub original: String,
    pub template: String,
    pub names: Vec<String>,
    pub values: Vec<String>,
}

fn substitute(src: &str, mut lookup: impl FnMut(&str) -> String) -> String {
    let mut rest = src;
    let mut dst = String::new();
    while let Some((head, after)) = rest.split_once("{{") {
        let Some((field, tail)) = after.split_once("}}") else {
            break;
        };
        dst += head;
        if store::name(field.trim()).is_ok() {
            dst += &lookup(field.trim());
        } else {
            dst += &format!("{{{{{field}}}}}");
        }
        rest = tail;
    }
    dst + rest
}

impl Form {
    pub fn new(original: String, template: String) -> Self {
        let mut names = vec![];
        substitute(&template, |name| {
            if !names.iter().any(|s| s == name) {
                names.push(name.to_owned());
            }
            String::new()
        });
        Self {
            original,
            template,
            names,
            values: vec![],
        }
    }
    pub fn fill(&self) -> String {
        substitute(&self.template, |name| {
            self.values[self.names.iter().position(|s| s == name).unwrap()].clone()
        })
    }
}

struct Entry {
    raw: Box<str>,
    folded: Option<Box<str>>,
    mask: u64,
    base: usize,
}

// A collision is harmless. A missing bit rejects a path without touching its text.
fn letters(text: &str) -> u64 {
    text.bytes().fold(0, |mask, byte| mask | (1 << (byte & 63)))
}

pub enum FileIndex {
    Cold,
    Scanning,
    Ready(Files),
    Failed(String),
}

pub struct Files(Vec<Entry>);
impl Files {
    pub async fn scan(cfg: &Config) -> Result<Self> {
        // A protected directory can make find exit 1 after returning thousands of
        // good paths. Keep diagnostics out of the NUL-delimited stream.
        let cmd = r#"
            set --
            if [ "$PWD" = "$HOME" ]; then
                set -- --exclude=/Library/ --exclude=/.Trash/ --exclude=/.cache/ --exclude=/.local/share/ --exclude=/.tny/
            fi
            git ls-files -co --exclude-standard -z "$@" 2>/dev/null && exit 0
            if [ "$#" -gt 0 ]; then
                set -- -path ./Library -o -path ./.Trash -o -path ./.cache -o -path ./.local/share -o
            fi
            find . \( "$@" -name .git -o -name target -o -name node_modules -o -name .tny \) -prune -o -type f -print0 2>/dev/null
        "#;
        let out = cfg
            .workspace()
            .run(cmd, 16 << 20, Duration::from_secs(25))
            .await?;
        let complete = out.text.rsplit_once('\0');
        ensure!(
            out.ok || (!out.unknown && out.code == 1 && complete.is_some()),
            "file search unavailable · check workspace access"
        );
        let mut files = Vec::new();
        // Ignore a cut-off last path and the terminal's output-limit marker.
        for path in complete.map_or("", |(s, _)| s).split('\0') {
            let path = path.strip_prefix("./").unwrap_or(path);
            if path.is_empty()
                || path.len() > 4096
                || path.chars().any(char::is_control)
                || path.contains('�')
            {
                continue;
            }
            let folded = path.to_lowercase();
            files.push(Entry {
                mask: letters(&folded),
                base: folded.rfind('/').map_or(0, |i| i + 1),
                raw: path.into(),
                folded: (folded != path).then(|| folded.into_boxed_str()),
            });
        }
        Ok(Self(files))
    }
    pub fn search(&self, q: &str) -> Vec<String> {
        let required = letters(q);
        let mut best = std::collections::BinaryHeap::with_capacity(40);
        for entry in &self.0 {
            if entry.mask & required != required {
                continue;
            }
            let path = entry.folded.as_deref().unwrap_or(&entry.raw);
            let file = &path[entry.base..];
            let score = if file == q {
                0
            } else if file.starts_with(q) {
                1
            } else if file.contains(q) {
                2
            } else if path.contains(q) {
                3
            } else {
                let mut it = path.chars();
                if !q.chars().all(|ch| it.any(|c| c == ch)) {
                    continue;
                }
                4
            };
            let rank = (score, path.len(), entry.raw.as_ref());
            if best.len() < 40 {
                best.push(rank);
            } else if Some(&rank) < best.peek() {
                *best.peek_mut().unwrap() = rank;
            }
        }
        best.into_sorted_vec()
            .into_iter()
            .map(|(_, _, s)| s.to_owned())
            .collect()
    }
}

#[test]
fn form_substitution_is_one_pass() {
    let mut f = Form::new(
        "".into(),
        "Review {{file}} with {{ lang }} and {{file}}".into(),
    );
    assert_eq!(f.names, ["file", "lang"]);
    f.values = vec!["{{lang}}".into(), "Rust".into()];
    assert_eq!(f.fill(), "Review {{lang}} with Rust and {{lang}}");
}
