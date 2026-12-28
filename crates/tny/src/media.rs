use crate::{config::Wire, provider::encode};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use image::ImageFormat;
use std::{
    fs::{File, OpenOptions},
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
use tny_kernel::journal::Media;
pub use tny_ui::kitty::Preview;
use tny_ui::kitty::image_reader;

const MAX: usize = 64 << 20;

pub fn image(name: String, raw: &[u8]) -> Result<Media> {
    ensure!(raw.len() <= 20 << 20, "image exceeds 20 MiB");
    let mime = match image::guess_format(raw) {
        Ok(ImageFormat::Jpeg) => "image/jpeg",
        Ok(ImageFormat::Png) => "image/png",
        Ok(ImageFormat::WebP) => "image/webp",
        Ok(ImageFormat::Gif) => "image/gif",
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

/// Where an open file is now, whatever its name has come to mean since.
fn location(file: &File) -> Result<PathBuf> {
    use std::os::fd::AsRawFd;
    let fd = file.as_raw_fd();
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStringExt;
        let mut path = vec![0u8; libc::PATH_MAX as usize];
        // SAFETY: F_GETPATH writes a C string of at most PATH_MAX bytes.
        let status = unsafe { libc::fcntl(fd, libc::F_GETPATH, path.as_mut_ptr()) };
        ensure!(status == 0, std::io::Error::last_os_error());
        path.truncate(path.iter().position(|&b| b == 0).unwrap_or(0));
        Ok(std::ffi::OsString::from_vec(path).into())
    }
    #[cfg(not(target_os = "macos"))]
    Ok(std::fs::read_link(format!("/proc/self/fd/{fd}"))?)
}

/// Read a file that a request on this wire can carry. `root` keeps it to one folder.
pub fn read(wire: Wire, path: &Path, root: Option<&Path>) -> Result<Media> {
    let name = path
        .file_name()
        .context("expected attachment filename")?
        .to_string_lossy()
        .to_string();
    let file = OpenOptions::new()
        .read(true)
        // Otherwise a named pipe would wait for a writer.
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .with_context(|| format!("open {name}"))?;
    if let Some(root) = root {
        ensure!(
            location(&file)?.starts_with(root),
            "outside the workspace {}",
            root.display()
        );
    }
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
    let item = Media {
        name,
        mime: mime.into(),
        data: B64.encode(raw),
    };
    // Once saved, one that no request can carry breaks every later resume.
    encode::part(wire, &item, None)?;
    Ok(item)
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
