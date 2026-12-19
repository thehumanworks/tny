use super::{FRAME, RATE};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::c_void,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    time::{sleep, timeout},
};

const BUFFERS: usize = 6;
type Handle = *mut c_void;
#[repr(transparent)]
struct Buffer(Handle);

// SAFETY: a buffer is transferred exclusively between Core Audio and the queue's owner.
unsafe impl Send for Buffer {}

unsafe extern "C" {
    fn tny_mic_access(ctx: Handle, reply: unsafe extern "C" fn(Handle, bool));
    fn tny_audio_open(
        out: &mut Handle,
        port: *const c_void,
        input: bool,
        rate: u32,
        bytes: u32,
        count: u32,
    ) -> i32;
    fn tny_audio_read(q: Handle, b: Buffer, data: *mut u8, size: &mut u32) -> i32;
    fn tny_audio_write(q: Handle, b: Buffer, data: *const u8, size: u32, first: bool) -> i32;
    fn tny_audio_running(q: Handle, running: &mut u32) -> i32;
    fn tny_audio_finish(queue: Handle, immediate: bool) -> i32;
}

struct Port {
    free: mpsc::Sender<Buffer>,
    played: Option<Arc<AtomicU64>>,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn tny_audio_ready(port: *const c_void, buf: Buffer, bytes: u32) {
    // SAFETY: the queue owns this port until synchronous disposal finishes.
    let port = unsafe { &*port.cast::<Port>() };
    if let Some(played) = &port.played {
        played.fetch_add(u64::from(bytes), Ordering::Relaxed);
    }
    // There is one slot per buffer. A buffer can't return twice without a new enqueue.
    let _ = port.free.try_send(buf);
}

fn check(status: i32, action: &str) -> Result<()> {
    ensure!(
        status == 0,
        "{action} · Core Audio {status} · check System Settings → Sound"
    );
    Ok(())
}

pub struct Queue {
    handle: Handle,
    _port: Arc<Port>,
    free: mpsc::Receiver<Buffer>,
}

// SAFETY: the queue has one owner, accepts calls on any thread and uses its own callback thread.
unsafe impl Send for Queue {}

impl Drop for Queue {
    fn drop(&mut self) {
        // SAFETY: this also stops capture/playback and waits for in-flight callbacks.
        unsafe { tny_audio_finish(self.handle, true) };
    }
}

impl Queue {
    fn open(played: Option<Arc<AtomicU64>>) -> Result<Self> {
        let (tx, free) = mpsc::channel(BUFFERS);
        let input = played.is_none();
        let port = Arc::new(Port { free: tx, played });
        let mut handle = std::ptr::null_mut();
        // SAFETY: on failure the bridge disposes any partial queue before returning.
        let status = unsafe {
            tny_audio_open(
                &mut handle,
                Arc::as_ptr(&port).cast(),
                input,
                RATE as u32,
                FRAME as u32,
                BUFFERS as u32,
            )
        };
        check(
            status,
            if input {
                "open microphone"
            } else {
                "open speakers"
            },
        )?;
        Ok(Self {
            handle,
            _port: port,
            free,
        })
    }

    pub async fn microphone() -> Result<Self> {
        unsafe extern "C" fn reply(ctx: Handle, granted: bool) {
            // SAFETY: AVFoundation invokes this completion exactly once, even after cancellation.
            let sender = unsafe { Box::from_raw(ctx.cast::<oneshot::Sender<bool>>()) };
            let _ = sender.send(granted);
        }
        let (tx, rx) = oneshot::channel::<bool>();
        // SAFETY: move the sender into the completion. Dropping the receiver is harmless.
        unsafe { tny_mic_access(Box::into_raw(Box::new(tx)).cast(), reply) };
        ensure!(
            rx.await?,
            "microphone access denied · allow your terminal in System Settings → Privacy & Security → Microphone, then reopen it"
        );
        Self::open(None)
    }

    async fn next(&mut self) -> Result<Buffer> {
        timeout(Duration::from_secs(5), self.free.recv())
            .await
            .context("audio device stalled · check System Settings → Sound")?
            .context("audio queue closed")
    }

    pub async fn read(&mut self) -> Result<Vec<u8>> {
        let buffer = self.next().await?;
        let mut data = vec![0; FRAME];
        let mut n = FRAME as u32;
        // SAFETY: the bridge copies at most n bytes before returning this buffer to the device.
        check(
            unsafe { tny_audio_read(self.handle, buffer, data.as_mut_ptr(), &mut n) },
            "read microphone",
        )?;
        data.truncate(n as usize);
        Ok(data)
    }

    pub fn speakers(played: Arc<AtomicU64>) -> Result<Self> {
        Self::open(Some(played))
    }

    pub async fn play(mut self, mut packets: mpsc::Receiver<Vec<u8>>) -> Result<()> {
        let mut first = true;
        while let Some(data) = packets.recv().await {
            for frame in data.chunks(FRAME) {
                let buffer = self.next().await?;
                // SAFETY: the queue copies the slice into its buffer synchronously.
                check(
                    unsafe {
                        tny_audio_write(
                            self.handle,
                            buffer,
                            frame.as_ptr(),
                            frame.len() as u32,
                            first,
                        )
                    },
                    "play response",
                )?;
                first = false;
            }
        }
        if first {
            return Ok(());
        }
        // Let the last samples reach the speakers. An interruption drops this future instead.
        // SAFETY: the handle is live until this queue drops.
        check(
            unsafe { tny_audio_finish(self.handle, false) },
            "drain speakers",
        )?;
        timeout(Duration::from_secs(5), self.drain())
            .await
            .context("audio playback did not finish")?
    }

    async fn drain(&mut self) -> Result<()> {
        loop {
            let mut running = 0;
            // SAFETY: the query writes one UInt32 and retains no pointer.
            check(
                unsafe { tny_audio_running(self.handle, &mut running) },
                "check speakers",
            )?;
            if running == 0 {
                return Ok(());
            }
            sleep(Duration::from_millis(10)).await;
        }
    }
}
