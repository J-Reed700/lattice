//! The life of one in-flight download.
//!
//! Covers resume-offset recovery, progress reporting, reacting to a stop
//! signal, finalisation (validation, checksum verification and terminal
//! state), releasing the slot and publishing the terminal event.

use super::send_terminal_event;
use crate::download::download_repository::DownloadRepository;
use crate::download::engine::{DownloadEngine, DownloadOptions, DownloadResult, ProgressCallback};
use crate::download::manager::state::{ActiveDownload, StopReason};
use crate::download::manager::validation::{
    adopt_in_place_partial, final_file_already_complete, recover_resume_offset, replace_file,
    validate_downloaded_file,
};
use crate::file_cleanup::FileCleanupService;
use lattice_core::application::ports::download_manager::DownloadEvent;
use lattice_core::domain::download::{Checksum, DownloadError, DownloadSession};
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{mpsc, watch, RwLock};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

/// Everything a spawned transfer task owns.
pub(super) struct TransferWorker {
    pub(super) engine: Arc<dyn DownloadEngine>,
    pub(super) repository: Arc<dyn DownloadRepository>,
    pub(super) event_tx: mpsc::Sender<DownloadEvent>,
    pub(super) shutdown: CancellationToken,
    pub(super) active_downloads: Arc<RwLock<HashMap<String, ActiveDownload>>>,
    pub(super) auth_tokens: Arc<RwLock<HashMap<String, String>>>,
    pub(super) file_cleanup: Arc<FileCleanupService>,
    pub(super) id: String,
    pub(super) url: String,
    pub(super) destination: PathBuf,
    pub(super) part: PathBuf,
    pub(super) checksum: Option<Checksum>,
    pub(super) known_total: Option<u64>,
    pub(super) auth_token: Option<String>,
}

impl TransferWorker {
    /// Runs the download from what is already on disk to a released slot and,
    /// unless it was told to stop, a terminal event.
    pub(super) async fn run(mut self, mut cancel_rx: mpsc::Receiver<StopReason>) {
        info!(session_id = %self.id, "Download started");

        // The finished file is already in place: complete with no
        // transfer and no rename.
        let terminal_event = if final_file_already_complete(
            &self.destination,
            &self.part,
            self.known_total,
            self.checksum.as_ref(),
            &self.file_cleanup,
        )
        .await
        {
            self.complete_in_place().await
        } else {
            let resume_from = self.resume_offset().await;

            // Latest progress occupies one slot regardless of callback rate or
            // database latency. Persistence happens in the transfer task itself.
            let (progress_tx, mut progress_rx) = watch::channel(None::<(u64, f64)>);
            let progress_callback: ProgressCallback = Arc::new(move |bytes, speed| {
                progress_tx.send_replace(Some((bytes, speed)));
            });

            let mut transfer = self.engine.download(DownloadOptions {
                url: self.url.clone(),
                destination: self.part.clone(),
                known_total: self.known_total,
                resume_from,
                progress_callback: Some(progress_callback),
                auth_token: self.auth_token.take(),
            });
            // `Some(result)` when the transfer ran to completion or failed; `None`
            // when told to stop. No early return here: the cleanup below must run, or
            // the session keeps its concurrency slot and auth token.
            let outcome = self
                .transfer_until_stopped(&mut transfer, &mut progress_rx, &mut cancel_rx)
                .await;
            self.flush_progress(&mut progress_rx).await;
            self.settle(outcome).await
        };

        self.release().await;

        // Publish only after the active slot and auth token are released.
        // The bridge can now safely promote queued work on this terminal
        // event without racing the worker's cleanup.
        if let Some(event) = terminal_event {
            send_terminal_event(&self.event_tx, &self.shutdown, event).await;
        }
    }

    /// Completes the row for a file that is already in place. Emits `Completed`
    /// only after the completed state is durably persisted to the repository.
    async fn complete_in_place(&self) -> Option<DownloadEvent> {
        info!(session_id = %self.id, "Destination already holds the complete file");
        match self.repository.get(&self.id).await {
            Ok(Some(mut session)) => {
                session.update_progress(self.known_total.unwrap_or(0), 0.0);
                match self.mark_completed(&mut session).await {
                    Ok(()) => Some(self.completed_event()),
                    Err(e) => {
                        error!(
                            session_id = %self.id,
                            error = %e,
                            "In-place completion could not persist Completed state"
                        );
                        Some(DownloadEvent::Failed {
                            id: self.id.clone(),
                            error: format!(
                                "Download file exists on disk, but persisting completion failed: {e}"
                            ),
                        })
                    }
                }
            }
            Ok(None) => None,
            Err(e) => {
                error!(
                    session_id = %self.id,
                    error = %e,
                    "Failed to load download session during in-place completion"
                );
                Some(DownloadEvent::Failed {
                    id: self.id.clone(),
                    error: format!("Failed to load download session: {e}"),
                })
            }
        }
    }

