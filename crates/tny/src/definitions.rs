use crate::{config::Config, control};
use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeMap, fs, path::PathBuf};
use tny_kernel::{controller, store};

fn project(cfg: &Config) -> PathBuf {
    if cfg.remote.is_some() {
        control::workspace_dir(cfg).join("agents")
    } else {
        cfg.cwd.join(".agents/definitions")
    }
}

fn global(cfg: &Config) -> PathBuf {
    cfg.root.join("agents")
}

pub fn default_source(cfg: &Config) -> Result<Option<String>> {
    store::read(&global(cfg).join("global.lua"))
}

// Capture the whole controller in the session journal, including any project
// instructions. Lua string literals must never interpret role text as code.
fn specialize(source: &str, instructions: &str) -> Result<String> {
    ensure!(
        !instructions.trim().is_empty(),
        "provide specialist instructions"
    );
    // JSON and Lua share escapes for printable text, tabs and line breaks.
    ensure!(
        !instructions
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r')),
        "invalid control character"
    );
    let literal = serde_json::to_string(instructions)?;
    let source = format!(
        r#"local base = (function()
{source}
end)()
return function(e)
  local decision = base(e)
  if decision.infer then
    decision.context = (decision.context or "") .. "\n" .. {literal}
  end
  return decision
end"#
    );
    controller::validate(&source)?;
    Ok(source)
}

pub fn load(cfg: &Config, selector: &str) -> Result<String> {
    if selector.contains('/') || selector.ends_with(".lua") {
        return fs::read_to_string(selector).with_context(|| format!("read agent file {selector}"));
    }
    let (scope, name) = selector.split_once(':').unwrap_or(("", selector));
    let file = format!("{}.lua", store::name(name)?);
    ensure!(
        matches!(scope, "" | "project" | "global"),
        "expected project:NAME or global:NAME"
    );
    if scope != "global" {
        let dir = project(cfg);
        if let Some(source) = store::read(&dir.join(&file))? {
            return Ok(source);
        }
        if let Some(source) = store::read(&dir.join("synced").join(&file))? {
            return match store::read(&dir.join(format!("{name}.txt")))? {
                Some(text) => specialize(&source, &text),
                None => Ok(source),
            };
        }
        ensure!(scope != "project", "unknown project agent: {name}");
    }
    store::read(&global(cfg).join(file))?.with_context(|| format!("unknown agent: {name}"))
}

pub fn list(cfg: &Config) -> Result<String> {
    let mut names = BTreeMap::new();
    for (dir, label) in [
        (global(cfg), ""),
        (project(cfg).join("synced"), " (synced)"),
        (project(cfg), " (project)"),
    ] {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        for entry in entries {
            let entry = entry?;
            if let Some(name) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.strip_suffix(".lua"))
                && store::name(name).is_ok()
                && entry.file_type()?.is_file()
            {
                names.insert(name.to_owned(), label);
            }
        }
    }
    Ok(if names.is_empty() {
        "No saved agents".into()
    } else {
        names
            .into_iter()
            .map(|(name, label)| format!("{name}{label}"))
            .collect::<Vec<_>>()
            .join("\n")
    })
}

pub fn edit(cfg: &Config, args: &[String], current: Option<&str>) -> Result<String> {
    let mut words = args.iter().map(String::as_str);
    let op = words.next().unwrap_or_default();
    let mut scope = None;
    let mut parts = Vec::new();
    for word in words {
        if matches!(word, "--project" | "--global") {
            ensure!(scope.replace(word).is_none(), "choose one agent scope");
        } else {
            parts.push(word);
        }
    }
    let name = store::name(parts.first().copied().unwrap_or_default())?;
    let local = project(cfg);
    let file = format!("{name}.lua");
    let (path, source) = match op {
        "sync" if parts.len() == 1 && scope.is_none() => {
            let source = load(cfg, &format!("global:{name}"))?;
            if let Some(text) = store::read(&local.join(format!("{name}.txt")))? {
                specialize(&source, &text)?;
            }
            (local.join("synced").join(file), source)
        }
        "extend" if parts.len() > 1 && scope.is_none() => {
            ensure!(
                !local.join(&file).try_exists()?,
                "a project controller overrides this synced agent"
            );
            let base = store::read(&local.join("synced").join(file))?
                .context("sync this agent in the project first")?;
            let text = parts[1..].join(" ");
            specialize(&base, &text)?;
            store::publish(&local.join(format!("{name}.txt")), text)?;
            return Ok(format!("Extended project agent: {name}"));
        }
        "save" | "define" => {
            let dir = if scope == Some("--project") {
                local
            } else {
                global(cfg)
            };
            let source = if op == "define" {
                specialize(controller::DEFAULT, &parts[1..].join(" "))?
            } else {
                ensure!(parts.len() == 1, "use save NAME [--project|--global]");
                current
                    .context("specify --resume ID or --agent NAME|FILE")?
                    .to_owned()
            };
            (dir.join(file), source)
        }
        _ => bail!("use save NAME, define NAME TEXT, sync NAME or extend NAME TEXT"),
    };
    controller::validate(&source)?;
    store::publish(&path, source)?;
    Ok(format!("Saved agent: {name} ({})", path.display()))
}
