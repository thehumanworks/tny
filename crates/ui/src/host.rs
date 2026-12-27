//! User-level MCP registration through each host's own command.
//! Fixed programs, independent of Tiny workspaces. The server comes from the calling
//! program, never from agent markup.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    io::ErrorKind,
    path::{Path, PathBuf, absolute},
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

    /// The host's program, as a shell would find it.
    pub fn program(self) -> Result<PathBuf> {
        let mut paths = on_path(self.name()).into_iter();
        paths
            .find(|path| path.is_file() && executable(path))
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
        let status = Command::new(self.program()?)
            .args(self.registration_command(server).get_args())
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
            Self::Claude => {
                // Claude Code prefers its older file wherever that still exists.
                let old = directory("CLAUDE_CONFIG_DIR", ".claude")?.join(".config.json");
                if old.exists() {
                    old
                } else {
                    directory("CLAUDE_CONFIG_DIR", "")?.join(".claude.json")
                }
            }
            Self::Codex => match env::var_os("CODEX_HOME").filter(|s| !s.is_empty()) {
                // Codex takes a relative folder too, but only one that exists.
                Some(dir) => Path::new(&dir)
                    .canonicalize()
                    .with_context(|| format!("cannot open CODEX_HOME {dir:?}"))?,
                None => directory("CODEX_HOME", ".codex")?,
            }
            .join("config.toml"),
        })
    }

    fn current(self, name: &str, path: &Path) -> Result<Option<Value>> {
        if self == Self::Codex {
            // Ask Codex to parse its TOML. Never echo other servers' configuration.
            for mut server in codex_servers(path.parent().unwrap_or(path))? {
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

    /// Whether the host puts something else in the place of this text when it starts a server.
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
                "{} would expand {text:?} when it starts the server. Use text without {}",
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
    let real = real.to_str().context("expected a UTF-8 executable path")?;
    let typed = PathBuf::from(env::args_os().next().unwrap_or_default());
    let paths = if typed.components().count() > 1 {
        vec![absolute(typed)?]
    } else {
        on_path(typed)
    };
    for path in paths {
        let linked = path.canonicalize().is_ok_and(|p| p == Path::new(real));
        // A wrapper script, such as that of the Nix package, names the program it runs.
        if linked || fs::read_to_string(&path).is_ok_and(|script| script.contains(real)) {
            let path = path.into_os_string().into_string();
            return path.ok().context("expected a UTF-8 executable path");
        }
    }
    Ok(real.into())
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

fn on_path(name: impl AsRef<Path>) -> Vec<PathBuf> {
    // Without PATH, search where execvp does.
    let path = env::var_os("PATH").unwrap_or_else(|| "/bin:/usr/bin".into());
    env::split_paths(&path)
        .filter_map(|dir| absolute(dir.join(&name)).ok())
        .collect()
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

fn codex_servers(home: &Path) -> Result<Vec<Value>> {
    // Even to list servers, Codex writes to its folder and contacts them. Give it a folder of
    // its own that links to the user's files, and a proxy that nothing listens on.
    let own = absolute(env::temp_dir())?.join(format!("tny-codex-{}", std::process::id()));
    fs::create_dir(&own).with_context(|| format!("could not create {}", own.display()))?;
    let result = link_files(home, &own).and_then(|()| {
        let mut list = Command::new(Agent::Codex.program()?);
        for (key, value) in [
            ("http_proxy", "http://127.0.0.1:1"),
            ("https_proxy", "http://127.0.0.1:1"),
            ("all_proxy", "http://127.0.0.1:1"),
            ("no_proxy", ""),
        ] {
            list.env(key, value).env(key.to_uppercase(), value);
        }
        list.args(["mcp", "list", "--json"])
            .env("CODEX_HOME", &own)
            // In a trusted project the list would include servers of the project.
            .current_dir("/")
            .output()
            .context("could not run codex mcp list --json")
    });
    fs::remove_dir_all(&own)?;
    let result = result?;
    if !result.status.success() {
        // The causes can quote settings, secrets included. Warnings are about the folder above.
        let said = String::from_utf8_lossy(&result.stderr);
        let said = said.split("Caused by:").next().unwrap_or_default();
        let said: Vec<_> = said
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with("WARNING:"))
            .collect();
        bail!(
            "codex mcp list failed. Run it to see the cause.\n{}",
            said.join("\n")
        );
    }
    Ok(serde_json::from_slice(&result.stdout)?)
}

fn link_files(from: &Path, to: &Path) -> Result<()> {
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    #[cfg(windows)]
    use std::os::windows::fs::symlink_file as symlink;
    let files = match fs::read_dir(from) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        files => files?,
    };
    for file in files {
        let name = file?.file_name();
        // Codex writes to these two.
        if name != "tmp" && name != "mcp-oauth-locks" {
            symlink(from.join(&name), to.join(&name))?;
        }
    }
    Ok(())
}
