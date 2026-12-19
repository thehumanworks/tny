use crate::{host::Host, input::Stdin};
use anyhow::{Context, Result, ensure};
use std::{
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWrite, AsyncWriteExt},
    process::Child,
    sync::mpsc,
    task::JoinHandle,
};

pub const RATE: u64 = 24000;
const FRAME: usize = (RATE as usize * 2) / 50;
pub const BYTES_PER_MS: u64 = RATE * 2 / 1000;

fn open(record: bool) -> Result<Child> {
    let mut cmd = Host::Audio.command();
    cmd.args(["-q", "--buffer", "1024"]);
    let pcm = [
        "-t",
        "raw",
        "-L",
        "-r",
        "24000",
        "-c",
        "1",
        "-b",
        "16",
        "-e",
        "signed-integer",
        "-",
    ];
    if record {
        cmd.arg("-d")
            .args(pcm)
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
    } else {
        cmd.args(pcm)
            .arg("-d")
            .stdin(Stdio::piped())
            .stdout(Stdio::null());
    }
    cmd.stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("start SoX audio device")
}

pub enum Mic {
    Pcm(Stdin),
    Device {
        frames: mpsc::Receiver<Vec<u8>>,
        task: JoinHandle<()>,
    },
}

impl Mic {
    pub fn start(pcm: bool) -> Result<Self> {
        if pcm {
            return Ok(Self::Pcm(Stdin::open::<FRAME>()?));
        }
        let (tx, frames) = mpsc::channel(25);
        let mut child = open(true)?;
        let mut input = child.stdout.take().unwrap();
        let task = tokio::spawn(async move {
            let _keep_alive = child;
            let mut buf = [0; FRAME];
            while input.read_exact(&mut buf).await.is_ok() {
                if tx.send(buf.into()).await.is_err() {
                    break;
                }
            }
        });
        Ok(Self::Device { frames, task })
    }
    pub async fn frame(&mut self) -> Option<Vec<u8>> {
        match self {
            Self::Pcm(source) => source.chunks.recv().await,
            Self::Device { frames, .. } => frames.recv().await,
        }
    }
}
impl Drop for Mic {
    fn drop(&mut self) {
        if let Self::Device { task, .. } = self {
            task.abort();
        }
    }
}

pub struct Playback {
    pub item: String,
    pub content: u64,
    sent: u64,
    played: Arc<AtomicU64>,
    queue: Option<mpsc::Sender<Vec<u8>>>,
    task: JoinHandle<Result<()>>,
}
impl Playback {
    pub fn start(item: String, content: u64, pcm: bool) -> Result<Self> {
        let mut child = if pcm { None } else { Some(open(false)?) };
        let mut stream: Box<dyn AsyncWrite + Unpin + Send> = if let Some(child) = &mut child {
            Box::new(child.stdin.take().unwrap())
        } else {
            Box::new(tokio::io::stdout())
        };
        let (tx, mut rx) = mpsc::channel::<Vec<u8>>(1024);
        let played = Arc::new(AtomicU64::new(0));
        let count = played.clone();
        let task = tokio::spawn(async move {
            let mut deadline = tokio::time::Instant::now();
            while let Some(packet) = rx.recv().await {
                for frame in packet.chunks(FRAME) {
                    stream.write_all(frame).await?;
                    stream.flush().await?;
                    deadline = deadline.max(tokio::time::Instant::now())
                        + Duration::from_secs_f64(frame.len() as f64 / (2 * RATE) as f64);
                    tokio::time::sleep_until(deadline).await;
                    count.fetch_add(frame.len() as u64, Ordering::Relaxed);
                }
            }
            drop(stream);
            if let Some(mut child) = child {
                ensure!(child.wait().await?.success(), "SoX playback failed");
            }
            Ok(())
        });
        Ok(Self {
            item,
            content,
            played,
            sent: 0,
            queue: Some(tx),
            task,
        })
    }
    pub fn append(&mut self, raw: Vec<u8>) -> Result<()> {
        self.sent += raw.len() as u64;
        ensure!(
            self.sent - self.played.load(Ordering::Relaxed) < BYTES_PER_MS * 120000,
            "playback is over two minutes behind"
        );
        self.queue
            .as_ref()
            .unwrap()
            .try_send(raw)
            .map_err(|_| anyhow::anyhow!("audio output stalled or unavailable"))?;
        Ok(())
    }
    pub fn unplayed(&self) -> Option<u64> {
        let n = self.played.load(Ordering::Relaxed);
        (n < self.sent).then_some(n / BYTES_PER_MS)
    }
    pub async fn drain(mut self) -> Result<()> {
        self.queue.take();
        (&mut self.task).await?
    }
}
impl Drop for Playback {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Default)]
pub struct Utterance {
    history: std::collections::VecDeque<u8>,
    total: u64,
    start: u64,
    pub last: Vec<u8>,
}

impl Utterance {
    pub fn append(&mut self, raw: &[u8]) {
        self.total += raw.len() as u64;
        self.history.extend(raw);
        let n = self
            .history
            .len()
            .saturating_sub((BYTES_PER_MS * 90000) as usize);
        self.history.drain(..n);
    }
    pub fn start(&mut self, millis: u64) {
        self.start = millis.saturating_mul(BYTES_PER_MS);
    }
    pub fn stop(&mut self, millis: u64) {
        let begin = self.total - self.history.len() as u64;
        let from = self.start.saturating_sub(begin) as usize;
        let to = millis
            .saturating_mul(BYTES_PER_MS)
            .min(self.total)
            .saturating_sub(begin) as usize;
        self.start = self.total;
        self.last = if from < to {
            self.history.range(from..to).copied().collect()
        } else {
            vec![]
        };
    }
}
