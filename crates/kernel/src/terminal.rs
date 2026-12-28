use anyhow::{Context, Result, ensure};
use std::{env, path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};

#[derive(Clone)]
pub struct Workspace {
    pub cwd: PathBuf,
    pub remote: Option<String>,
    pub remote_cwd: Option<String>,
}

pub fn clean(cmd: &mut Command) {
    for (k, _) in env::vars_os() {
        let s = k.to_string_lossy();
        if s.ends_with("_API_KEY") || s.ends_with("_TOKEN") || s.starts_with("TNY_OPENAI_OAUTH_") {
            cmd.env_remove(k);
        }
    }
}

pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn target(s: &str) -> Result<(String, Option<u16>)> {
    let s = s.strip_prefix("ssh://").unwrap_or(s);
    let (user, rest) = s.rsplit_once('@').unwrap_or(("", s));
    let (host, port) = if let Some(bracket) = rest.strip_prefix('[') {
        let (host, tail) = bracket.split_once(']').context("unclosed IPv6 address")?;
        ensure!(
            host.parse::<std::net::Ipv6Addr>().is_ok(),
            "invalid IPv6 address"
        );
        (
            host,
            if tail.is_empty() {
                None
            } else {
                Some(tail.strip_prefix(':').context("invalid SSH target")?)
            },
        )
    } else if rest.parse::<std::net::Ipv6Addr>().is_ok() {
        (rest, None)
    } else if let Some((host, port)) = rest.split_once(':') {
        (host, Some(port))
    } else {
        (rest, None)
    };
    let safe = |x: &str| {
        !x.starts_with('-')
            && x.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-:".contains(&c))
    };
    ensure!(
        safe(user) && !user.contains(':') && !host.is_empty() && safe(host),
        "invalid SSH target"
    );
    let port = port
        .map(str::parse::<u16>)
        .transpose()
        .context("invalid SSH port")?;
    ensure!(port != Some(0), "invalid SSH port");
    Ok((
        if user.is_empty() {
            host.into()
        } else {
            format!("{user}@{host}")
        },
        port,
    ))
}

#[derive(Debug)]
pub struct Output {
    pub text: String,
    pub ok: bool,
    pub unknown: bool,
    pub truncated: bool,
    pub code: i32,
}

impl Output {
    pub fn failure(error: impl std::fmt::Display) -> Self {
        Self {
            text: error.to_string(),
            ok: false,
            unknown: false,
            truncated: false,
            code: 1,
        }
    }
}

struct Group(u32);
impl Drop for Group {
    fn drop(&mut self) {
        if self.0 > 0 {
            // SAFETY: process_group(0) made the child the leader of its own group.
            unsafe {
                libc::kill(-(self.0 as i32), libc::SIGKILL);
            }
        }
    }
}

async fn drain(mut reader: impl AsyncRead + Unpin, limit: usize) -> Result<(Vec<u8>, bool)> {
    let mut data = Vec::new();
    let mut buf = [0; 16384];
    let mut truncated = false;
    loop {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            return Ok((data, truncated));
        }
        let take = n.min(limit - data.len());
        data.extend_from_slice(&buf[..take]);
        truncated |= n > take;
    }
}

