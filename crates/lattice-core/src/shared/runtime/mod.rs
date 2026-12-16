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
