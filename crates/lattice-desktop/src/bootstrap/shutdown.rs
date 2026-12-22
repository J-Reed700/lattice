use super::background_workers::BackgroundWorkers;
use crate::interfaces::di::Container;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::Manager;
use tokio_util::sync::CancellationToken;

// global-state: process-wide idempotency guard so macOS WindowEvent::Destroyed
// followed by ExitRequested never runs graceful_shutdown twice.
static SHUTDOWN_STARTED: AtomicBool = AtomicBool::new(false);

// Extended timeouts to handle SQLite busy conditions
const DB_CLOSE_TIMEOUT: Duration = Duration::from_secs(10);
const TOTAL_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(15);
const TASKS_WAIT_TIMEOUT: Duration = Duration::from_secs(4);
const INDEX_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
/// How long running jobs get to stop, leaving the rest of the total for
/// suspending them, flushing the index and closing the database.
const JOBS_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
/// The synchronous sweep shutdown runs before any async cleanup: it kills
/// every sidecar process the app registered and returns how many, or `None`
/// when no registry is managed.
///
/// The processes belong to a feature, so the composition root manages this
/// hook with that feature's sweep instead of shutdown naming the feature.
#[derive(Clone, Copy)]
pub struct SidecarSweep(pub fn(&tauri::AppHandle) -> Option<usize>);

