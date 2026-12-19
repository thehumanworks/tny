use crate::config::Config;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{fs, io::Read, path::PathBuf};
use tny_kernel::journal::Info;

// Classic's session_root uses the FNV-1a of the original workspace string.
fn location(cfg: &Config) -> (String, PathBuf) {
    let workspace = match &cfg.remote {
        Some(target) => format!(
            "ssh://{}{}",
            target.trim_start_matches("ssh://"),
            cfg.remote_cwd.as_deref().unwrap_or("")
        ),
        None => cfg.cwd.display().to_string(),
    };
    let hash = workspace.bytes().fold(0xcbf29ce484222325u64, |h, byte| {
        (h ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    });
    (
        workspace,
        cfg.root.join("sessions").join(format!("{hash:016x}")),
    )
}

fn valid(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

// Read just the header in the picker. Opening an old chat is explicit and read-only.
pub fn list(cfg: &Config) -> Vec<Info> {
    let (workspace, dir) = location(cfg);
    let header = |entry: fs::DirEntry| -> Option<Info> {
        let id = entry.file_name().into_string().ok()?;
        if !valid(&id) || !entry.file_type().ok()?.is_dir() {
            return None;
        }
        let file = fs::File::open(entry.path().join("session.json")).ok()?;
        let mut head = vec![];
        file.take(8192).read_to_end(&mut head).ok()?;
        let head = String::from_utf8_lossy(&head);
        let (prefix, _) = head.split_once(",\"backend\":")?;
        let v: Value = serde_json::from_str(&format!("{prefix}}}")).ok()?;
        if v["id"] != id || v["workspace"] != workspace {
            return None;
        }
        let updated = v["updated"]
            .as_str()
            .and_then(|x| {
                time::OffsetDateTime::parse(x, &time::format_description::well_known::Rfc3339).ok()
            })
            .map_or(0, |t| t.unix_timestamp().max(0) as u64);
        Some(Info {
            id,
            title: format!("{} · classic", v["title"].as_str()?),
            updated,
            workspace: workspace.clone(),
        })
    };
    let mut entries: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(header)
        .collect();
    entries.sort_by_key(|i| std::cmp::Reverse(i.updated));
    entries
}

pub fn quote(cfg: &Config, id: &str) -> Result<String> {
    let (workspace, dir) = location(cfg);
    ensure!(valid(id), "invalid chat ID");
    let path = dir.join(id).join("session.json");
    ensure!(
        path.is_file() && !path.is_symlink() && path.metadata()?.len() <= 256 << 20,
        "unknown chat in this workspace"
    );
    let v: Value = serde_json::from_slice(&fs::read(path)?)?;
    ensure!(
        v["id"] == id && v["workspace"] == workspace,
        "workspace mismatch"
    );
    let mut result = String::new();
    for m in v["messages"].as_array().context("invalid classic chat")? {
        let role = match m["role"].as_str() {
            Some("user") => "User",
            Some("assistant") => "Assistant",
            _ => continue,
        };
        let mut text = m["content"].as_str().unwrap_or("");
        if let Some(n) = m.get("visible_bytes") {
            let n = usize::try_from(n.as_u64().context("invalid length")?)?;
            text = text.get(..n).context("invalid length")?;
        }
        if !text.is_empty() {
            result.push_str(&format!("{role} · {text}\n"));
            if result.len() > 16000 {
                result.drain(..result.ceil_char_boundary(result.len() - 16000));
            }
        }
    }
    Ok(result)
}
