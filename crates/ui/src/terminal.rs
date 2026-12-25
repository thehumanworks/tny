//! POSIX-only driver. The terminal is a separate channel from stdin source
//! bytes and stdout JSON. No terminal sequences ever traverse a result pipe.
use crate::display::{self, ImageMode, Terminal};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{File, OpenOptions},
    io::{self, IsTerminal, Write},
    os::fd::AsFd,
    time::{Duration, Instant},
};
use tny_ui::{
    CLEAR,
    input::{self, Input, Key, Mode},
    kitty, palette,
    ui::{Images, Theme},
};
use tokio::signal::unix::{SignalKind, signal};

pub async fn interruptible<T>(work: impl Future<Output = Result<T>>, cancelled: T) -> Result<T> {
    let mut stop = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    // Install the handlers before entering raw mode. Dropping work releases
    // the input reader and screen even if a paste or socket read is partial.
    tokio::select! {
        biased;
        _ = stop.recv() => Ok(cancelled),
        _ = hangup.recv() => Ok(cancelled),
        _ = interrupt.recv() => Ok(cancelled),
        result = work => result,
    }
}

pub struct Screen {
    _mode: Mode,
    output: File,
    terminal: Terminal,
    probe: Option<Instant>,
    present: Option<Instant>,
    confirmed: bool,
    canvas: Option<String>,
    pub light: bool,
    previous: Vec<String>,
    cursor: Option<(usize, usize)>,
    dims: (usize, usize),
}

impl Screen {
    pub fn enter(probe: bool) -> Result<(Self, Input)> {
        ensure!(
            !display::dumb(),
            "this terminal cannot run a viewer, use render"
        );
        let (input, output) = if io::stdin().is_terminal() && io::stdout().is_terminal() {
            (
                File::from(io::stdin().as_fd().try_clone_to_owned()?),
                File::from(io::stdout().as_fd().try_clone_to_owned()?),
            )
        } else {
            let tty = OpenOptions::new()
                .read(true)
                .write(true)
                .open("/dev/tty")
                .context("open a controlling terminal for view or use render")?;
            // On Darwin /dev/tty may signal readiness with no input. Use
            // a separate open file description: setting O_NONBLOCK on a
            // clone would also make screen writes nonblocking.
            #[cfg(target_os = "macos")]
            let input = {
                use std::os::unix::fs::OpenOptionsExt;
                OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open("/dev/tty")?
            };
            #[cfg(not(target_os = "macos"))]
            let input = tty.try_clone()?;
            (input, tty)
        };
        let screen = Self::setup(input.try_clone()?, output, probe)?;
        Ok((screen, Input::from_file(input)?))
    }

    fn setup(input: File, output: File, probe: bool) -> Result<Self> {
        let terminal = Terminal::detect(output.is_terminal());
        let mut screen = Self {
            _mode: Mode::enter_on(input, output.try_clone()?, true)?,
            output,
            terminal,
            probe: None,
            present: None,
            confirmed: false,
            canvas: None,
            light: false,
            previous: Vec::new(),
            cursor: None,
            dims: (0, 0),
        };
        write!(
            screen.output,
            "\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[?1002h\x1b[?1006h"
        )?;
        if probe && terminal.query {
            screen.output.write_all(kitty::QUERY.as_bytes())?;
            screen.probe = Some(Instant::now());
        }
        screen.output.flush()?;
        Ok(screen)
    }

    pub fn size(&self) -> (usize, usize) {
        input::size_on(&self.output)
    }

    pub fn colour(&self) -> bool {
        self.terminal.colour
    }

