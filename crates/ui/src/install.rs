//! Explicit user-level setup. No document or tool call invokes this code.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    env, fs,
    io::{ErrorKind, Write},
    path::Path,
};
use tny_ui::host::{Agent, Server, pi_dir};

const HELP: &str = "Usage: tny-ui install --agent pi|claude|codex [--dry-run]
  pi       Install the inline dashboard extension and register MCP (direct)
  claude   Register a user-scoped Claude Code MCP server
  codex    Register a Codex MCP server
  --extension-only    Pi dashboard renderer without an MCP registration
  --mcp-only          Skip the Pi extension
  --dry-run           Show the plan without running host commands or writing files
All registrations use the name tny and the absolute path of this executable.";

// Claude Code and Codex can show eligible forms in their own prompt.
fn arguments(agent: Agent) -> &'static [&'static str] {
    match agent {
        Agent::Pi => &["mcp"],
        Agent::Claude | Agent::Codex => &["mcp", "--prompt", "auto"],
    }
}

fn extension() -> String {
    let payload = STANDARD.encode(include_bytes!("install/inline.wasm.gz"));
    let code = include_str!("install/pi.ts").replace("__BINARY__", &payload);
    let notices = include_str!("install/notices.txt").replace("*/", "* /");
    format!("{code}\n/*\n{notices}\n*/\n")
}

fn write_extension(path: &Path, code: &[u8]) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(meta) => {
            ensure!(
                meta.is_file() && fs::read(path)? == code,
                "refusing to replace {}. Move it aside or use --mcp-only",
                path.display()
            );
            return Ok(false);
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let dir = path.parent().context("missing extension directory")?;
    fs::create_dir_all(dir)?;
    // Publish a complete file without replacing a concurrently installed extension.
    let tmp = dir.join(format!(".tny-inline-{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let result = file
        .write_all(code)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::hard_link(&tmp, path));
    drop(file);
    let _ = fs::remove_file(tmp);
    result?;
    Ok(true)
}

pub fn run(args: &[String]) -> Result<()> {
    let (mut agent, mut dry, mut mcp, mut inline) = (None, false, true, true);
    let mut words = args.iter().map(String::as_str);
    while let Some(word) = words.next() {
        match word {
            "--help" | "-h" => return Ok(crate::output(HELP)?),
            "--agent" if agent.is_none() => {
                agent = Some(words.next().and_then(Agent::parse).context(HELP)?)
            }
            "--dry-run" => dry = true,
            "--extension-only" if inline => mcp = false,
            "--mcp-only" if mcp => inline = false,
            _ => bail!("{HELP}"),
        }
    }
    let agent = agent.context(HELP)?;
    ensure!(
        mcp || agent == Agent::Pi,
        "--extension-only requires --agent pi"
    );
    ensure!(
        !mcp || cfg!(unix),
        "MCP requires Unix. Use --agent pi --extension-only for inline dashboards."
    );
    let path = if inline && agent == Agent::Pi {
        Some(pi_dir()?.join("extensions/tny-inline.ts"))
    } else {
        None
    };
    let exe = env::current_exe()?;
    let exe = exe.to_str().context("expected a UTF-8 executable path")?;
    let server = Server {
        name: "tny",
        command: exe,
        args: arguments(agent),
    };
    if dry {
        if let Some(path) = path {
            println!("Would install Pi extension at {path:?}");
        }
        if mcp {
            println!(
                "Would register MCP server: {:?}",
                agent.registration_command(&server)
            );
        }
        return Ok(());
    }
    let add = mcp && !agent.installed(&server)?;
    let mut created = None;
    if let Some(path) = &path {
        let code = extension();
        if write_extension(path, code.as_bytes())
            .with_context(|| format!("installing {}", path.display()))?
        {
            created = Some((path, code));
        }
    }
    if add && let Err(err) = agent.register(&server) {
        if let Some((path, code)) = created
            && fs::read(path).is_ok_and(|b| b == code.as_bytes())
        {
            fs::remove_file(path)
                .context("MCP failed and the new extension could not be removed")?;
        }
        return Err(err);
    }
    if let Some(path) = path {
        println!("Pi inline dashboards ready at {path:?}");
    }
    if mcp {
        println!("MCP server tny configured for {}", agent.name());
    }
    println!("Restart {} to load the changes.", agent.name());
    Ok(())
}
