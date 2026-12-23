//! Paired terminal transport for the original JSON cards.
use super::LIMIT;
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{env, io, path::PathBuf};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
};

pub(super) fn socket(name: &str) -> Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    ensure!(
        (1..=32).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
        "use a short name with letters, numbers, - or _"
    );
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let dir = env::temp_dir().join(format!("tny-ui-{uid}"));
    if let Err(e) = std::fs::DirBuilder::new().mode(0o700).create(&dir)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    let meta = dir.symlink_metadata()?;
    ensure!(
        meta.is_dir() && meta.uid() == uid && meta.mode() & 0o077 == 0,
        "viewer directory must be private"
    );
    Ok(dir.join(name))
}

// Private viewer connection. One length-prefixed request and one result per stream.
pub(super) async fn send(stream: &mut UnixStream, value: &Value) -> Result<()> {
    let data = serde_json::to_vec(value)?;
    ensure!(data.len() <= LIMIT, "message exceeds 4 MiB");
    stream.write_u32(data.len() as u32).await?;
    stream.write_all(&data).await?;
    Ok(())
}

pub(super) async fn receive(stream: &mut UnixStream) -> Result<Value> {
    let n = stream.read_u32().await? as usize;
    ensure!(n <= LIMIT, "message exceeds 4 MiB");
    let mut data = vec![0; n];
    stream.read_exact(&mut data).await?;
    Ok(serde_json::from_slice(&data)?)
}