impl Workspace {
    pub fn validate(&self) -> Result<()> {
        if let Some(s) = &self.remote {
            target(s)?;
        } else {
            ensure!(self.remote_cwd.is_none(), "--remote-cwd needs --remote");
        }
        Ok(())
    }
    pub fn key(&self) -> String {
        serde_json::json!([self.cwd, self.remote, self.remote_cwd]).to_string()
    }
    pub fn label(&self) -> String {
        if let Some(remote) = &self.remote {
            let host = remote.strip_prefix("ssh://").unwrap_or(remote);
            let path = self.remote_cwd.as_deref().unwrap_or("~");
            format!(
                "ssh://{host}{}{}",
                if path.starts_with('/') { "" } else { "/" },
                path
            )
        } else {
            self.cwd.display().to_string()
        }
    }
    pub async fn instructions(&self) -> Result<String> {
        if self.remote.is_some() {
            let cmd = r#"walk() (
              if [ "$PWD" != / ] && [ ! -e .git ] && [ "$1" -lt 32 ]; then ( cd .. && walk "$(($1+1))" ); fi
              if [ -f AGENTS.md ] && [ ! -L AGENTS.md ]; then head -c 32768 AGENTS.md; printf '\n'; fi
            ); walk 0; exit 0"#;
            let result = self.run(cmd, 32768, Duration::from_secs(20)).await?;
            ensure!(result.ok, "remote workspace unavailable: {}", result.text);
            return Ok(result.text);
        }
        let mut folders = Vec::new();
        for p in self.cwd.ancestors().take(32) {
            folders.push(p);
            if p.join(".git").exists() {
                break;
            }
        }
        let mut text = String::new();
        for p in folders.into_iter().rev() {
            let path = p.join("AGENTS.md");
            if path.is_file() && !path.is_symlink() {
                let mut bytes = Vec::new();
                let f = std::fs::File::open(path)?;
                std::io::Read::read_to_end(&mut std::io::Read::take(f, 32768), &mut bytes)?;
                text.push_str(&String::from_utf8_lossy(&bytes));
                text.push('\n');
            }
        }
        Ok(text)
    }
    /// Construct a local protocol peer. The transport owns its pipes and
    /// process group. Only explicitly configured variables extend this list.
    pub fn stdio_peer(&self, executable: &str) -> Result<Command> {
        ensure!(
            self.remote.is_none(),
            "stdio peers require a local workspace"
        );
        let mut cmd = Command::new(executable);
        cmd.current_dir(&self.cwd).env_clear().kill_on_drop(true);
        for key in [
            "HOME",
            "PATH",
            "LANG",
            "LC_ALL",
            "USER",
            "LOGNAME",
            "SHELL",
            "TMPDIR",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "XDG_DATA_HOME",
        ] {
            if let Some(value) = env::var_os(key) {
                cmd.env(key, value);
            }
        }
        Ok(cmd)
    }

    pub fn command(&self, script: &str) -> Result<Command> {
        let mut command = if let Some(s) = &self.remote {
            let (host, port) = target(s)?;
            let mut cmd = Command::new("ssh");
            cmd.args(["-T", "-oBatchMode=yes", "-oConnectTimeout=15"]);
            if let Some(p) = port {
                cmd.arg("-p").arg(p.to_string());
            }
            let cd = self
                .remote_cwd
                .as_ref()
                .map(|p| format!("cd {} || exit 1; ", quote(p)))
                .unwrap_or_default();
            cmd.arg("--")
                .arg(host)
                .arg(format!("{cd}exec sh -c {}", quote(script)));
            cmd
        } else {
            let mut cmd = Command::new("sh");
            cmd.arg("-c").arg(script);
            cmd
        };
        clean(&mut command);
        command
            .current_dir(&self.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .process_group(0);
        Ok(command)
    }

    pub async fn run(&self, script: &str, limit: usize, timeout: Duration) -> Result<Output> {
        let mut child = self.command(script)?.spawn().context("start terminal")?;
        let group = Group(child.id().context("terminal has no process id")?);
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let result = tokio::time::timeout(timeout, async {
            let (status, out, err) = tokio::try_join!(
                async { Ok::<_, anyhow::Error>(child.wait().await?) },
                drain(stdout, limit),
                drain(stderr, limit)
            )?;
            Ok::<_, anyhow::Error>((status, out, err))
        })
        .await;
        drop(group);
        let (status, (out, a), (err, b)) = match result {
            Ok(Ok(r)) => r,
            other => {
                return Ok(Output {
                    unknown: true,
                    ..Output::failure(if other.is_err() {
                        "terminal timed out"
                    } else {
                        "lost terminal stream"
                    })
                });
            }
        };
        let mut text = String::from_utf8_lossy(&out).into_owned();
        if !err.is_empty() {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&String::from_utf8_lossy(&err));
        }
        if a || b {
            text.push_str("\n[output truncated. Request a smaller range.]");
        }

        Ok(Output {
            text,
            ok: status.success(),
            unknown: self.remote.is_some() && matches!(status.code(), Some(255) | None),
            truncated: a || b,
            code: status.code().unwrap_or(-1),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_and_port() {
        assert_eq!(
            target("ssh://dev@[::1]:443").unwrap(),
            ("dev@::1".into(), Some(443))
        );
        assert_eq!(target("build-box").unwrap(), ("build-box".into(), None));
        for host in [
            "-V",
            "user@-n",
            "x:0",
            "x:65536",
            "test\nhost",
            "user@x:22:22",
            "--",
        ] {
            assert!(target(host).is_err());
        }
    }
    #[tokio::test]
    async fn both_pipes_and_exit_code() {
        let w = Workspace {
            cwd: ".".into(),
            remote: None,
            remote_cwd: None,
        };
        let out = w
            .run(
                "yes o | head -c 1000000 & yes e | head -c 1000000 >&2; wait; exit 4",
                16,
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert!(!out.ok && out.truncated && out.text.contains("e\ne") && out.text.contains("o\no"));
    }
}
