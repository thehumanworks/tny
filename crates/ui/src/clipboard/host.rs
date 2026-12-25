//! Fixed local clipboard writers. Only stdin receives content from the UI.
use std::{env, process::Command};

pub(super) enum Writer {
    Mac,
    Windows,
    Wayland,
    Xclip,
    Xsel,
}

impl Writer {
    pub(super) fn command(self) -> Command {
        let mut command = match self {
            Self::Mac => Command::new("pbcopy"),
            Self::Windows => Command::new("clip.exe"),
            Self::Wayland => Command::new("wl-copy"),
            Self::Xclip => {
                let mut cmd = Command::new("xclip");
                cmd.args(["-selection", "clipboard"]);
                cmd
            }
            Self::Xsel => {
                let mut cmd = Command::new("xsel");
                cmd.args(["--clipboard", "--input"]);
                cmd
            }
        };
        for (key, _) in env::vars_os() {
            let name = key.to_string_lossy();
            if name.ends_with("_API_KEY")
                || name.ends_with("_TOKEN")
                || name.starts_with("TNY_OPENAI_OAUTH_")
            {
                command.env_remove(key);
            }
        }
        command
    }
}
