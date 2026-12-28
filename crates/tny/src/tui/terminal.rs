use super::{App, Event, Update, WorkerId};
use crate::host::Host;
use crate::rex::{self, State};
use crate::{
    config::{Config, var},
    media,
};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use std::{
    ffi::OsString,
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tny_kernel::journal::Media;
use tny_ui::{self as ui, kitty};

struct Clipboard {
    worker: WorkerId,
    started: Instant,
    image: Vec<u8>,
    mime: String,
    text: Vec<u8>,
}
pub struct Features {
    rex: bool,
    token: Option<OsString>,
    graphics: bool,
    pub focused: bool,
    clipboard: Option<Clipboard>,
}

fn sign(body: &str, token: &[u8]) -> String {
    let mut digest = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
    digest.update(body.as_bytes());
    digest.update(b":");
    digest.update(token);
    let mac = digest
        .finish()
        .as_ref()
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect::<String>();
    format!("\x1b]7577;{body}:mac={mac}\x1b\\")
}

impl Features {
    pub fn new() -> Self {
        let token = std::env::var_os("OSC7577_TOKEN").filter(|s| !s.is_empty());
        let term = var("TERM_PROGRAM").unwrap_or_default().to_ascii_lowercase();
        let rex = term.contains("rex") || var("REX_SESSION_ID").is_some() || token.is_some();
        let graphics = rex
            || var("KITTY_WINDOW_ID").is_some()
            || var("TERM").is_some_and(|t| t.contains("kitty"))
            || matches!(term.as_str(), "kitty" | "ghostty" | "wezterm");
        Self {
            rex,
            token,
            graphics,
            focused: true,
            clipboard: None,
        }
    }
    fn resume(&self, out: &mut String, argv: &[String], dir: &str) {
        if let Some(token) = &self.token {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let body = rex::resume_body(std::process::id(), now, argv, dir);
            out.push_str(&sign(&body, token.as_bytes()));
        }
    }
    pub(super) fn clear_resume(&self, out: &mut String) {
        self.resume(out, &[], "");
    }
    pub(super) fn graphics(&mut self) {
        self.graphics = true;
    }
}

fn resume_args(cfg: &Config, id: &str, fullscreen: bool) -> Vec<String> {
    let mut args = vec!["tny".into(), "--resume".into(), id.into()];
    args.extend(cfg.provider_args());
    for (name, value) in [
        ("remote", &cfg.remote),
        ("remote-cwd", &cfg.remote_cwd),
        ("effort", &cfg.effort),
    ] {
        if let Some(v) = value {
            args.push(format!("--{name}={v}"));
        }
    }
    if fullscreen {
        args.push("--fullscreen".into());
    }
    if cfg.confirm {
        args.push("--permission-mode=ask".into());
    }
    if cfg.max_steps > 0 {
        args.push(format!("--max-steps={}", cfg.max_steps));
    }
    args
}

// With alternate-screen disabled, reflowing a temporary viewer would add its
// rows to tmux history. Let tmux own scrolling and honor the user's key table.
// -N forbids starting a server. if-shell -F evaluates only a tmux format.
pub(super) async fn tmux_history(wheel: bool) -> bool {
    let Some(id) = var("TMUX_PANE")
        .filter(|_| var("TMUX").is_some())
        .and_then(|p| p.strip_prefix('%')?.parse::<u32>().ok())
    else {
        return false;
    };
    // A wheel event may target a pane other than the focused pane.
    let pane = format!("%{id}");
    let scroll = if wheel {
        format!("copy-mode -e -t {pane} ; send-keys -t {pane} -X -N 3 scroll-up")
    } else {
        format!("copy-mode -eu -t {pane}")
    };
    let mut cmd = Host::Tmux.command();
    cmd.kill_on_drop(true).args([
        "-N",
        "if-shell",
        "-F",
        "-t",
        &pane,
        "#{&&:#{history_size},#{==:#{alternate-screen},0}}",
        &format!("{scroll} ; display-message -p paged"),
    ]);
    matches!(
        tokio::time::timeout(Duration::from_millis(250), cmd.output()).await,
        Ok(Ok(out)) if out.status.success() && out.stdout == b"paged\n"
    )
}

async fn clipboard() -> Result<Media> {
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = Host::Pasteboard.command();
        c.args([
            "-l",
            "JavaScript",
            "-e",
            r#"
            ObjC.import("AppKit")
            const pb = $.NSPasteboard.generalPasteboard
            const png = pb.dataForType($.NSPasteboardTypePNG)
            if (!png || !png.length) throw new Error("no image")
            ObjC.unwrap(png.base64EncodedStringWithOptions(0))
        "#,
        ]);
        c
    } else if var("WAYLAND_DISPLAY").is_some() {
        let mut c = Host::Wayland.command();
        c.args(["--no-newline", "-t", "image/png"]);
        c
    } else {
        let mut c = Host::X11.command();
        c.args(["-selection", "clipboard", "-t", "image/png", "-o"]);
        c
    };
    let out =
        tokio::time::timeout(Duration::from_secs(5), cmd.kill_on_drop(true).output()).await??;
    ensure!(
        out.status.success(),
        "no clipboard image · use /attach PATH"
    );
    let bytes = if cfg!(target_os = "macos") {
        B64.decode(std::str::from_utf8(&out.stdout)?.trim())?
    } else {
        out.stdout
    };
    media::image("clipboard.png".into(), &bytes)
}