pub fn graceful_shutdown(app_handle: &tauri::AppHandle) {
    if SHUTDOWN_STARTED.swap(true, Ordering::AcqRel) {
        tracing::debug!(
            "Graceful shutdown already completed or in progress; skipping duplicate call"
        );
        return;
    }
    let started = std::time::Instant::now();
    tracing::info!("Exit requested, starting graceful shutdown");

    // Close background admission and broadcast cancellation before sweeping
    // sidecars. In-flight model starts can still cross the process boundary,
    // but the sidecar registry closes admission atomically during kill_all() and
    // kills any child that tries to register afterwards.
    if let Some(tasks) = app_handle
        .try_state::<std::sync::Arc<lattice_core::shared::runtime::background::BackgroundTasks>>()
    {
        tasks.close();
    }
    if let Some(container) = app_handle.try_state::<Container>() {
        container.jobs().close();
    }

    // Ask every llama-server sidecar to die before the async cleanup, so none
    // holds its memory while the rest shuts down. Any still alive when this
    // process ends, however it ends, is ended by the kernel binding.
    match app_handle
        .try_state::<SidecarSweep>()
        .and_then(|sweep| (sweep.0)(app_handle))
    {
        Some(killed) if killed > 0 => tracing::info!(
            count = killed,
            "Killed {} llama-server sidecar(s) during shutdown",
            killed
        ),
        Some(_) => {}
        None => tracing::debug!("No sidecar registry managed; skipping sidecar shutdown"),
    }

    tauri::async_runtime::block_on(async {
        let shutdown_future = async {
            if let Some(hub_host) =
                app_handle.try_state::<crate::features::hub::runtime_host::HubHostController>()
            {
                let _ = tokio::time::timeout(
                    Duration::from_secs(2),
                    hub_host.stop(crate::features::hub::runtime_host::EXIT_DRAIN),
                )
                .await;
            }
            if let Some(tasks) = app_handle
                .try_state::<std::sync::Arc<lattice_core::shared::runtime::background::BackgroundTasks>>()
            {
                // Critical writes finish or remain durably queued. Bounded so a
                // stuck worker cannot exhaust TOTAL_SHUTDOWN_TIMEOUT before jobs,
                // indexes, and the database close cleanly.
                if tokio::time::timeout(TASKS_WAIT_TIMEOUT, tasks.wait())
                    .await
                    .is_err()
                {
                    tracing::warn!(
                        timeout_secs = TASKS_WAIT_TIMEOUT.as_secs(),
                        "Background tasks did not finish in time"
                    );
                }
            }
            if let Some(container) = app_handle.try_state::<Container>() {
                // Running jobs reach their cancellation points and are saved as
                // pending or interrupted before the database closes. One slow
                // to stop is not waited for past the bound: what is still
                // running is suspended instead, so the next launch does not
                // count an orderly exit as a crash.
                if tokio::time::timeout(JOBS_DRAIN_TIMEOUT, container.jobs().drain())
                    .await
                    .is_err()
                {
                    tracing::warn!(
                        timeout_secs = JOBS_DRAIN_TIMEOUT.as_secs(),
                        "Some jobs did not stop in time"
                    );
                }
                match container.jobs().suspend_running().await {
                    Ok(0) => {}
                    Ok(count) => tracing::info!(count, "Suspended jobs still running at exit"),
                    Err(error) => {
                        tracing::error!(%error, "Could not suspend the jobs still running")
                    }
                }
            }

            if let Some(cancel) = app_handle.try_state::<CancellationToken>() {
                cancel.cancel();
                if let Some(workers) = app_handle.try_state::<BackgroundWorkers>() {
                    workers.stop(&cancel).await;
                }
            }

            if let Some(container) = app_handle.try_state::<Container>() {
                // Before the database closes, because writing the index's
                // manifest reads the row counts that decide whether the next
                // launch can trust it. Without this the index is still
                // correct — the next launch just rebuilds it from SQLite.
                if let Some(persistence) = container.search.index_persistence() {
                    match persistence.flush_if_dirty().await {
                        Ok(true) => tracing::info!("Vector index flushed before shutdown"),
                        Ok(false) => {}
                        Err(error) => {
                            tracing::warn!(%error, "Could not flush the vector index; it will be rebuilt on next launch")
                        }
                    }
                }

                match tokio::time::timeout(
                    INDEX_CLOSE_TIMEOUT,
                    container.summary_tier().flush_all(),
                )
                .await
                {
                    Ok(Ok(0)) => {}
                    Ok(Ok(count)) => {
                        tracing::info!(count, "Summary vector index(es) flushed before shutdown")
                    }
                    Ok(Err(error)) => {
                        tracing::warn!(%error, "Could not flush summary vector index before shutdown")
                    }
                    Err(_) => tracing::warn!(
                        timeout_secs = INDEX_CLOSE_TIMEOUT.as_secs(),
                        "Summary vector index flush timed out"
                    ),
                }

                if let Some(folder_index) = container.folder_index() {
                    if tokio::time::timeout(INDEX_CLOSE_TIMEOUT, folder_index.shutdown())
                        .await
                        .is_err()
                    {
                        tracing::warn!(
                            timeout_secs = INDEX_CLOSE_TIMEOUT.as_secs(),
                            "Folder index shutdown timed out"
                        );
                    }
                }
                if let Some(course_indexes) = container.course_indexes() {
                    if tokio::time::timeout(INDEX_CLOSE_TIMEOUT, course_indexes.close_all())
                        .await
                        .is_err()
                    {
                        tracing::warn!(
                            timeout_secs = INDEX_CLOSE_TIMEOUT.as_secs(),
                            "Course index shutdown timed out"
                        );
                    }
                }

                tracing::info!("Closing database connections");

                let database = container.database();
                let connection_count = database.open_connections();
                tracing::debug!(
                    active_connections = connection_count,
                    "Database connection pool status before close"
                );

                match tokio::time::timeout(DB_CLOSE_TIMEOUT, database.close()).await {
                    Ok(_) => tracing::info!("Database connections closed successfully"),
                    Err(_) => tracing::warn!(
                        timeout_secs = DB_CLOSE_TIMEOUT.as_secs(),
                        connection_count,
                        "Database close timed out; the connections close when the process exits"
                    ),
                }
            } else {
                tracing::warn!("Container not available during shutdown");
            }
        };

        match tokio::time::timeout(TOTAL_SHUTDOWN_TIMEOUT, shutdown_future).await {
            Ok(_) => {
                tracing::info!(
                    duration_ms = started.elapsed().as_millis(),
                    "Graceful shutdown completed successfully"
                );
            }
            Err(_) => {
                tracing::error!(
                    timeout_secs = TOTAL_SHUTDOWN_TIMEOUT.as_secs(),
                    "Graceful shutdown timed out, forcing exit"
                );
                // Still flush tracing before forced exit
                crate::infrastructure::observability::tracing::shutdown_tracing();
                std::process::exit(0);
            }
        }

        // Flush OTEL spans and file logs before exit
        crate::infrastructure::observability::tracing::shutdown_tracing();
    });
}
