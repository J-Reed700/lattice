//! Tells a slow blob upload from a stalled one: time counts from the last chunk
//! the connection took, not from the start of the upload.

use futures::stream::{try_unfold, Stream};
use lattice_hub::ports::BLOB_STREAM_BUFFER_BYTES;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::time::Instant;

/// When an upload last moved.
pub(super) struct UploadProgress {
    started: Instant,
    last_ms: AtomicU64,
}

impl UploadProgress {
    pub(super) fn start() -> Arc<Self> {
        Arc::new(Self {
            started: Instant::now(),
            last_ms: AtomicU64::new(0),
        })
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn record(&self) {
        self.last_ms.store(self.now_ms(), Ordering::Release);
    }

    /// Resolves once nothing has moved for `idle_timeout`.
    pub(super) async fn stalled(&self, idle_timeout: Duration) {
        loop {
            let last_ms = self.last_ms.load(Ordering::Acquire);
            let idle = Duration::from_millis(self.now_ms().saturating_sub(last_ms));
            if idle >= idle_timeout {
                return;
            }
            tokio::time::sleep(idle_timeout.saturating_sub(idle)).await;
        }
    }
}

/// Reads `source` in 64 KiB chunks, recording progress as each one is taken.
pub(super) fn tracked_chunks(
    source: impl AsyncRead + Unpin + Send + 'static,
    progress: Arc<UploadProgress>,
) -> impl Stream<Item = std::io::Result<Vec<u8>>> + Send + 'static {
    try_unfold((source, progress), |(mut source, progress)| async move {
        let mut buf = vec![0u8; BLOB_STREAM_BUFFER_BYTES];
        let read_len = source.read(&mut buf).await?;
        progress.record();
        if read_len == 0 {
            return Ok::<_, std::io::Error>(None);
        }
        buf.truncate(read_len);
        Ok(Some((buf, (source, progress))))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;

    const IDLE: Duration = Duration::from_millis(200);

    #[tokio::test(start_paused = true)]
    async fn a_slow_upload_that_keeps_moving_outlives_the_idle_timeout() {
        let payload = vec![b'A'; 8 * BLOB_STREAM_BUFFER_BYTES];
        let expected = payload.len();
        let progress = UploadProgress::start();
        let mut chunks = Box::pin(tracked_chunks(
            std::io::Cursor::new(payload),
            Arc::clone(&progress),
        ));

        let started = Instant::now();
        let upload = async {
            let mut sent = 0;
            while let Some(chunk) = chunks.next().await {
                sent += chunk.unwrap().len();
                tokio::time::sleep(IDLE * 3 / 4).await;
            }
            sent
        };
        let sent = tokio::select! {
            sent = upload => sent,
            () = progress.stalled(IDLE) => panic!("a moving upload was called stalled"),
        };

        assert_eq!(sent, expected);
        assert!(started.elapsed() > IDLE * 2);
    }

    #[tokio::test(start_paused = true)]
    async fn an_upload_is_stalled_one_idle_timeout_after_it_last_moved() {
        let progress = UploadProgress::start();
        tokio::time::sleep(IDLE * 3 / 4).await;
        progress.record();

        let last_moved = Instant::now();
        progress.stalled(IDLE).await;

        let waited = last_moved.elapsed();
        // Progress is kept in whole milliseconds.
        assert!(waited + Duration::from_millis(1) >= IDLE, "{waited:?}");
        assert!(waited < IDLE * 2, "{waited:?}");
    }
}