impl App {
    pub(super) fn resume_record(&mut self) {
        let a = &self.work[self.active];
        if a.cfg.ephemeral || a.id.len() != 16 {
            self.term.clear_resume(&mut self.screen.controls);
        } else {
            self.term.resume(
                &mut self.screen.controls,
                &resume_args(&a.cfg, &a.id, self.screen.fullscreen),
                &a.cfg.cwd.to_string_lossy(),
            );
        }
    }
    pub(super) fn publish(&mut self, i: usize, state: State, msg: &str) {
        let a = &self.work[i];
        let out = &mut self.screen.controls;
        if self.term.rex {
            out.push_str(&rex::status(
                Some(&format!("job{}", a.key.0)),
                state,
                &a.title,
                msg,
            ));
            if i == self.active {
                out.push_str(&rex::status(None, state, "Tiny", msg));
            }
        } else if !self.term.focused
            && matches!(state, State::Done | State::Permission | State::Error)
        {
            out.push_str(&kitty::notify(&a.id, &format!("Tiny · {msg}")));
        }
    }
    pub(super) fn intro(&mut self) {
        use ui::{BOLD, CLEAR, LILAC, MINT, SKY};

        let cfg = self.cfg();
        let provider = ui::single(&cfg.provider);
        let status = cfg
            .status()
            .unwrap_or_else(|_| "account unavailable".into());
        let location = ui::single(&cfg.workspace().label());
        let w = self.screen.dims.0;
        if !self.term.graphics {
            self.screen.controls.push_str(kitty::QUERY);
        }
        if !self.term.rex {
            self.screen.controls.push_str(rex::QUERY);
        }
        let version = env!("CARGO_PKG_VERSION");
        let status = ui::single(&status);
        let account = if provider == status {
            status
        } else {
            format!("{provider}  ·  {status}")
        };
        // The masthead is committed to scrollback. Keep the same four rows
        // when a phone keyboard opens or a terminal switches to inline mode.
        let wide = w >= 54;
        let room = if wide { w - 12 } else { w - 2 };
        // Prefer the longest complete path suffix containing the checkout.
        let mut path = location.as_str();
        while ui::cells(path) + usize::from(path != location) > room {
            let Some((_, next)) = path.trim_start_matches('/').split_once('/') else {
                break;
            };
            path = &path[path.len() - next.len() - 1..];
        }
        let path = if path == location {
            ui::clip(path, room)
        } else {
            format!("…{}", ui::clip(path, room - 1))
        };
        let path = if let Some((parent, name)) = path.rsplit_once('/') {
            format!("{parent}/{BOLD}{name}{CLEAR}")
        } else {
            format!("{BOLD}{path}{CLEAR}")
        };
        // This text reaches scrollback before the OSC 11 reply. Inherit
        // the terminal foreground so it's readable on either background.
        let brand = format!("{BOLD}tny{CLEAR}  {version}");
        let account = ui::clip(&account, room);
        let intro = if wide {
            [
                format!("   {MINT}▄██▄{CLEAR}    {brand}"),
                format!("  {MINT}██▀{SKY}▀██{CLEAR}   {path}"),
                format!("  {SKY}▀██{LILAC}██▀{CLEAR}   {account}"),
            ]
        } else {
            [
                format!(" {MINT}▞{SKY}▚{CLEAR}  {brand}"),
                format!(" {path}"),
                format!(" {account}"),
            ]
        };
        self.screen.print(format!("{}\n", intro.join("\n")));
        if let Some(remote) = &self.cfg().remote {
            self.screen.print(format!(
                " remote {}  ·  {}",
                ui::single(remote),
                ui::single(self.cfg().remote_cwd.as_deref().unwrap_or("~"))
            ));
        }
    }

    pub(super) fn paste_image(&mut self) {
        let worker = self.work[self.active].key;
        if self.term.graphics && !self.term.rex {
            self.term.clipboard = Some(Clipboard {
                worker,
                started: Instant::now(),
                image: vec![],
                mime: String::new(),
                text: vec![],
            });
            self.screen.controls.push_str(&kitty::clipboard());
            self.alert = Some("Requesting clipboard · paste a file path or /attach".into());
        } else {
            let tx = self.tx.clone();
            tokio::spawn(async move {
                let _ = tx.send(Update::Worker(worker, Event::Pasted(clipboard().await)));
            });
        }
    }

