use super::single;
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use std::fmt::Write;

pub const QUERY: &str = "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\";
pub fn clipboard() -> String {
    format!(
        "\x1b]5522;type=read;{}\x1b\\",
        B64.encode("image/png image/jpeg image/webp image/gif text/plain")
    )
}

pub fn notify(id: &str, text: &str) -> String {
    let key: String = id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(24)
        .collect();
    format!(
        "\x1b]99;i=tny{key}:e=1:a=focus;{}\x1b\\",
        B64.encode(single(text))
    )
}

pub fn png(bytes: &[u8], cols: usize, rows: usize) -> String {
    let data = B64.encode(bytes);
    let mut chunks = data.as_bytes().chunks(4096).peekable();
    let mut options = format!("a=T,t=d,f=100,q=2,c={},r={},", cols.max(1), rows.max(1));
    let mut out = String::new();
    while let Some(chunk) = chunks.next() {
        let more = u8::from(chunks.peek().is_some());
        let _ = write!(
            out,
            "\x1b_G{options}m={more};{}\x1b\\",
            std::str::from_utf8(chunk).unwrap()
        );
        options.clear();
    }
    out
}

#[test]
fn large_png_reassembles_from_kitty_chunks() {
    let raw = vec![88; 8195];
    let s = png(&raw, 24, 9);
    let mut encoded = String::new();
    for packet in s.split_terminator("\x1b\\") {
        let (opts, payload) = packet.split_once(';').unwrap();
        assert_eq!(
            encoded.is_empty(),
            opts.contains("a=T,t=d,f=100,q=2,c=24,r=9")
        );
        assert!(payload.len() <= 4096);
        encoded.push_str(payload);
    }
    assert_eq!(s.matches("m=0").count(), 1);
    assert_eq!(B64.decode(encoded).unwrap(), raw);
}
