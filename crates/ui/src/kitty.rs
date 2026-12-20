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
    encoded(&B64.encode(bytes), cols, rows)
}

fn encoded(data: &str, cols: usize, rows: usize) -> String {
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

#[cfg(feature = "terminal")]
pub use preview::{Preview, image_reader, thumbnail};

#[cfg(feature = "terminal")]
mod preview {
    use super::{B64, Engine, encoded};
    use anyhow::Result;
    use image::{ImageFormat, ImageReader, Limits};
    use std::io::Cursor;
    pub fn image_reader(raw: &[u8]) -> Result<ImageReader<Cursor<&[u8]>>> {
        let mut reader = ImageReader::new(Cursor::new(raw)).with_guessed_format()?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(16384);
        limits.max_image_height = Some(16384);
        limits.max_alloc = Some(128 << 20);
        reader.limits(limits);
        Ok(reader)
    }

    pub struct Preview {
        data: String,
        width: usize,
        height: usize,
    }

    impl Preview {
        pub fn base64(&self) -> &str {
            &self.data
        }

        pub fn fit(&self, max_cols: usize, max_rows: usize) -> (usize, usize) {
            let max_cols = max_cols.clamp(1, 4096);
            let rows = (self.height * max_cols / (self.width * 2)).clamp(1, max_rows.max(1));
            let cols = max_cols.min((self.width * rows * 2 / self.height).max(1));
            (cols, rows)
        }

        pub fn render(&self, max_cols: usize, max_rows: usize) -> String {
            let (cols, rows) = self.fit(max_cols, max_rows);
            encoded(&self.data, cols, rows)
        }
    }

    pub fn thumbnail(raw: &[u8]) -> Result<Preview> {
        let image = image_reader(raw)?.decode()?;
        let image = if image.width() > 880 || image.height() > 440 {
            image.thumbnail(880, 440)
        } else {
            image
        };
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, ImageFormat::Png)?;
        Ok(Preview {
            data: B64.encode(png.into_inner()),
            width: image.width() as usize,
            height: image.height() as usize,
        })
    }
}