    pub(super) fn osc(&mut self, s: &str) -> Result<()> {
        if let Some(light) = ui::palette::light_background(s) {
            self.screen.light = light;
            return Ok(());
        }
        if s.starts_with("7501;?") {
            self.term.rex = true;
            self.publish(self.active, State::Idle, "Ready");
            return Ok(());
        }
        let Some(packet) = s.strip_prefix("5522;") else {
            return Ok(());
        };
        let Some(buf) = &mut self.term.clipboard else {
            return Ok(());
        };
        if buf.started.elapsed() > Duration::from_secs(30) {
            self.term.clipboard = None;
            return Ok(());
        }
        let (meta, body) = packet.split_once(';').unwrap_or((packet, ""));
        let value = |key: &str| {
            meta.split(':')
                .find_map(|x| x.strip_prefix(key))
                .unwrap_or("")
        };
        if value("type=") != "read" {
            return Ok(());
        }
        match value("status=") {
            "OK" => {}
            "DATA" => {
                ensure!(
                    buf.image.len() + buf.text.len() <= 24 << 20,
                    "clipboard too large"
                );
                let mime = String::from_utf8(B64.decode(value("mime="))?)?;
                if mime.starts_with("image/") && (buf.mime.is_empty() || buf.mime == mime) {
                    buf.mime = mime;
                    buf.image.extend(B64.decode(body)?);
                } else if mime == "text/plain" {
                    buf.text.extend(B64.decode(body)?);
                }
            }
            "DONE" => {
                let buf = self.term.clipboard.take().unwrap();
                self.alert = None;
                let Some(i) = self.position(buf.worker) else {
                    return Ok(());
                };
                if buf.image.is_empty() {
                    self.paste(i, &buf.text)?;
                } else {
                    self.attach(i, media::image("clipboard".into(), &buf.image)?)?;
                }
            }
            _ => {
                self.term.clipboard = None;
                self.alert = Some("Clipboard unavailable · /attach PATH".into());
            }
        }
        Ok(())
    }

    pub(super) fn show_image(&mut self, i: usize, preview: media::Preview) {
        if self.term.graphics {
            let (w, h) = self.screen.dims;
            self.line(
                i,
                preview.render(w.saturating_sub(4).min(112), h.saturating_sub(6).min(32)),
            );
        }
    }

    pub(super) fn attach(&mut self, i: usize, item: Media) -> Result<()> {
        let total = self.work[i]
            .media
            .iter()
            .map(|m| m.data.len())
            .sum::<usize>()
            + item.data.len();
        ensure!(
            self.work[i].media.len() < 12 && total <= 96 << 20,
            "too many attachments"
        );
        if item.mime.starts_with("image/") && i == self.active && self.term.graphics {
            let preview = media::thumbnail(&item)?;
            self.screen
                .print(preview.render(self.screen.dims.0.saturating_sub(4).min(50), 10));
        }
        self.line(
            i,
            format!(
                " {}◈ {}  {}{}",
                ui::MINT,
                ui::single(&item.name),
                ui::SOFT,
                item.mime
            ),
        );
        self.work[i].media.push(item);
        Ok(())
    }

    pub(super) fn paste(&mut self, i: usize, raw: &[u8]) -> Result<()> {
        if image::guess_format(raw).is_ok() {
            return self.attach(i, media::image("pasted image".into(), raw)?);
        }
        let text = std::str::from_utf8(raw)?.trim_end_matches('\0');
        if let Some((prefix, data)) = text.trim().split_once(";base64,")
            && prefix.starts_with("data:image/")
        {
            return self.attach(i, media::image("pasted image".into(), &B64.decode(data)?)?);
        }
        if text.len() <= 8192 {
            let trimmed = text.trim();
            let path = if trimmed.starts_with("file://") {
                url::Url::parse(trimmed)
                    .ok()
                    .and_then(|url| url.to_file_path().ok())
            } else if trimmed.starts_with(['/', '\'', '"']) {
                Some(PathBuf::from(
                    trimmed.trim_matches(['\'', '"']).replace("\\ ", " "),
                ))
            } else {
                None
            };
            if let Some(path) = path
                && path.is_absolute()
                && path.is_file()
                && let Ok(item) = media::read(self.work[i].cfg.wire, &path, None)
            {
                return self.attach(i, item);
            }
        }
        ensure!(text.len() <= 4 << 20, "clipboard text exceeds 4 MiB");
        let e = &mut self.work[i].editor;
        if !e.literal
            && e.at == e.text.len()
            && e.form.is_none()
            && matches!(
                e.text.as_str(),
                "/goals cancel "
                    | "/goals show "
                    | "/goals resume "
                    | "/goals keep "
                    | "/goals forget "
            )
            && tny_kernel::store::name(text.trim()).is_ok()
        {
            e.pasted_goal = Some(format!("{}{}", e.text, text.trim()));
        }
        e.literal = true;
        e.insert(&ui::clean(&text.replace("\r\n", "\n").replace('\r', "\n")).replace('\t', "    "));
        e.hidden = true;
        if self.active == i {
            self.refresh();
        }
        Ok(())
    }
}
