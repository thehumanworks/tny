use anyhow::{Result, ensure};
use std::{fs, os::unix::fs::MetadataExt, path::PathBuf};
use tny_kernel::goals::Ledger;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::UnixListener,
};

pub(super) async fn exchange(
    ledger: Ledger,
    allow_execution: bool,
    input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> Result<()> {
    let mut reader = BufReader::new(input);
    let mut line = Vec::new();
    loop {
        line.clear();
        if (&mut reader)
            .take(65537)
            .read_until(b'\n', &mut line)
            .await?
            == 0
        {
            return Ok(());
        }
        ensure!(
            line.pop() == Some(b'\n'),
            "expected newline-terminated request up to 64 KiB"
        );
        let reply = ledger.exchange_with_permission(&line, allow_execution);
        output.write_all(format!("{reply}\n").as_bytes()).await?;
        output.flush().await?;
    }
}

pub(super) struct Endpoint {
    listener: UnixListener,
    path: PathBuf,
    inode: u64,
}

impl Endpoint {
    pub(super) fn bind(path: &str) -> Result<Self> {
        // The CLI sets umask 077 before launching any background work.
        let listener = UnixListener::bind(path)?;
        let inode = fs::symlink_metadata(path)?.ino();
        Ok(Self {
            listener,
            path: path.into(),
            inode,
        })
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path).is_ok_and(|m| m.ino() == self.inode) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(super) async fn listen(endpoint: Option<Endpoint>, ledger: Ledger) -> Result<()> {
    let Some(endpoint) = endpoint else {
        return std::future::pending().await;
    };
    loop {
        let (stream, _) = endpoint.listener.accept().await?;
        let ledger = ledger.clone();
        tokio::spawn(async move {
            let (read, write) = stream.into_split();
            let _ = exchange(ledger, true, read, write).await;
        });
    }
}
