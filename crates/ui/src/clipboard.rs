//! Clipboard writes are host effects, never document events or model actions.
mod host;
use base64::{Engine, engine::general_purpose::STANDARD};
use host::Writer;
use std::{
    env,
    io::{self, Write},
    process::Stdio,
};

/// OSC 52 targets the terminal user's clipboard, including over SSH.
pub fn osc52(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", STANDARD.encode(text))
}

fn pipe(writer: Writer, bytes: &[u8]) -> bool {
    let Ok(mut child) = writer
        .command()
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let sent = child
        .stdin
        .take()
        .is_some_and(|mut input| input.write_all(bytes).is_ok());
    child.wait().is_ok_and(|s| s.success()) && sent
}

fn local(text: &str) -> bool {
    let has = |name| env::var_os(name).is_some();
    if has("SSH_TTY") || has("SSH_CONNECTION") || has("SSH_CLIENT") {
        return false;
    }
    if cfg!(target_os = "macos") {
        return pipe(Writer::Mac, text.as_bytes());
    }
    if cfg!(windows) || has("WSL_DISTRO_NAME") {
        let wide: Vec<_> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        if pipe(Writer::Windows, &wide) {
            return true;
        }
    }
    (has("WAYLAND_DISPLAY") && pipe(Writer::Wayland, text.as_bytes()))
        || (has("DISPLAY")
            && (pipe(Writer::Xclip, text.as_bytes()) || pipe(Writer::Xsel, text.as_bytes())))
}

/// Write only in response to a physical copy action. Use the terminal descriptor,
/// which can differ from stdout for JSON and MCP viewers.
pub fn copy(text: &str, mut terminal: impl Write) -> io::Result<&'static str> {
    if local(text) {
        return Ok("Copied");
    }
    terminal.write_all(osc52(text).as_bytes())?;
    terminal.flush()?;
    Ok("Copy sent to terminal")
}

#[test]
fn terminal_copy_is_one_encoded_write() {
    let text = "界\t a\n\x1b]52;c;?\x07";
    let packet = osc52(text);
    let data = packet
        .strip_prefix("\x1b]52;c;")
        .unwrap()
        .strip_suffix('\x07')
        .unwrap();
    assert_eq!(STANDARD.decode(data).unwrap(), text.as_bytes());
}
