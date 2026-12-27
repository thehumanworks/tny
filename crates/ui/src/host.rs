//! User-level MCP registration through each host's own command.
//! Fixed programs, independent of Tiny workspaces. The server comes from the calling
//! program, never from agent markup.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Copy, PartialEq)]
pub enum Agent {
    Pi,
    Claude,
    Codex,
}

/// A stdio server to register: its name and the command that starts it.
pub struct Server<'a> {
    pub name: &'a str,
    pub command: &'a str,
    pub args: &'a [&'a str],
}

impl Agent {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "pi" => Some(Self::Pi),
            "claude" | "claude-code" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Pi => "pi",
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    /// The host command that removes a server.
    pub fn removal(self, server: &str) -> String {
        let scope = if self == Self::Claude {
            " --scope user"
        } else {
            ""
        };
        format!("{} mcp remove{scope} {server}", self.name())
    }

    fn registration(self, server: &str) -> Vec<&str> {
        match self {
            Self::Pi => vec!["mcp", "add", server, "--exposure", "direct", "--"],
            Self::Claude => vec!["mcp", "add", "--scope", "user", server, "--"],
            Self::Codex => vec!["mcp", "add", server, "--"],
        }
    }

    pub fn registration_command(self, server: &Server) -> Command {
        let mut cmd = Command::new(self.name());
        cmd.args(self.registration(server.name))
            .arg(server.command)
            .args(server.args);
        cmd
    }

    pub fn register(self, server: &Server) -> Result<()> {
        let status = self
            .registration_command(server)
            .status()
            .with_context(|| format!("could not run {} mcp add", self.name()))?;
        ensure!(
            status.success(),
            "{} mcp add failed ({status})",
            self.name()
        );
        Ok(())
    }

    /// The host's user-level settings file.
    fn settings(self) -> Result<PathBuf> {
        Ok(match self {
            Self::Pi => pi_dir()?.join("mcp.json"),
            Self::Claude => directory("CLAUDE_CONFIG_DIR", "")?.join(".claude.json"),
            Self::Codex => directory("CODEX_HOME", ".codex")?.join("config.toml"),
        })
    }

    fn current(self, name: &str, path: &Path) -> Result<Option<Value>> {
        if self == Self::Codex {
            // Ask Codex to parse its TOML. Never echo other servers' configuration.
            for mut server in codex_servers()? {
                let found = server["name"]
                    .as_str()
                    .context("unexpected Codex MCP entry")?;
                if found == name {
                    // A disabled entry matches no server.
                    let disabled = server["enabled"] == false;
                    return Ok(Some(if disabled {
                        Value::Null
                    } else {
                        server["transport"].take()
                    }));
                }
            }
            return Ok(None);
        }
        let data = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let config: Value = serde_json::from_slice(&data)?;
        ensure!(config.is_object(), "expected an object");
        let Some(servers) = config.get("mcpServers") else {
            return Ok(None);
        };
        let servers = servers
            .as_object()
            .context("invalid mcpServers configuration")?;
        Ok(servers.get(name).cloned())
    }

    /// Whether the settings already hold this server. Another entry under its name is an error.
    pub fn installed(self, server: &Server) -> Result<bool> {
        let name = server.name;
        let path = self.settings()?;
        let entry = self
            .current(name, &path)
            .with_context(|| format!("could not read the MCP servers in {}", path.display()))?;
        let Some(entry) = entry else {
            return Ok(false);
        };
        ensure!(
            entry["command"] == server.command
                && entry["args"] == json!(server.args)
                && entry["enabled"] != false
                && entry.get("url").is_none()
                && (self != Self::Pi || entry["exposure"] == "direct"),
            "MCP server {name} already has different settings. Inspect it with {} mcp list before changing it.\nTo remove it, run: {}",
            self.name(),
            self.removal(name)
        );
        Ok(true)
    }
}

fn directory(key: &str, default: &str) -> Result<PathBuf> {
    let dir = match env::var_os(key).filter(|s| !s.is_empty()) {
        Some(value) => PathBuf::from(value),
        None => env::home_dir()
            .context("cannot locate home directory")?
            .join(default),
    };
    ensure!(dir.is_absolute(), "{key} must be an absolute directory");
    Ok(dir)
}

/// Pi's user-level folder.
pub fn pi_dir() -> Result<PathBuf> {
    directory("PI_CODING_AGENT_DIR", ".pi/agent")
}

fn codex_servers() -> Result<Vec<Value>> {
    let result = Command::new("codex")
        .args(["mcp", "list", "--json"])
        // In a trusted project the list would include servers of the project.
        .current_dir("/")
        .output()
        .context("could not run codex mcp list --json")?;
    if !result.status.success() {
        // The causes can quote settings, secrets included.
        let said = String::from_utf8_lossy(&result.stderr);
        let said = said.split("Caused by:").next().unwrap_or_default().trim();
        bail!("codex mcp list failed. Run it to see the cause.\n{said}");
    }
    Ok(serde_json::from_slice(&result.stdout)?)
}
