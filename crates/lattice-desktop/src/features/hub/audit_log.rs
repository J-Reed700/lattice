//! Bounded, batched SQLite `AuditLog` writer with graceful shutdown drain.
//!
//! Read-only MCP calls enqueue onto a bounded `tokio::sync::mpsc` channel so
//! they never contend on Lattice's single SQLite write lock. Entries are flushed
//! in batches on size threshold, timer tick, or explicit [`BatchedAuditLog::shutdown`].

use crate::features::hub::repository::audit_store;
use async_trait::async_trait;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::AuditEntry;
use lattice_hub::ports::AuditLog;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Mutex};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Backpressure bound for queued audit entries.
///
/// Bound dictated by memory hygiene during sustained bursts; callers await
/// backpressure rather than silently dropping audit records.
pub const AUDIT_CHANNEL_CAPACITY: usize = 1_024;

/// Maximum rows grouped into a single SQLite write transaction.
const AUDIT_BATCH_SIZE: usize = 64;

/// Maximum time an idle audit entry waits in memory before flushing to disk.
const AUDIT_FLUSH_INTERVAL: Duration = Duration::from_secs(2);

/// Cloneable handle to the background batched audit writer.
#[derive(Clone)]
pub struct BatchedAuditLog {
    sender: mpsc::Sender<AuditEntry>,
    shutdown: CancellationToken,
    worker: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl BatchedAuditLog {
    /// Spawns the background batch flusher bound to `database`.
    pub fn start(database: Database) -> Self {
        let (sender, receiver) = mpsc::channel(AUDIT_CHANNEL_CAPACITY);
        let shutdown = CancellationToken::new();
        let worker_shutdown = shutdown.clone();
        // raw-spawn: background batched audit writer drained cleanly by `BatchedAuditLog::shutdown`
        let handle = tokio::spawn(run_flusher(database, receiver, worker_shutdown));
        Self {
            sender,
            shutdown,
            worker: Arc::new(Mutex::new(Some(handle))),
        }
    }

    /// Signals the flusher to drain all queued entries, flush them to SQLite,
    /// and exit. Safe to call more than once.
    pub async fn shutdown(&self) {
        self.shutdown.cancel();
        let handle = self.worker.lock().await.take();
        if let Some(handle) = handle {
            if let Err(err) = handle.await {
                tracing::warn!(error = %err, "Hub audit flusher task exited abnormally");
            }
        }
    }
}

#[async_trait]
impl AuditLog for BatchedAuditLog {
    fn try_record(&self, entry: AuditEntry) -> std::result::Result<(), AuditEntry> {
        self.sender.try_send(entry).map_err(|err| match err {
            mpsc::error::TrySendError::Full(entry) | mpsc::error::TrySendError::Closed(entry) => {
                entry
            }
        })
    }

    async fn record(&self, entry: AuditEntry) {
        if self.sender.send(entry).await.is_err() {
            tracing::warn!("Hub audit channel closed; dropping audit entry during shutdown");
        }
    }
}

async fn run_flusher(
    database: Database,
    mut receiver: mpsc::Receiver<AuditEntry>,
    shutdown: CancellationToken,
) {
    let mut batch: Vec<AuditEntry> = Vec::with_capacity(AUDIT_BATCH_SIZE);
    let mut interval = tokio::time::interval(AUDIT_FLUSH_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // Consume the immediate first tick so we don't spin an empty flush on boot.
    interval.tick().await;

    loop {
        tokio::select! {
            maybe_entry = receiver.recv() => {
                match maybe_entry {
                    Some(entry) => {
                        batch.push(entry);
                        if batch.len() >= AUDIT_BATCH_SIZE {
                            flush(&database, &mut batch).await;
                        }
                    }
                    None => break,
                }
            }
            _ = interval.tick() => {
                if !batch.is_empty() {
                    flush(&database, &mut batch).await;
                }
            }
            _ = shutdown.cancelled() => {
                break;
            }
        }
    }

    // Stop accepting new messages, then drain everything already enqueued.
    receiver.close();
    while let Some(entry) = receiver.recv().await {
        batch.push(entry);
        if batch.len() >= AUDIT_BATCH_SIZE {
            flush(&database, &mut batch).await;
        }
    }
    flush(&database, &mut batch).await;
}

async fn flush(database: &Database, batch: &mut Vec<AuditEntry>) {
    if batch.is_empty() {
        return;
    }
    if let Err(err) = audit_store::insert_audit_batch(database, batch).await {
        tracing::error!(
            error = %err,
            dropped_count = batch.len(),
            "Failed to flush hub audit batch to SQLite"
        );
    }
    batch.clear();
}