    /// The offset to resume the `.part` from, or `None` to start from byte 0.
    async fn resume_offset(&self) -> Option<u64> {
        let Ok(Some(current_session)) = self.repository.get(&self.id).await else {
            return None;
        };
        let recorded = current_session.progress().bytes_downloaded();
        let total = current_session.progress().total_bytes();
        // An earlier build wrote the destination in place; a
        // strictly partial file there becomes the `.part` to resume.
        // Only a checksum can vouch for bytes the new session did not write.
        if self.checksum.is_some() {
            adopt_in_place_partial(&self.destination, &self.part, total).await;
        }
        match tokio::fs::metadata(&self.part).await {
            Ok(metadata) => {
                let file_size = metadata.len();
                let offset = recover_resume_offset(recorded, file_size, total);

                if let Some(offset) = offset {
                    info!(
                        session_id = %self.id,
                        recorded_bytes = recorded,
                        file_bytes = file_size,
                        "Resuming from authoritative partial-file length"
                    );
                    Some(offset)
                } else {
                    warn!(
                        session_id = %self.id,
                        recorded_bytes = recorded,
                        file_bytes = file_size,
                        total_bytes = ?total,
                        "Partial file failed resume consistency checks; restarting"
                    );
                    None
                }
            }
            Err(_) => {
                if recorded > 0 {
                    warn!(
                        session_id = %self.id,
                        "Partial file missing, starting fresh"
                    );
                }
                None
            }
        }
    }

