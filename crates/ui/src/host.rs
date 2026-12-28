//! User-level MCP registration through each host's own command.
//! Fixed programs, independent of Tiny workspaces. The server comes from the calling
//! program, never from agent markup.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, ErrorKind, Read, Write},
    path::{Component, Path, PathBuf, absolute},
    process::{Command, Output, Stdio},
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

    /// The host's program, as a shell would find it.
    pub fn program(self) -> Result<PathBuf> {
        find(self.name())
            .with_context(|| format!("could not run {}: no such program on PATH", self.name()))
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
        // Codex can quote settings when it fails. The others may ask or report progress.
        let codex = self == Self::Codex;
        let stderr = if codex {
            Stdio::piped()
        } else {
            Stdio::inherit()
        };
        let result = self
            .registration_command(server)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(stderr)
            .output()
            .with_context(|| format!("could not run {} mcp add", self.name()))?;
        ensure!(
            result.status.success(),
            "{} mcp add failed ({}){}",
            self.name(),
            result.status,
            if codex {
                let said = complaint(&result);
                format!(". To see the cause, run the command that --dry-run shows.\n{said}")
            } else {
                String::new()
            }
        );
        // Its warnings. The server is registered, whether or not anyone reads them.
        _ = io::stderr().write_all(&result.stderr);
        Ok(())
    }

    /// The host's user-level settings file.
    fn settings(self) -> Result<PathBuf> {
        Ok(match self {
            Self::Pi => pi_dir()?.join("mcp.json"),
            Self::Claude => {
                // Claude Code prefers its older file wherever that still exists.
                let old = directory("CLAUDE_CONFIG_DIR", ".claude")?.join(".config.json");
                if old.exists() {
                    old
                } else {
                    directory("CLAUDE_CONFIG_DIR", "")?.join(".claude.json")
                }
            }
            Self::Codex => folder("CODEX_HOME", ".codex")?.join("config.toml"),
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

    /// Whether the host may put something else in the place of this text when it starts a server.
    fn expands(self, text: &str) -> bool {
        match self {
            Self::Pi => text == "~" || text.starts_with("~/"),
            Self::Claude => text
                .split_once("${")
                .is_some_and(|(_, rest)| rest.contains('}')),
            Self::Codex => false,
        }
    }

    /// Whether the settings already hold this server. Another entry under its name is an error,
    /// and so is a server that the host would start with other arguments.
    pub fn installed(self, server: &Server) -> Result<bool> {
        for text in [&[server.command], server.args].concat() {
            ensure!(
                !self.expands(text),
                "{} may expand {text:?} when it starts the server. Use text without {}",
                self.name(),
                if self == Self::Pi { "~" } else { "${...}" }
            );
        }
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
                && entry.get("enabled").is_none_or(|on| *on == true)
                && entry.get("type").is_none_or(|kind| kind == "stdio")
                && entry.get("url").is_none()
                && entry["cwd"].is_null()
                && Option::<BTreeMap<String, String>>::deserialize(&entry["env"]).is_ok()
                && (self != Self::Pi || entry["exposure"] == "direct"),
            "MCP server {name} already has different settings. Inspect it with {} mcp list before changing it.\nTo remove it, run: {}",
            self.name(),
            self.removal(name)
        );
        Ok(true)
    }
}

/// The path that the user ran, with links kept, so that an entry survives an upgrade.
/// This program's file itself, if that path leads elsewhere.
pub fn this_program() -> Result<String> {
    let real = env::current_exe()?.canonicalize()?;
    let typed = env::args_os().next().unwrap_or_default();
    let path = find(typed).filter(|path| {
        let mut start = [0; 2];
        let read = fs::File::open(path).and_then(|mut file| file.read_exact(&mut start));
        // A wrapper script passes its own name on only on purpose.
        path.canonicalize().is_ok_and(|p| p == real) || read.is_ok() && start == *b"#!"
    });
    let path = path.unwrap_or(real).into_os_string().into_string();
    path.ok().context("expected a UTF-8 executable path")
}

/// The file that a shell would run for this name, absolute but with links kept.
fn find(name: impl AsRef<Path>) -> Option<PathBuf> {
    let name = name.as_ref();
    let path = if name.components().count() > 1 {
        "".into()
    } else {
        // Without PATH, search where execvp does.
        env::var_os("PATH").unwrap_or_else(|| "/bin:/usr/bin".into())
    };
    env::split_paths(&path)
        .filter_map(|dir| absolute(dir.join(name)).ok())
        .find(|path| path.is_file() && executable(path))
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: access only reads the terminated string.
    std::ffi::CString::new(path.as_os_str().as_bytes())
        .is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::X_OK) == 0 })
}

#[cfg(not(unix))]
fn executable(_: &Path) -> bool {
    true
}

fn folder(key: &str, default: &str) -> Result<PathBuf> {
    let dir = match env::var_os(key).filter(|s| !s.is_empty()) {
        Some(value) => PathBuf::from(value),
        None => {
            // Pi would use the current folder, others the home folder of the account.
            let empty = env::var_os("HOME").is_some_and(|home| home.is_empty());
            ensure!(!empty, "HOME is empty. Set it to your home folder");
            env::home_dir()
                .context("cannot locate home directory")?
                .join(default)
        }
    };
    // A host may read other bytes as another folder.
    ensure!(
        dir.to_str().is_some(),
        "expected a UTF-8 settings folder instead of {dir:?}"
    );
    Ok(dir)
}

fn directory(key: &str, default: &str) -> Result<PathBuf> {
    let dir = folder(key, default)?;
    // Pi and Claude Code drop LINK/.. from the text, the system follows the link.
    ensure!(
        dir.is_absolute() && !dir.components().any(|part| part == Component::ParentDir),
        "expected an absolute settings folder without \"..\" instead of {dir:?}. Check {key} and HOME"
    );
    Ok(dir)
}

/// Pi's user-level folder.
pub fn pi_dir() -> Result<PathBuf> {
    directory("PI_CODING_AGENT_DIR", ".pi/agent")
}

fn codex_servers() -> Result<Vec<Value>> {
    // In a trusted project the list would include servers of the project. Codex has to run
    // here, where a version manager may pick it, so trust neither this folder nor its parents.
    let here = env::current_dir()?;
    let folders = here.ancestors().map(|dir| json!(dir.to_string_lossy()));
    let projects: Vec<_> = folders
        .map(|dir| format!("{dir}={{trust_level=\"untrusted\"}}"))
        .collect();
    let result = Command::new("codex")
        .args(["mcp", "list", "--json", "-c"])
        .arg(format!("projects={{{}}}", projects.join(",")))
        .output()
        .context("could not run codex mcp list --json")?;
    if !result.status.success() {
        bail!(
            "codex mcp list failed. Run it to see the cause.\n{}",
            complaint(&result)
        );
    }
    Ok(serde_json::from_slice(&result.stdout)?)
}

/// What a failed host said, without the causes. They can quote settings, secrets included.
fn complaint(result: &Output) -> String {
    let said = String::from_utf8_lossy(&result.stderr);
    let said = said.split("Caused by:").next().unwrap_or_default();
    said.trim().to_owned()
}
