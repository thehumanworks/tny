//! User-level MCP registration through each host's own command.
//! Fixed programs, independent of Tiny workspaces. The server comes from the calling
//! program, never from agent markup.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{env, fmt, fs, io::ErrorKind, path::PathBuf, process::Command};

/// Failures that a caller can give more advice about.
#[derive(Debug)]
pub enum Refusal {
    /// Another entry has the name.
    Taken(String),
    /// The Codex entry of this name is disabled.
    Disabled(String),
    /// Codex could not list its servers. Holds what it printed, which can quote its settings.
    CodexList(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Taken(why) => f.write_str(why),
            Self::Disabled(name) => write!(f, "Codex MCP server {name} is disabled"),
            Self::CodexList(_) => f.write_str("could not list Codex MCP servers"),
        }
    }
}

impl std::error::Error for Refusal {}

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
    pub fn settings(self) -> Result<PathBuf> {
        Ok(match self {
            Self::Pi => pi_dir()?.join("mcp.json"),
            Self::Claude => directory("CLAUDE_CONFIG_DIR", "")?.join(".claude.json"),
            Self::Codex => directory("CODEX_HOME", ".codex")?.join("config.toml"),
        })
    }

    fn current(self, name: &str) -> Result<Option<Value>> {
        let path = self.settings()?;
        if self == Self::Codex {
            // Ask Codex to parse its TOML. Never echo other servers' configuration.
            let servers = codex_servers()?;
            for server in servers {
                let found = server["name"]
                    .as_str()
                    .context("unexpected Codex MCP entry")?;
                if found == name {
                    if server["enabled"] == false {
                        return Err(Refusal::Disabled(name.into()).into());
                    }
                    return Ok(Some(server["transport"].clone()));
                }
            }
            return Ok(None);
        }
        let data = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let config: Value = serde_json::from_slice(&data)
            .with_context(|| format!("cannot inspect {}", path.display()))?;
        ensure!(
            config.is_object(),
            "invalid configuration at {}",
            path.display()
        );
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
        let Some(entry) = self.current(name)? else {
            return Ok(false);
        };
        if entry["command"] == server.command
            && entry["args"] == json!(server.args)
            && entry["enabled"] != false
            && entry.get("url").is_none()
            && (self != Self::Pi || entry["exposure"] == "direct")
        {
            return Ok(true);
        }
        Err(Refusal::Taken(format!(
            "MCP server {name} already has different settings. Inspect it with {} mcp list before changing it.",
            self.name()
        ))
        .into())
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
        let said = String::from_utf8_lossy(&result.stderr).into_owned();
        return Err(Refusal::CodexList(said).into());
    }
    Ok(serde_json::from_slice(&result.stdout)?)
}
