//! The Hub's queue of documents waiting to be indexed.
//!
//! It knows nothing of how a document is indexed: `di.rs` gives it a
//! [`ReindexRunner`] over the app's own use case.

use async_trait::async_trait;
use lattice_core::shared::error::Result;
use lattice_core::shared::runtime::background::BackgroundTasks;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Mutex};
use tokio::task::{JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;

/// Maximum concurrent background document reindex tasks started by the Hub.
///
/// Bound dictated by local CPU/RAM and SQLite single-writer contention during
/// extraction and embedding so bulk Hub pull sync or spoke imports cannot
/// trigger an unbounded task storm. Only the running work is bounded, not the
/// ids waiting for it (see [`ReindexQueue`]).
pub(crate) const HUB_REINDEX_MAX_CONCURRENCY: usize = 2;

/// Maximum time [`HubHandle::shutdown`](super::di::HubHandle::shutdown) waits for in-flight document reindex
/// tasks to finish extraction, embedding, and SQLite persistence before
/// aborting hung work so process exit never stalls indefinitely.
pub(crate) const HUB_REINDEX_SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

#[async_trait]
pub(super) trait ReindexRunner: Send + Sync {
    async fn reindex(&self, document_id: &str) -> Result<()>;
}

/// Supervised worker queue driving adopted-document reindexing.
///
/// Replaces detached per-document `tokio::spawn` calls with a single
/// [`BackgroundTasks`]-supervised dispatcher that enforces a concurrency cap
/// via a `JoinSet` and drains in-flight work up to `drain_timeout` on shutdown.
///
/// Indexing work is bounded; the list of ids waiting for it is not. An id is
/// about 36 bytes and names a document that is already committed, so queueing
/// must neither wait nor drop it: waiting for room would run an import past the
/// Hub's request timeout and report a failure for a document that was saved.
#[derive(Clone)]
pub(super) struct ReindexQueue {
    sender: mpsc::UnboundedSender<String>,
    shutdown: CancellationToken,
    worker: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl ReindexQueue {
    pub(super) fn start(
        background: &BackgroundTasks,
        shutdown: CancellationToken,
        runner: Arc<dyn ReindexRunner>,
        max_concurrency: usize,
        drain_timeout: Duration,
    ) -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        let worker_shutdown = shutdown.clone();
        let bg_cancel = background.token();
        let handle = background.spawn(run_reindex_dispatcher(
            receiver,
            worker_shutdown,
            bg_cancel,
            runner,
            max_concurrency.max(1),
            drain_timeout,
        ));
        Self {
            sender,
            shutdown,
            worker: Arc::new(Mutex::new(handle)),
        }
    }

    /// Lists a document for indexing without waiting. `false` once the queue is
    /// shutting down or its dispatcher has stopped.
    pub(super) fn enqueue(&self, document_id: &str) -> bool {
        !self.shutdown.is_cancelled() && self.sender.send(document_id.to_owned()).is_ok()
    }

    pub(super) async fn shutdown(&self) {
        self.shutdown.cancel();
        let handle = self.worker.lock().await.take();
        if let Some(handle) = handle {
            if let Err(err) = handle.await {
                tracing::warn!(error = %err, "Hub reindex dispatcher task exited abnormally");
            }
        }
    }
}

fn log_reindex_join_error(result: std::result::Result<(), tokio::task::JoinError>) {
    if let Err(err) = result {
        if !err.is_cancelled() {
            tracing::warn!(error = %err, "Hub document reindex worker task panicked");
        }
    }
}

async fn run_reindex_dispatcher(
    mut receiver: mpsc::UnboundedReceiver<String>,
    shutdown: CancellationToken,
    bg_cancel: CancellationToken,
    runner: Arc<dyn ReindexRunner>,
    max_concurrency: usize,
    drain_timeout: Duration,
) {
    let mut in_flight: JoinSet<()> = JoinSet::new();

    loop {
        if in_flight.len() >= max_concurrency {
            tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                () = bg_cancel.cancelled() => break,
                Some(res) = in_flight.join_next() => {
                    log_reindex_join_error(res);
                }
            }
            continue;
        }

        tokio::select! {
            biased;
            () = shutdown.cancelled() => break,
            () = bg_cancel.cancelled() => break,
            Some(res) = in_flight.join_next(), if !in_flight.is_empty() => {
                log_reindex_join_error(res);
            }
            maybe_doc = receiver.recv() => {
                match maybe_doc {
                    Some(doc_id) => {
                        let runner = Arc::clone(&runner);
                        in_flight.spawn(async move {
                            if let Err(err) = runner.reindex(&doc_id).await {
                                tracing::warn!(
                                    document_id = %doc_id,
                                    error = %err,
                                    "Failed to index adopted hub document"
                                );
                            }
                        });
                    }
                    None => break,
                }
            }
        }
    }

    // Stop admitting new documents, then drain currently in-flight indexing
    // tasks so active extraction/embedding/SQLite writes finish cleanly.
    receiver.close();
    if !in_flight.is_empty() {
        let drain = async {
            while let Some(res) = in_flight.join_next().await {
                log_reindex_join_error(res);
            }
        };
        if tokio::time::timeout(drain_timeout, drain).await.is_err() {
            tracing::warn!(
                remaining = in_flight.len(),
                timeout_ms = drain_timeout.as_millis() as u64,
                "Timed out draining in-flight hub document indexing tasks; aborting remainder"
            );
            in_flight.abort_all();
            while let Some(res) = in_flight.join_next().await {
                log_reindex_join_error(res);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::watch;

    struct ConcurrencyProbeRunner {
        active: AtomicUsize,
        peak: AtomicUsize,
        completed: AtomicUsize,
        delay: Duration,
    }

    #[async_trait]
    impl ReindexRunner for ConcurrencyProbeRunner {
        async fn reindex(&self, _document_id: &str) -> Result<()> {
            let now = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(self.delay).await;
            self.active.fetch_sub(1, Ordering::SeqCst);
            self.completed.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    struct GatedRunner {
        active: AtomicUsize,
        peak: AtomicUsize,
        started: AtomicUsize,
        completed: AtomicUsize,
        started_tx: mpsc::UnboundedSender<String>,
        release_rx: watch::Receiver<bool>,
    }

    #[async_trait]
    impl ReindexRunner for GatedRunner {
        async fn reindex(&self, document_id: &str) -> Result<()> {
            let now = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            self.started.fetch_add(1, Ordering::SeqCst);
            let _ = self.started_tx.send(document_id.to_owned());
            let mut rx = self.release_rx.clone();
            let _ = rx.wait_for(|&released| released).await;
            self.active.fetch_sub(1, Ordering::SeqCst);
            self.completed.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[tokio::test]
    async fn reindex_queue_enforces_max_concurrency() {
        let background = BackgroundTasks::default();
        let shutdown = CancellationToken::new();
        let runner = Arc::new(ConcurrencyProbeRunner {
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            completed: AtomicUsize::new(0),
            delay: Duration::from_millis(20),
        });
        let queue = ReindexQueue::start(
            &background,
            shutdown,
            Arc::clone(&runner) as Arc<dyn ReindexRunner>,
            2,
            Duration::from_secs(2),
        );

        for i in 0..8 {
            assert!(queue.enqueue(&format!("doc-{i}")));
        }

        tokio::time::timeout(Duration::from_secs(2), async {
            while runner.completed.load(Ordering::SeqCst) < 8 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("all queued docs should complete");

        assert_eq!(runner.completed.load(Ordering::SeqCst), 8);
        assert!(
            runner.peak.load(Ordering::SeqCst) <= 2,
            "peak concurrency exceeded cap: {}",
            runner.peak.load(Ordering::SeqCst)
        );
        assert_eq!(
            runner.peak.load(Ordering::SeqCst),
            2,
            "expected bounded concurrency to saturate cap of 2"
        );

        queue.shutdown().await;
        background.close();
        background.wait().await;
    }

    #[tokio::test]
    async fn reindex_queue_drains_in_flight_on_shutdown_and_rejects_new_work() {
        let background = BackgroundTasks::default();
        let shutdown = CancellationToken::new();
        let (started_tx, mut started_rx) = mpsc::unbounded_channel();
        let (release_tx, release_rx) = watch::channel(false);
        let runner = Arc::new(GatedRunner {
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            started: AtomicUsize::new(0),
            completed: AtomicUsize::new(0),
            started_tx,
            release_rx,
        });
        let queue = ReindexQueue::start(
            &background,
            shutdown,
            Arc::clone(&runner) as Arc<dyn ReindexRunner>,
            2,
            Duration::from_secs(2),
        );

        // Enqueue 4 docs: 2 start immediately, 2 remain waiting in the list.
        for i in 0..4 {
            assert!(queue.enqueue(&format!("doc-{i}")));
        }

        for _ in 0..2 {
            tokio::time::timeout(Duration::from_secs(1), started_rx.recv())
                .await
                .expect("2 workers should start")
                .expect("started channel should stay open");
        }

        // Start shutdown while the 2 in-flight tasks are still blocked on the gate.
        let shutdown_queue = queue.clone();
        let shutdown_task = tokio::spawn(async move {
            shutdown_queue.shutdown().await;
        });

        // Give shutdown a moment to cancel the token and enter the drain phase.
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(
            !queue.enqueue("doc-after-shutdown"),
            "enqueue after shutdown must be rejected"
        );
        assert!(
            !shutdown_task.is_finished(),
            "shutdown must wait for in-flight tasks to drain"
        );

        // Release in-flight tasks; shutdown should complete cleanly without starting buffered docs.
        release_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(1), shutdown_task)
            .await
            .expect("shutdown should finish once in-flight tasks drain")
            .unwrap();

        assert_eq!(runner.started.load(Ordering::SeqCst), 2);
        assert_eq!(runner.completed.load(Ordering::SeqCst), 2);

        background.close();
        background.wait().await;
    }

    #[tokio::test]
    async fn reindex_queue_aborts_hung_tasks_after_drain_timeout() {
        let background = BackgroundTasks::default();
        let shutdown = CancellationToken::new();
        let (started_tx, mut started_rx) = mpsc::unbounded_channel();
        let (_release_tx, release_rx) = watch::channel(false);
        let runner = Arc::new(GatedRunner {
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            started: AtomicUsize::new(0),
            completed: AtomicUsize::new(0),
            started_tx,
            release_rx,
        });
        let queue = ReindexQueue::start(
            &background,
            shutdown,
            Arc::clone(&runner) as Arc<dyn ReindexRunner>,
            1,
            Duration::from_millis(40),
        );

        assert!(queue.enqueue("hung-doc"));
        tokio::time::timeout(Duration::from_secs(1), started_rx.recv())
            .await
            .expect("worker should start")
            .expect("started channel should stay open");

        // Never release the gate; shutdown must bound its drain and return cleanly.
        tokio::time::timeout(Duration::from_secs(1), queue.shutdown())
            .await
            .expect("shutdown should bound hung tasks via drain_timeout");
        assert_eq!(runner.completed.load(Ordering::SeqCst), 0);

        background.close();
        background.wait().await;
    }

    #[tokio::test]
    async fn reindex_queue_takes_a_large_backlog_while_every_worker_is_blocked() {
        const DOCUMENTS: usize = 1_000;
        let background = BackgroundTasks::default();
        let shutdown = CancellationToken::new();
        let (started_tx, mut started_rx) = mpsc::unbounded_channel();
        let (release_tx, release_rx) = watch::channel(false);
        let runner = Arc::new(GatedRunner {
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            started: AtomicUsize::new(0),
            completed: AtomicUsize::new(0),
            started_tx,
            release_rx,
        });
        let queue = ReindexQueue::start(
            &background,
            shutdown,
            Arc::clone(&runner) as Arc<dyn ReindexRunner>,
            HUB_REINDEX_MAX_CONCURRENCY,
            Duration::from_secs(2),
        );
        let mut processed = std::collections::HashSet::new();

        // Block every worker first, so the rest can only wait in the list.
        for i in 0..HUB_REINDEX_MAX_CONCURRENCY {
            assert!(queue.enqueue(&format!("doc-{i}")));
        }
        for _ in 0..HUB_REINDEX_MAX_CONCURRENCY {
            let id = tokio::time::timeout(Duration::from_secs(1), started_rx.recv())
                .await
                .expect("workers should start")
                .expect("started channel should stay open");
            processed.insert(id);
        }

        // `enqueue` is synchronous, so none of these can wait for a worker.
        for i in HUB_REINDEX_MAX_CONCURRENCY..DOCUMENTS {
            assert!(queue.enqueue(&format!("doc-{i}")));
        }

        // Let the dispatcher run: it must not start more than the cap.
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(
            runner.started.load(Ordering::SeqCst),
            HUB_REINDEX_MAX_CONCURRENCY
        );

        release_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while processed.len() < DOCUMENTS {
                let id = started_rx
                    .recv()
                    .await
                    .expect("started channel should stay open");
                processed.insert(id);
            }
        })
        .await
        .expect("every queued id should be processed");

        queue.shutdown().await;
        assert_eq!(runner.completed.load(Ordering::SeqCst), DOCUMENTS);
        assert_eq!(
            runner.peak.load(Ordering::SeqCst),
            HUB_REINDEX_MAX_CONCURRENCY
        );

        background.close();
        background.wait().await;
    }
}
