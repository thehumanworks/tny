use super::*;

pub const QUERY: &str = "\x1b]11;?\x1b\\";

// OSC 11 reports the terminal background, even if it differs from the OS theme.
pub fn light_background(report: &str) -> Option<bool> {
    let mut rgb = report.strip_prefix("11;rgb:")?.split('/');
    let mut luminance = 0;
    for weight in [2126, 7152, 722] {
        let part = rgb.next()?;
        if !(1..=4).contains(&part.len()) || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let max = (1 << (part.len() * 4)) - 1;
        luminance += weight * (u32::from_str_radix(part, 16).ok()? * 255 / max);
    }
    rgb.next().is_none().then_some(luminance >= 140 * 10000)
}

// Change only Tiny's SGR colors. Scrollback, images and terminal messages stay intact.
pub fn on_light(frame: &[u8]) -> Vec<u8> {
    const MAP: &[(&str, &str)] = &[
        (INK, "\x1b[38;2;26;42;53m"),
        (SOFT, "\x1b[38;2;69;88;107m"),
        (FAINT, "\x1b[38;2;108;126;144m"),
        (SKY, "\x1b[38;2;7;89;157m"),
        (MINT, "\x1b[38;2;3;106;81m"),
        (LILAC, "\x1b[38;2;100;63;166m"),
        (AMBER, "\x1b[38;2;143;76;5m"),
        (ROSE, "\x1b[38;2;174;45;67m"),
        (FOCUS, "\x1b[48;2;217;235;245m"),
        (PANEL, "\x1b[48;2;236;242;247m"),
    ];
    let mut out = Vec::with_capacity(frame.len());
    let mut segments = frame.split(|b| *b == 27);
    out.extend_from_slice(segments.next().unwrap_or_default());
    for segment in segments {
        if let Some((color, rest)) = MAP.iter().find_map(|(dark, light)| {
            segment
                .strip_prefix(&dark.as_bytes()[1..])
                .map(|rest| (*light, rest))
        }) {
            out.extend_from_slice(color.as_bytes());
            out.extend_from_slice(rest);
        } else {
            out.push(27);
            out.extend_from_slice(segment);
        }
    }
    out
}

#[test]
fn background_precision_and_graphics() {
    assert_eq!(light_background("11;rgb:ff/ea/f3"), Some(true));
    assert_eq!(light_background("11;rgb:1010/1717/2121"), Some(false));
    assert_eq!(light_background("11;rgb:x/y/z"), None);
    let png = kitty::png(&[42; 8000], 40, 2);
    let frame = format!("{SKY}hi{CLEAR}{png}");
    assert_eq!(
        on_light(frame.as_bytes()),
        format!("\x1b[38;2;7;89;157mhi{CLEAR}{png}").as_bytes()
    );
}

/// Strip our own SGR styles from a rendered text row.
pub fn plain(row: &str) -> String {
    let mut segments = row.split('\x1b');
    let mut text = String::from(segments.next().unwrap_or_default());
    for segment in segments {
        if let Some((_, rest)) = segment.split_once('m') {
            text.push_str(rest);
        }
    }
    text
}
