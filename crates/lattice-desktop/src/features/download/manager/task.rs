//! Spawning a single transfer task, and delivering download events.
//!
//! [`worker`] holds what a spawned task does with the download; this module
//! prepares it, spawns it and registers it as active.

use super::state::{ActiveDownload, DownloadManagerService, StopReason};
use lattice_core::application::ports::download_manager::DownloadEvent;
use lattice_core::domain::download::{DownloadError, DownloadSession};
use tokio::sync::mpsc;
use tracing::warn;
use worker::TransferWorker;

mod worker;

const CONTROL_EVENT_DELIVERY_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(250);

/// Control events are snapshots of state already committed to the repository.
/// They must never hold the queue gate indefinitely when the UI bridge stalls.
pub(super) async fn send_control_event(
    event_tx: &mpsc::Sender<DownloadEvent>,
    shutdown: &tokio_util::sync::CancellationToken,
    event: DownloadEvent,
) {
    let result = tokio::select! {
        biased;
        _ = shutdown.cancelled() => return,
        result = tokio::time::timeout(CONTROL_EVENT_DELIVERY_TIMEOUT, event_tx.send(event)) => {
            match result {
                Ok(result) => result,
                Err(_) => {
                    warn!("Timed out sending download state notification; repository state remains authoritative");
                    return;
                }
            }
        }
    };

    if let Err(error) = result {
        warn!(%error, "Download event bridge is closed; repository state remains authoritative");
    }
}

/// Terminal notifications drive model-download saga updates, so give them a
/// bounded chance to reach the bridge without retaining waiting tasks. The
/// session row is authoritative if delivery times out.
pub(super) async fn send_terminal_event(
    event_tx: &mpsc::Sender<DownloadEvent>,
    shutdown: &tokio_util::sync::CancellationToken,
    event: DownloadEvent,
) {
    let result = tokio::select! {
        biased;
        _ = shutdown.cancelled() => {
            warn!("Application shutdown interrupted terminal download notification; refresh from repository state to recover");
            return;
        }
        result = tokio::time::timeout(CONTROL_EVENT_DELIVERY_TIMEOUT, event_tx.send(event)) => {
            match result {
                Ok(result) => result,
                Err(_) => {
                    warn!("Timed out sending terminal download notification; refresh from repository state to recover");
                    return;
                }
            }
        }
    };

    if let Err(error) = result {
        warn!(%error, "Download event bridge is closed; terminal repository state remains authoritative");
    }
}

impl DownloadManagerService {
    pub(super) async fn start_download_task(&self, id: &str) -> Result<(), DownloadError> {
        let session = self
            .repository
            .get(id)
            .await?
            .ok_or_else(|| DownloadError::SessionNotFound(id.to_string()))?;

        if self.active_downloads.read().await.contains_key(id) {
            return Ok(());
        }

        let mut session = session;
        if !session.state().is_active() {
            session.start()?;
            self.repository.update(&session).await?;
        }

        let (cancel_tx, cancel_rx) = mpsc::channel::<StopReason>(1);
        let session_id = session.id().to_string();
        let worker = self.prepare_worker(&session).await;

        // Register before the worker can finish/remove itself.
        let mut active = self.active_downloads.write().await;
        let task_handle = self.background.spawn(worker.run(cancel_rx));

        if task_handle.is_none() {
            // Admission can close after the session was marked Downloading.
            // The queue caller marks the durable row failed; release its
            // per-session credential here because no worker will own cleanup.
            self.auth_tokens.write().await.remove(&session_id);
            return Err(DownloadError::NetworkError(
                "Application is shutting down".into(),
            ));
        }
        active.insert(
            session_id.clone(),
            ActiveDownload {
                task_handle,
                cancel_tx: Some(cancel_tx),
            },
        );

        // Register the live worker before attempting UI notification. A full
        // event channel must never leave a Downloading row with no owner.
        if let Err(error) = self.event_tx.try_send(DownloadEvent::Started {
            id: session_id.clone(),
        }) {
            warn!(
                download_id = %session_id,
                %error,
                "Could not queue Started notification; repository state remains authoritative"
            );
        }

        Ok(())
    }

    /// Takes from the manager and the session everything the spawned task owns.
    async fn prepare_worker(&self, session: &DownloadSession) -> TransferWorker {
        let id = session.id().to_string();
        let url = session.url().to_string();

        let auth_token = {
            let tokens = self.auth_tokens.read().await;
            tokens.get(&id).cloned()
        };
        let auth_token = match auth_token {
            Some(token) => Some(token),
            None => self.resolve_auth_token(&url, None).await,
        };

        TransferWorker {
            engine: self.engine.clone(),
            repository: self.repository.clone(),
            event_tx: self.event_tx.clone(),
            shutdown: self.shutdown.clone(),
            active_downloads: self.active_downloads.clone(),
            auth_tokens: self.auth_tokens.clone(),
            file_cleanup: self.file_cleanup.clone(),
            id,
            url,
            destination: session.destination().clone(),
            // The transfer writes here and only a verified file is renamed onto
            // `destination`, so that path never holds a partial file.
            part: session.working_path(),
            checksum: session.checksum().cloned(),
            known_total: session.progress().total_bytes(),
            auth_token,
        }
    }
}
