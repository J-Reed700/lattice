use super::background_workers::BackgroundWorkers;
use crate::features::hub::runtime_host::{HubHostController, EXIT_DRAIN};
use crate::features::llm::engine::sidecar_manager::SidecarRegistry;
use crate::interfaces::di::Container;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::Manager;
use tokio_util::sync::CancellationToken;

// global-state: process-wide idempotency guard so macOS WindowEvent::Destroyed
// followed by ExitRequested never runs graceful_shutdown twice.
static SHUTDOWN_STARTED: AtomicBool = AtomicBool::new(false);

/// Extended timeout to handle SQLite busy / WAL checkpoint conditions.
const DB_CLOSE_TIMEOUT: Duration = Duration::from_secs(10);
/// Bounded wait for `BackgroundTasks` workers to finish critical writes.
const TASKS_WAIT_TIMEOUT: Duration = Duration::from_secs(4);
/// How long running jobs get to reach their cancellation points before
/// remaining running jobs are suspended in bulk.
const JOBS_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
/// Bounded wait for suspending any jobs still marked running after drain.
const SUSPEND_RUNNING_TIMEOUT: Duration = Duration::from_secs(2);
/// Bounded wait for `BackgroundWorkers::stop` (which uses an internal 3s
/// cooperative grace period before aborting unresponsive workers).
const WORKERS_STOP_TIMEOUT: Duration = Duration::from_secs(4);
/// Bounded wait for `llama-server` sidecars to finish `SIGTERM` cleanup and
/// reap (`GRACEFUL_KILL_TIMEOUT = 2s` plus reap headroom).
const SIDECAR_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(2_500);
/// Bounded wait for the in-app Memory Hub host: `EXIT_DRAIN` (1s) for requests
/// in flight plus headroom to close its listener.
const HUB_STOP_TIMEOUT: Duration = Duration::from_secs(2);
/// Bounded wait for each of the summary, folder and course index closes. They
/// run concurrently, alongside the vector flush, which has no limit of its own
/// (see `flush_vector_index`).
const INDEX_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
/// Outer bound on everything before the database closes, so that
/// `database.close()` always receives its dedicated final `DB_CLOSE_TIMEOUT`.
/// Phase 1 (concurrent Hub/sidecar/task/job/worker drain) takes at most
/// max(2s, 2.5s, 4s, 5s + 2s, 4s) = 7s, which leaves Phase 2 (concurrent index
/// flushes) at least 5s. The summary, folder and course closes are each held
/// to 2s; the vector flush runs until this bound.
const PRE_DB_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(12);
/// Process-wide hard safety net strictly greater than
/// `PRE_DB_SHUTDOWN_TIMEOUT + DB_CLOSE_TIMEOUT` (12s + 10s = 22s), preventing
/// earlier phases from ever starving `database.close()`.
const TOTAL_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(25);

/// Run the vector index flush with no limit of its own. The save removes the
/// manifest before it writes, and the manifest is written again only after the
/// save returns, in this same future. Dropping it part way leaves no manifest,
/// so the next launch rebuilds the index from SQLite, and an index large enough
/// to miss a short limit would miss it on every quit.
/// `PRE_DB_SHUTDOWN_TIMEOUT` bounds it.
async fn flush_vector_index(
    flush: impl std::future::Future<Output = lattice_core::shared::error::Result<bool>>,
) {
    match flush.await {
        Ok(true) => tracing::info!("Vector index flushed before shutdown"),
        Ok(false) => {}
        Err(error) => tracing::warn!(
            %error,
            "Could not flush the vector index; it will be rebuilt on next launch"
        ),
    }
}

