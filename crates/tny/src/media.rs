use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use image::ImageFormat;
use std::{io::Read, path::Path};
use tny_kernel::journal::Media;
pub use tny_ui::kitty::Preview;
use tny_ui::kitty::image_reader;

const MAX: usize = 64 << 20;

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

pub fn thumbnail(item: &Media) -> Result<Preview> {
    tny_ui::kitty::thumbnail(&B64.decode(&item.data)?)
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
