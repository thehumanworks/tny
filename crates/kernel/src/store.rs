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
    sync::atomic::{AtomicU64, Ordering},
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

/// Write and sync a new file that a rename can then publish. A failure leaves
/// nothing behind, and an existing file is never replaced.
pub fn stage(path: &Path, data: impl AsRef<[u8]>, mode: Option<u32>) -> Result<()> {
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("create {}", path.display()))?;
    let result = (|| -> Result<()> {
        f.write_all(data.as_ref())?;
        if let Some(mode) = mode {
            f.set_permissions(fs::Permissions::from_mode(mode & 0o777))?;
        }
        Ok(f.sync_all()?)
    })();
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

/// Replace a file atomically.
pub fn publish(path: &Path, data: impl AsRef<[u8]>) -> Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().context("invalid state path")?;
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".stage-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    stage(&tmp, data, None)?;
    if let Err(error) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(tmp);
        return Err(error.into());
    }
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
