use tokio::process::Command;

// Fixed local programs for the human interface, independent of --remote.
pub enum Host {
    Browser,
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
