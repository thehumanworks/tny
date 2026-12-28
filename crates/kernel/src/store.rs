use crate::journal;
use anyhow::{Context, Result, ensure};
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{OpenOptionsExt, PermissionsExt},
    },
    path::Path,
};

pub fn name(s: &str) -> Result<&str> {
    ensure!(
        !s.is_empty()
            && s.len() <= 64
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
        "use letters, digits, - or _ for a name"
    );
    Ok(s)
}

pub fn private(path: &Path) -> Result<File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .with_context(|| format!("open {}", path.display()))
}

/// Write and sync `tmp`, then rename it, so `path` is always complete. A
/// failure leaves no `tmp` behind, and an existing one is never replaced.
pub fn publish_via(
    tmp: &Path,
    path: &Path,
    data: impl AsRef<[u8]>,
    mode: Option<u32>,
) -> Result<()> {
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(tmp)
        .with_context(|| format!("create {}", tmp.display()))?;
    let result = (|| -> Result<()> {
        f.write_all(data.as_ref())?;
        if let Some(mode) = mode {
            f.set_permissions(fs::Permissions::from_mode(mode & 0o777))?;
        }
        f.sync_all()?;
        Ok(fs::rename(tmp, path)?)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

/// Replace a file atomically.
pub fn publish(path: &Path, data: impl AsRef<[u8]>) -> Result<()> {
    let dir = path.parent().context("invalid state path")?;
    fs::create_dir_all(dir)?;
    // A random name, because process IDs come back and a killed process can
    // leave its file.
    let tmp = dir.join(format!(".stage-{}", journal::id()?));
    publish_via(&tmp, path, data, None)?;
    Ok(File::open(dir)?.sync_all()?)
}

/// Rename without discarding a file: swap the two, or fail if `to` exists.
/// Returns false if the filesystem can do neither.
pub fn rename_keeping(from: &Path, to: &Path, swap: bool) -> io::Result<bool> {
    let a = CString::new(from.as_os_str().as_bytes())?;
    let b = CString::new(to.as_os_str().as_bytes())?;
    #[cfg(target_os = "macos")]
    let status = {
        let flag = if swap {
            libc::RENAME_SWAP
        } else {
            libc::RENAME_EXCL
        };
        // SAFETY: both paths are valid C strings for the length of the call.
        unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), flag) }
    };
    #[cfg(not(target_os = "macos"))]
    let status = {
        let flag = if swap {
            libc::RENAME_EXCHANGE
        } else {
            libc::RENAME_NOREPLACE
        };
        let cwd = libc::AT_FDCWD;
        // SAFETY: both paths are valid C strings for the length of the call.
        unsafe { libc::syscall(libc::SYS_renameat2, cwd, a.as_ptr(), cwd, b.as_ptr(), flag) }
    };
    if status == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP) => Ok(false),
        _ => Err(error),
    }
}

pub fn read(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
    }
}

#[test]
fn leftover_is_harmless() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("tny-publish-{}", journal::id()?));
    fs::create_dir_all(&dir)?;
    // A killed process may have had this one's ID.
    for n in 0..1000 {
        fs::write(dir.join(format!(".stage-{}-{n}", std::process::id())), "")?;
    }
    let result = publish(&dir.join("file"), "text");
    let text = read(&dir.join("file"));
    fs::remove_dir_all(dir)?;
    result?;
    assert_eq!(text?.as_deref(), Some("text"));
    Ok(())
}

#[test]
fn a_swap_the_system_cannot_do_is_not_an_error() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("tny-swap-{}", journal::id()?));
    fs::create_dir_all(dir.join("inside"))?;
    // Refused with the same error as on a filesystem that cannot swap.
    let swapped = rename_keeping(&dir, &dir.join("inside"), true);
    fs::remove_dir_all(dir)?;
    assert!(!swapped?);
    Ok(())
}