pub fn graceful_shutdown(app_handle: &tauri::AppHandle) {
    if SHUTDOWN_STARTED.swap(true, Ordering::AcqRel) {
        tracing::debug!(
            "Graceful shutdown already completed or in progress; skipping duplicate call"
        );
        return;
    }
    let started = std::time::Instant::now();
    tracing::info!("Exit requested, starting graceful shutdown");

    // Close background admission and broadcast cancellation before waiting.
    if let Some(tasks) = app_handle
        .try_state::<std::sync::Arc<lattice_core::shared::runtime::background::BackgroundTasks>>()
    {
        tasks.close();
    }
    if let Some(container) = app_handle.try_state::<Container>() {
        container.jobs().close();
    }
    if let Some(cancel) = app_handle.try_state::<CancellationToken>() {
        cancel.cancel();
    }

    tauri::async_runtime::block_on(async {
        let shutdown_future = async {
            let pre_db_phases = async {
                // Phase 1: Gracefully stop the Hub host and sidecars, and drain
                // tasks, jobs, and background workers, all concurrently, so
                // sidecars can finish
                // `SIGTERM` cleanup alongside in-flight work settling.
                let sidecars_phase = async {
                    if let Some(registry) =
                        app_handle.try_state::<std::sync::Arc<SidecarRegistry>>()
                    {
                        let killed = registry.kill_all_and_wait(SIDECAR_SHUTDOWN_TIMEOUT).await;
                        if killed > 0 {
                            tracing::info!(
                                count = killed,
                                "Stopped {} llama-server sidecar(s) during shutdown",
                                killed
                            );
                        }
                    }
                };

                let tasks_phase =
                    async {
                        if let Some(tasks) = app_handle.try_state::<std::sync::Arc<
                            lattice_core::shared::runtime::background::BackgroundTasks,
                        >>() {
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
                    };

                let jobs_phase = async {
                    if let Some(container) = app_handle.try_state::<Container>() {
                        // Running jobs reach their cancellation points and are
                        // saved as pending or interrupted before DB close. What
                        // is still running after the drain window is suspended
                        // in bulk so the next launch does not treat an orderly
                        // exit as a crash.
                        if tokio::time::timeout(JOBS_DRAIN_TIMEOUT, container.jobs().drain())
                            .await
                            .is_err()
                        {
                            tracing::warn!(
                                timeout_secs = JOBS_DRAIN_TIMEOUT.as_secs(),
                                "Some jobs did not stop in time"
                            );
                        }
                        match tokio::time::timeout(
                            SUSPEND_RUNNING_TIMEOUT,
                            container.jobs().suspend_running(),
                        )
                        .await
                        {
                            Ok(Ok(0)) => {}
                            Ok(Ok(count)) => {
                                tracing::info!(count, "Suspended jobs still running at exit")
                            }
                            Ok(Err(error)) => {
                                tracing::error!(
                                    %error,
                                    "Could not suspend the jobs still running"
                                )
                            }
                            Err(_) => tracing::warn!(
                                timeout_secs = SUSPEND_RUNNING_TIMEOUT.as_secs(),
                                "Suspending still-running jobs timed out"
                            ),
                        }
                    }
                };

                let workers_phase = async {
                    if let Some(cancel) = app_handle.try_state::<CancellationToken>() {
                        if let Some(workers) = app_handle.try_state::<BackgroundWorkers>() {
                            if tokio::time::timeout(WORKERS_STOP_TIMEOUT, workers.stop(&cancel))
                                .await
                                .is_err()
                            {
                                tracing::warn!(
                                    timeout_secs = WORKERS_STOP_TIMEOUT.as_secs(),
                                    "Background workers stop timed out"
                                );
                            }
                        }
                    }
                };

                let hub_phase = async {
                    if let Some(hub_host) = app_handle.try_state::<HubHostController>() {
                        if tokio::time::timeout(HUB_STOP_TIMEOUT, hub_host.stop(EXIT_DRAIN))
                            .await
                            .is_err()
                        {
                            tracing::warn!(
                                timeout_secs = HUB_STOP_TIMEOUT.as_secs(),
                                "Memory Hub host stop timed out"
                            );
                        }
                    }
                };

                tokio::join!(
                    hub_phase,
                    sidecars_phase,
                    tasks_phase,
                    jobs_phase,
                    workers_phase
                );

                // Phase 2: Flush all independent search/vector/file indexes
                // concurrently before the database closes.
                if let Some(container) = app_handle.try_state::<Container>() {
                    let vector_flush = async {
                        // Before the database closes, because writing the
                        // index's manifest reads the row counts that decide
                        // whether the next launch can trust it. Without this
                        // the index is still correct — the next launch just
                        // rebuilds it from SQLite.
                        if let Some(persistence) = container.search.index_persistence() {
                            flush_vector_index(persistence.flush_if_dirty()).await;
                        }
                    };

                    let summary_flush = async {
                        match tokio::time::timeout(
                            INDEX_CLOSE_TIMEOUT,
                            container.summary_tier().flush_all(),
                        )
                        .await
                        {
                            Ok(Ok(0)) => {}
                            Ok(Ok(count)) => tracing::info!(
                                count,
                                "Summary vector index(es) flushed before shutdown"
                            ),
                            Ok(Err(error)) => tracing::warn!(
                                %error,
                                "Could not flush summary vector index before shutdown"
                            ),
                            Err(_) => tracing::warn!(
                                timeout_secs = INDEX_CLOSE_TIMEOUT.as_secs(),
                                "Summary vector index flush timed out"
                            ),
                        }
                    };

                    let folder_flush = async {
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
                    };

                    let course_flush = async {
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
                    };

                    tokio::join!(vector_flush, summary_flush, folder_flush, course_flush);
                }
            };

            if tokio::time::timeout(PRE_DB_SHUTDOWN_TIMEOUT, pre_db_phases)
                .await
                .is_err()
            {
                tracing::error!(
                    timeout_secs = PRE_DB_SHUTDOWN_TIMEOUT.as_secs(),
                    "Pre-database shutdown phases exceeded budget; proceeding to close database"
                );
            }

            // Phase 3: Close database connections in their own dedicated
            // window that cannot be starved by earlier shutdown phases.
            if let Some(container) = app_handle.try_state::<Container>() {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_vector_flush_slower_than_the_other_index_closes_runs_to_completion() {
        let finished = AtomicBool::new(false);
        flush_vector_index(async {
            tokio::time::sleep(INDEX_CLOSE_TIMEOUT * 2).await;
            finished.store(true, Ordering::SeqCst);
            Ok(true)
        })
        .await;
        assert!(finished.load(Ordering::SeqCst));
    }

    #[test]
    fn shutdown_timeout_budget_never_starves_database_close() {
        let phase1_worst_case = TASKS_WAIT_TIMEOUT
            .max(JOBS_DRAIN_TIMEOUT + SUSPEND_RUNNING_TIMEOUT)
            .max(WORKERS_STOP_TIMEOUT)
            .max(SIDECAR_SHUTDOWN_TIMEOUT)
            .max(HUB_STOP_TIMEOUT);
        let phase2_worst_case = INDEX_CLOSE_TIMEOUT;

        assert!(
            PRE_DB_SHUTDOWN_TIMEOUT > phase1_worst_case + phase2_worst_case,
            "PRE_DB_SHUTDOWN_TIMEOUT ({PRE_DB_SHUTDOWN_TIMEOUT:?}) must exceed bounded pre-DB phases ({:?})",
            phase1_worst_case + phase2_worst_case
        );
        assert!(
            TOTAL_SHUTDOWN_TIMEOUT > PRE_DB_SHUTDOWN_TIMEOUT + DB_CLOSE_TIMEOUT,
            "TOTAL_SHUTDOWN_TIMEOUT ({TOTAL_SHUTDOWN_TIMEOUT:?}) must exceed PRE_DB_SHUTDOWN_TIMEOUT + DB_CLOSE_TIMEOUT ({:?})",
            PRE_DB_SHUTDOWN_TIMEOUT + DB_CLOSE_TIMEOUT
        );
    }
}
