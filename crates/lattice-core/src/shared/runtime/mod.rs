//! Background task lifecycle, supervision, and runtime helpers.

pub mod autorelease;
pub mod background;
pub mod jobs;
pub mod observer;
pub mod supervised_task;
pub mod user_activity;

pub use autorelease::with_autorelease_pool;
pub use supervised_task::supervise;

use crate::shared::error::{AppError, Result};
use std::future::Future;
use std::sync::{Mutex, MutexGuard, PoisonError};
use tokio_util::sync::CancellationToken;

/// Locks `mutex`, going on with its value when a thread panicked while
/// holding it rather than panicking in turn.
pub fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What `work` produced, or `None` when `cancel` fired first, which drops the
/// future. A token already fired wins over work that is already done.
pub async fn until_cancelled<T>(
    cancel: &CancellationToken,
    work: impl Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => None,
        result = work => Some(result),
    }
}

/// Runs a synchronous closure on Tokio's blocking thread pool, mapping a join
/// failure (panic or runtime cancellation) to `AppError::InternalError`.
pub async fn blocking<T, F>(label: &'static str, f: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|error| AppError::InternalError(format!("{label} task failed: {error}")))
}

/// Runs a fallible synchronous closure on Tokio's blocking thread pool,
/// flattening join failures and inner `AppError` results.
pub async fn try_blocking<T, F>(label: &'static str, f: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    blocking(label, f).await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    struct DropSignal(Arc<AtomicBool>);

    impl Drop for DropSignal {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn cancelling_drops_work_in_flight() {
        let cancel = CancellationToken::new();
        let worker_cancel = cancel.clone();
        let dropped = Arc::new(AtomicBool::new(false));
        let worker_dropped = dropped.clone();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();

        let worker = tokio::spawn(async move {
            until_cancelled(&worker_cancel, async move {
                let _drop_signal = DropSignal(worker_dropped);
                let _ = started_tx.send(());
                std::future::pending::<()>().await;
            })
            .await
        });

        started_rx.await.expect("work should begin");
        cancel.cancel();

        assert_eq!(worker.await.expect("worker should join"), None);
        assert!(
            dropped.load(Ordering::SeqCst),
            "cancel drops the work future"
        );
    }
}