    pub fn copy(&mut self, text: &str) -> &'static str {
        tny_ui::clipboard::copy(text, &mut self.output).unwrap_or("Copy failed")
    }

    pub fn set_theme(&mut self, theme: &Theme) {
        self.canvas = Some(if self.colour() {
            theme.base_ansi()
        } else {
            String::new()
        });
        self.invalidate();
    }

    pub fn images(&self, requested: ImageMode) -> Images {
        self.terminal.images(requested, self.confirmed)
    }

    /// Start on the fallback immediately. A slow response can never stall
    /// input or leak into a form. A reply after the window is ignored.
    pub fn consume(&mut self, key: &Key) -> io::Result<bool> {
        match key {
            Key::Graphics => {
                if self
                    .probe
                    .take()
                    .is_some_and(|t| t.elapsed() <= Duration::from_millis(350))
                {
                    self.confirmed = true;
                    self.invalidate();
                }
            }
            Key::Palette => {
                self.output.write_all(palette::QUERY.as_bytes())?;
                self.output.flush()?;
            }
            Key::Osc(s) => {
                if let Some(light) = palette::light_background(s)
                    && self.light != light
                {
                    self.light = light;
                    self.invalidate();
                }
            }
            Key::Ignore | Key::Alternate(_) | Key::Cursor(_) => {}
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub fn invalidate(&mut self) {
        self.previous.clear();
        self.dims = (0, 0);
    }

    /// Kitty 0.48 can leave a fragmented upload invisible until the next
    /// terminal update when the caret is hidden. Reassert the already-reset
    /// style once after the upload. Never delay input or resend image data.
    pub async fn next_byte(&mut self, input: &mut Input) -> io::Result<Option<u8>> {
        if let Some(deadline) = self.present {
            tokio::select! {
                byte = input.byte() => return Ok(byte),
                _ = tokio::time::sleep_until(deadline.into()) => {
                    self.present = None;
                    self.output.write_all(CLEAR.as_bytes())?;
                    self.output.flush()?;
                }
            }
        }
        Ok(input.byte().await)
    }

    pub fn paint(
        &mut self,
        dims: (usize, usize),
        left: usize,
        rows: Vec<String>,
        cursor: Option<(usize, usize)>,
    ) -> io::Result<()> {
        // Erasing text with EL leaves Kitty graphics in place. If an upload
        // moves, changes or disappears, clear the owned alternate screen (ED)
        // and repaint all surviving images. Edits elsewhere stay incremental.
        let clear = self.dims != dims
            || self.previous.len() != rows.len()
            || (self.confirmed
                && self
                    .previous
                    .iter()
                    .zip(&rows)
                    .any(|(old, new)| old != new && old.contains("\x1b_Ga=T,")));
        // Background-color erase fills the space outside the text spans.
        // Keep this confined to our alternate screen. Legacy cards retain
        // their terminal palette and NO_COLOR leaves the default untouched.
        let canvas = self.canvas.as_deref().unwrap_or_default();
        let mut bytes = String::new();
        if clear {
            bytes.push_str(canvas);
            bytes.push_str("\x1b[2J");
            if !canvas.is_empty() {
                bytes.push_str(CLEAR);
            }
        }
        for (i, row) in rows.iter().take(dims.1).enumerate() {
            if (!clear && self.previous[i] == *row) || (clear && row.is_empty()) {
                continue;
            }
            use std::fmt::Write;
            let _ = write!(
                bytes,
                "\x1b[{};{}H{canvas}\x1b[2K{row}{CLEAR}",
                i + 1,
                left + 1
            );
        }
        if bytes.is_empty() && !clear && self.cursor == cursor {
            return Ok(());
        }
        self.previous = rows;
        self.dims = dims;
        self.cursor = cursor;
        bytes.insert_str(0, "\x1b[?2026h\x1b[?25l");
        if let Some((x, y)) = cursor.filter(|(x, y)| *x + left < dims.0 && *y < dims.1) {
            use std::fmt::Write;
            let _ = write!(bytes, "\x1b[{};{}H\x1b[?25h", y + 1, x + left + 1);
        } else {
            bytes.push_str("\x1b[H");
        }
        bytes.push_str("\x1b[?2026l");
        if self.canvas.is_none() && self.light {
            bytes = String::from_utf8_lossy(&palette::on_light(bytes.as_bytes())).into_owned();
        }
        if self.terminal.indexed {
            bytes = palette::indexed(&bytes);
        }
        if let Err(error) = self.output.write_all(bytes.as_bytes()) {
            // Only a short write can leave a synchronous update open.
            let _ = self.output.write_all(b"\x1b[?2026l");
            return Err(error);
        }
        self.output.flush()?;
        if self.confirmed && bytes.contains("\x1b_Ga=T,") {
            // The frame is already flushed. An earlier follow-up can be
            // coalesced with the upload by a busy software renderer.
            self.present = Some(Instant::now() + Duration::from_millis(250));
        } else if clear {
            self.present = None;
        }
        Ok(())
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.output.write_all(b"\x1b[?1002l\x1b[?1006l\x1b[?1049l");
        let _ = self.output.flush();
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn unwind_restores_the_terminal() {
    use std::{
        io::Read,
        os::fd::{AsRawFd, FromRawFd},
        ptr,
    };
    fn flags(tty: &File) -> (libc::tcflag_t, libc::tcflag_t, libc::cc_t, libc::cc_t) {
        // SAFETY: a successful tcgetattr initializes the provided structure.
        let t = unsafe {
            let mut t = std::mem::MaybeUninit::uninit();
            assert_eq!(libc::tcgetattr(tty.as_raw_fd(), t.as_mut_ptr()), 0);
            t.assume_init()
        };
        (
            t.c_lflag,
            t.c_iflag,
            t.c_cc[libc::VMIN],
            t.c_cc[libc::VTIME],
        )
    }
    // SAFETY: openpty writes two distinct owned descriptors on success.
    // Both files stay alive until all checks have completed.
    let (mut master, slave) = unsafe {
        let (mut master, mut slave) = (-1, -1);
        assert_eq!(
            libc::openpty(
                &mut master,
                &mut slave,
                ptr::null_mut(),
                ptr::null(),
                ptr::null()
            ),
            0
        );
        (File::from_raw_fd(master), File::from_raw_fd(slave))
    };
    let saved = flags(&slave);
    let screen = Screen::setup(
        slave.try_clone().unwrap(),
        slave.try_clone().unwrap(),
        false,
    )
    .unwrap();
    assert_ne!(flags(&slave), saved);
    let failure = std::panic::catch_unwind(move || {
        let _screen = screen;
        panic!("simulated failure during frame preparation");
    });
    assert!(failure.is_err());
    assert_eq!(flags(&slave), saved);
    drop(slave);
    // Linux PTYs report EIO after the last slave closes. Drain all bytes
    // first to test cursor visibility and wrapping as well as termios.
    let mut bytes = Vec::new();
    if let Err(error) = master.read_to_end(&mut bytes) {
        assert_eq!(error.raw_os_error(), Some(libc::EIO));
    }
    let transcript = String::from_utf8(bytes).unwrap();
    let (_, restored) = transcript.split_once("\x1b[?1049l").unwrap();
    assert!(restored.contains("\x1b[?25h") && restored.contains("\x1b[?7h"));
}