    /// Drives the transfer, reporting its progress, until it ends (`Some`) or
    /// the task is told to stop (`None`).
    async fn transfer_until_stopped<F: Future + Unpin>(
        &self,
        transfer: &mut F,
        progress_rx: &mut watch::Receiver<Option<(u64, f64)>>,
        cancel_rx: &mut mpsc::Receiver<StopReason>,
    ) -> Option<F::Output> {
        let mut progress_tick = tokio::time::interval(std::time::Duration::from_millis(250));
        progress_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = self.shutdown.cancelled() => {
                    break None;
                }
                result = &mut *transfer => break Some(result),
                _ = progress_tick.tick() => {
                    if progress_rx.has_changed().unwrap_or(false) {
                        let latest = *progress_rx.borrow_and_update();
                        if let Some((bytes, speed)) = latest {
                            self.report_progress(bytes, speed).await;
                        }
                    }
                }
                reason = cancel_rx.recv() => {
                    let reason = reason.unwrap_or(StopReason::Cancel);
                    info!(session_id = %self.id, ?reason, "Download stopped");

                    // Caller joins this task, then persists pause/cancel with
                    // the final progress. It cannot race a resumed transfer.
                    break None;
                }
            }
        }
    }

    /// Saves one progress reading and offers it to the UI, which misses it if
    /// the event channel is full.
    async fn report_progress(&self, bytes: u64, speed: f64) {
        if let Err(error) = self
            .repository
            .update_progress(&self.id, bytes, speed)
            .await
        {
            error!(%error, "Could not persist download progress");
        }
        let _ = self.event_tx.try_send(DownloadEvent::Progress {
            id: self.id.clone(),
            bytes_downloaded: bytes,
            bytes_per_second: speed,
        });
    }

    /// No progress work can run after the terminal transition. Flush
    /// the last callback even if the transfer finishes between ticks.
    async fn flush_progress(&self, progress_rx: &mut watch::Receiver<Option<(u64, f64)>>) {
        let latest = *progress_rx.borrow_and_update();
        if let Some((bytes, speed)) = latest {
            if let Err(error) = self
                .repository
                .update_progress(&self.id, bytes, speed)
                .await
            {
                error!(%error, "Could not flush final download progress");
            }
        }
    }

    /// Records how the transfer ended and returns the event announcing it, or
    /// `None` when there is none to send.
    async fn settle(
        &self,
        outcome: Option<Result<DownloadResult, DownloadError>>,
    ) -> Option<DownloadEvent> {
        match outcome {
            Some(Ok(result)) => self.install(result).await,
            Some(Err(error)) => self.record_transfer_error(error).await,
            // Stopped rather than finished: fall through to the shared
            // cleanup so the concurrency slot and auth token are released.
            None => {
                self.pause_if_shutting_down().await;
                None
            }
        }
    }

    /// On application shutdown, leaves an active session paused and saved.
    async fn pause_if_shutting_down(&self) {
        if self.shutdown.is_cancelled() {
            if let Ok(Some(mut session)) = self.repository.get(&self.id).await {
                if session.state().is_active() {
                    let _ = session.pause();
                    let _ = self.repository.update(&session).await;
                }
            }
        }
    }

    /// Verifies the downloaded `.part`, moves it into place and completes the
    /// row, or fails the row. `None` when the row can't be read.
    async fn install(&self, result: DownloadResult) -> Option<DownloadEvent> {
        info!(
            session_id = %self.id,
            bytes = result.bytes_downloaded,
            "Download completed successfully"
        );

        let Ok(Some(mut session)) = self.repository.get(&self.id).await else {
            return None;
        };
        session.update_progress(result.bytes_downloaded, 0.0);

        let expected_size = session
            .progress()
            .total_bytes()
            .unwrap_or(result.bytes_downloaded);

        // A size or checksum failure discards the `.part`
        // (never the destination) and fails the row with one
        // plain sentence; the detail stays in the log.
        if let Some(message) = self.rejection(expected_size, &result.sha256_checksum).await {
            self.file_cleanup.delete_file_best_effort(&self.part).await;
            session.update_progress(0, 0.0);
            return Some(self.mark_failed(&mut session, message).await);
        }

        // Verified: only now does the file appear at its final
        // path, and only then is the session Completed.
        if let Err(e) = replace_file(&self.part, &self.destination).await {
            error!(
                session_id = %self.id,
                error = %e,
                "Could not move the verified download into place"
            );
            let message =
                "The download finished but the file couldn't be moved into place. Try again."
                    .to_string();
            return Some(self.mark_failed(&mut session, message).await);
        }

        // Mark as completed — only emit Completed once the database write
        // succeeds, so downstream subscribers never observe a completion that
        // was not durably persisted.
        match self.mark_completed(&mut session).await {
            Ok(()) => {
                info!(session_id = %self.id, "Download marked as completed");
                Some(self.completed_event())
            }
            Err(e) => {
                error!(
                    session_id = %self.id,
                    error = %e,
                    "Download file moved into place, but persisting Completed state failed"
                );
                Some(DownloadEvent::Failed {
                    id: self.id.clone(),
                    error: format!(
                        "Download finished on disk, but persisting completion failed: {e}"
                    ),
                })
            }
        }
    }

    /// Why the `.part` can't be accepted, as the sentence the row shows.
    async fn rejection(&self, expected_size: u64, actual_sha256: &str) -> Option<String> {
        if let Err(validation_error) = validate_downloaded_file(&self.part, expected_size).await {
            error!(
                session_id = %self.id,
                error = %validation_error,
                "Downloaded file validation failed"
            );
            return Some(validation_error.user_message());
        }
        let expected_checksum = self.checksum.as_ref()?;
        let mismatch = expected_checksum.verify(actual_sha256).err()?;
        error!(
            session_id = %self.id,
            expected = expected_checksum.value(),
            actual = %actual_sha256,
            "Checksum verification failed"
        );
        Some(mismatch.user_message())
    }

    /// Fails the row for a transfer that ended in `error`. `None` when the row
    /// can't be read.
    async fn record_transfer_error(&self, error: DownloadError) -> Option<DownloadEvent> {
        error!(
            session_id = %self.id,
            error = %error,
            "Download failed"
        );

        let Ok(Some(mut session)) = self.repository.get(&self.id).await else {
            return None;
        };
        Some(self.mark_failed(&mut session, error.user_message()).await)
    }

    /// Fails the row with `message`, saves it and returns the event saying so.
    async fn mark_failed(&self, session: &mut DownloadSession, message: String) -> DownloadEvent {
        if let Err(e) = session.fail(message.clone()) {
            error!(session_id = %self.id, error = %e, "Failed to mark session as failed");
        }
        let _ = self.save(session).await;
        DownloadEvent::Failed {
            id: self.id.clone(),
            error: message,
        }
    }

    async fn mark_completed(&self, session: &mut DownloadSession) -> Result<(), DownloadError> {
        session.complete().inspect_err(|e| {
            error!(session_id = %self.id, error = %e, "Failed to mark session as completed");
        })?;
        self.save(session).await
    }

    async fn save(&self, session: &DownloadSession) -> Result<(), DownloadError> {
        const RETRY_DELAYS_MS: [u64; 2] = [50, 150];
        for (attempt, delay_ms) in RETRY_DELAYS_MS.iter().enumerate() {
            match self.repository.update(session).await {
                Ok(()) => return Ok(()),
                Err(e) if !self.shutdown.is_cancelled() => {
                    let delay = std::time::Duration::from_millis(*delay_ms);
                    warn!(
                        session_id = %self.id,
                        error = %e,
                        attempt = attempt + 1,
                        ?delay,
                        "Failed to update session in database; retrying"
                    );
                    tokio::select! {
                        biased;
                        _ = self.shutdown.cancelled() => {
                            error!(
                                session_id = %self.id,
                                error = %e,
                                "Failed to update session in database during shutdown"
                            );
                            return Err(e);
                        }
                        _ = tokio::time::sleep(delay) => {}
                    }
                }
                Err(e) => {
                    error!(
                        session_id = %self.id,
                        error = %e,
                        "Failed to update session in database"
                    );
                    return Err(e);
                }
            }
        }
        self.repository.update(session).await.inspect_err(|e| {
            error!(session_id = %self.id, error = %e, "Failed to update session in database");
        })
    }

    fn completed_event(&self) -> DownloadEvent {
        DownloadEvent::Completed {
            id: self.id.clone(),
        }
    }

    /// Frees the concurrency slot, then the auth token. Each lock is dropped at
    /// once: the bridge that drains the event channel reads `active_downloads`
    /// to promote queued work, so a lock held while an event waits for room
    /// would leave the two waiting on each other.
    async fn release(&self) {
        self.active_downloads.write().await.remove(&self.id);
        self.auth_tokens.write().await.remove(&self.id);
    }
}
