use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use image::{ImageFormat, ImageReader, Limits};
use std::{
    io::{Cursor, Read},
    path::Path,
};
use tny_kernel::journal::Media;

const MAX: usize = 64 << 20;

fn image_reader(raw: &[u8]) -> Result<ImageReader<Cursor<&[u8]>>> {
    let mut reader = ImageReader::new(Cursor::new(raw)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 << 20);
    reader.limits(limits);
    Ok(reader)
}

pub fn image(name: String, raw: &[u8]) -> Result<Media> {
    ensure!(raw.len() <= 20 << 20, "image exceeds 20 MiB");
    let mime = match image::guess_format(raw)? {
        ImageFormat::Jpeg => "image/jpeg",
        ImageFormat::Png => "image/png",
        ImageFormat::WebP => "image/webp",
        ImageFormat::Gif => "image/gif",
        _ => bail!("use PNG, JPEG, GIF or WebP"),
    };
    let (w, h) = image_reader(raw)?.into_dimensions()?;
    ensure!(
        w != 0 && h != 0 && w <= 16384 && h <= 16384 && u64::from(w) * u64::from(h) <= 32000000,
        "image too large"
    );
    Ok(Media {
        name,
        mime: mime.into(),
        data: B64.encode(raw),
    })
}

pub fn read(path: &Path) -> Result<Media> {
    let name = path
        .file_name()
        .context("expected attachment filename")?
        .to_string_lossy()
        .to_string();
    let file = std::fs::File::open(path).with_context(|| format!("open {name}"))?;
    ensure!(file.metadata()?.is_file(), "expected a regular file");
    let mut raw = Vec::new();
    file.take(MAX as u64 + 1).read_to_end(&mut raw)?;
    ensure!(
        !raw.is_empty() && raw.len() <= MAX,
        "attachment is empty or exceeds 64 MiB"
    );
    let ext = path
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mime = match ext.as_str() {
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "pcm" => "audio/pcm",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        _ => return image(name, &raw),
    };
    ensure!(
        !mime.starts_with("audio") || raw.len() <= 37 << 20,
        "audio exceeds data URL limit"
    );
    Ok(Media {
        name,
        mime: mime.into(),
        data: B64.encode(raw),
    })
}

pub struct Preview {
    png: Vec<u8>,
    width: usize,
    height: usize,
}

impl Preview {
    pub fn render(&self, max_cols: usize, max_rows: usize) -> String {
        let rows = (self.height * max_cols / (self.width * 2)).clamp(1, max_rows.max(1));
        let cols = max_cols.min((self.width * rows * 2 / self.height).max(1));
        tny_ui::kitty::png(&self.png, cols, rows)
    }
}

pub fn thumbnail(item: &Media) -> Result<Preview> {
    let raw = B64.decode(&item.data)?;
    let image = image_reader(&raw)?.decode()?;
    let image = if image.width() > 880 || image.height() > 440 {
        image.thumbnail(880, 440)
    } else {
        image
    };
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, ImageFormat::Png)?;
    Ok(Preview {
        png: png.into_inner(),
        width: image.width() as usize,
        height: image.height() as usize,
    })
}
pub async fn display(ws: &tny_kernel::terminal::Workspace, cmd: String) -> Result<Preview> {
    let words = shlex::split(&cmd).context("invalid quoting")?;
    ensure!(words.len() == 3, "use tny display 'image path'");
    let path = tny_kernel::terminal::quote(&words[2]);
    let out = ws
        .run(
            &format!("f={path}; test -f \"$f\" && head -c 16777217 < \"$f\" | base64"),
            24 << 20,
            std::time::Duration::from_secs(25),
        )
        .await?;
    ensure!(out.ok && !out.truncated, "could not read workspace image");
    tokio::task::spawn_blocking(move || {
        let data = out.text.replace(['\n', '\r'], "");
        ensure!(
            data.len() <= (16usize << 20).div_ceil(3) * 4,
            "display supports up to 16 MiB"
        );
        let raw = B64.decode(&data)?;
        ensure!(raw.len() <= 16 << 20, "display supports up to 16 MiB");
        thumbnail(&image(words[2].clone(), &raw)?)
    })
    .await?
}
