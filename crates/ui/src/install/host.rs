//! Fixed programs for explicit local installation, independent of Tiny workspaces.
//! The executable argument comes from current_exe, never from agent markup.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::process::Command;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Agent {
    Pi,
    Claude,
    Codex,
}

impl Agent {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Pi => "pi",
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    pub(super) fn args(self) -> &'static [&'static str] {
        match self {
            Self::Pi => &["mcp"],
            Self::Claude | Self::Codex => &["mcp", "--prompt", "auto"],
        }
    }

    fn registration(self) -> &'static [&'static str] {
        match self {
            Self::Pi => &["mcp", "add", "tny", "--exposure", "direct", "--"],
            Self::Claude => &["mcp", "add", "--scope", "user", "tny", "--"],
            Self::Codex => &["mcp", "add", "tny", "--"],
        }
    }

    pub(super) fn registration_command(self, exe: &str) -> Command {
        let mut cmd = Command::new(self.name());
        cmd.args(self.registration()).arg(exe).args(self.args());
        cmd
    }

    pub(super) fn register(self, exe: &str) -> Result<()> {
        let status = self
            .registration_command(exe)
            .status()
            .with_context(|| format!("could not run {} mcp add", self.name()))?;
        ensure!(
            status.success(),
            "{} mcp add failed ({status})",
            self.name()
        );
        Ok(())
    }
}

pub(super) fn codex_servers() -> Result<Vec<Value>> {
    let result = Command::new("codex")
        .args(["mcp", "list", "--json"])
        .output()
        .context("could not run codex mcp list --json")?;
    ensure!(result.status.success(), "could not list Codex MCP servers");
    Ok(serde_json::from_slice(&result.stdout)?)
}
