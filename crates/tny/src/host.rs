use tokio::process::Command;

// Fixed local programs for the human interface, independent of --remote.
pub enum Host {
    Browser,
    Git,
    Rex,
    Tmux,
    #[cfg(not(target_os = "macos"))]
    Audio,
    Pasteboard,
    Wayland,
    X11,
}

impl Host {
    pub fn command(self) -> Command {
        let mut cmd = Command::new(match self {
            Self::Browser if cfg!(target_os = "macos") => "open",
            Self::Browser => "xdg-open",
            Self::Rex => "rex",
            Self::Tmux => "tmux",
            Self::Git => "git",
            #[cfg(not(target_os = "macos"))]
            Self::Audio => "sox",
            Self::Pasteboard => "osascript",
            Self::Wayland => "wl-paste",
            Self::X11 => "xclip",
        });
        tny_kernel::terminal::clean(&mut cmd);
        cmd
    }
}

// A worker must use its private checkout even when Tiny runs from a Git hook.
pub fn clear_git_env(command: &mut Command) {
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
    ] {
        command.env_remove(key);
    }
}

// Only Tiny itself inherits the provider environment. Its terminal children
// still go through Workspace::command and the normal credential filtering.
pub fn worker(cfg: &crate::config::Config, id: &str, attempt: u32) -> std::io::Result<()> {
    use std::process::Stdio;
    let mut command = Command::new(std::env::current_exe()?);
    clear_git_env(&mut command);
    command
        .current_dir(&cfg.cwd)
        .args(["__worker", id, &attempt.to_string()])
        .args(cfg.provider_args())
        .arg(format!("--max-steps={}", cfg.max_steps))
        .arg(format!("--context-window={}", cfg.window))
        .arg(format!(
            "--effort={}",
            cfg.effort.as_deref().unwrap_or("default")
        ))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and detaches from the caller's tty.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    Ok(())
}
