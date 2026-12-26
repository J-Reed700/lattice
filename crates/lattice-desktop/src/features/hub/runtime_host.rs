//! Managed in-app Memory Hub HTTP server lifecycle controller.
//!
//! Reuses the exact same [`HubHandle`] produced by `mount_hub` as headless
//! `bin/lattice-hub`, ensuring identical security, policy, and audit behavior
//! when running inside Lattice Desktop. Serializes `start()`/`stop()` transitions
//! via a dedicated lifecycle lock while keeping `status()` non-blocking.

use crate::features::hub::ingestor::AdoptedDocumentIndexer;
use crate::features::hub::HubHandle;
use axum::body::{Body, HttpBody};
use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use futures::{stream, StreamExt};
use lattice_core::shared::error::{AppError, Result};
use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// How long requests already in progress may finish after the user stops the
/// server. Bounded because a client that stops reading would otherwise keep the
/// server, and the button that stops it, waiting for as long as it stays connected.
pub const UI_DRAIN: Duration = Duration::from_secs(5);

/// The same when Lattice quits. Shorter than the two seconds `bootstrap::shutdown`
/// allows the Hub, so the audit records are still saved.
pub const EXIT_DRAIN: Duration = Duration::from_secs(1);

/// Snapshot of the in-app Memory Hub HTTP host runtime state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HubHostRuntimeState {
    Stopped,
    Running {
        bound_addr: String,
        started_at: String,
    },
    Failed {
        message: String,
    },
}

struct RunningServer {
    bound_addr: String,
    started_at: String,
    server_task: JoinHandle<()>,
    /// Ends the requests still in progress when the drain runs out.
    cut_off: CancellationToken,
    handle: HubHandle,
}

impl RunningServer {
    async fn stop(mut self, drain: Duration) {
        self.handle.shutdown_token.cancel();
        if tokio::time::timeout(drain, &mut self.server_task)
            .await
            .is_err()
        {
            tracing::warn!("Memory Hub requests were still open; ending them");
            self.cut_off.cancel();
            self.server_task.abort();
            let _ = self.server_task.await;
        }
        self.handle.shutdown().await;
    }
}

/// Ends a download still being sent when `cut_off` fires. The connection that
/// sends it outlives the server's own task, so aborting that is not enough.
///
/// A download cut short ends with an error, so the client never takes what it
/// has for the whole file. A body that is already complete in memory is left as
/// it is: it ends by itself, and keeps its length.
fn end_when_cut_off(response: Response, cut_off: CancellationToken) -> Response {
    if response.body().size_hint().exact().is_some() {
        return response;
    }
    response.map(|body| {
        let ended_by = cut_off.clone();
        let cut_short = stream::once(async move { ended_by.is_cancelled() })
            .filter(|cut| std::future::ready(*cut))
            .map(|_| {
                Err(axum::Error::new(std::io::Error::new(
                    std::io::ErrorKind::ConnectionAborted,
                    "the Memory Hub was stopped",
                )))
            });
        Body::from_stream(
            body.into_data_stream()
                .take_until(cut_off.cancelled_owned())
                .chain(cut_short),
        )
    })
}

#[derive(Default)]
enum InnerState {
    #[default]
    Stopped,
    Running(Box<RunningServer>),
    Failed(String),
}

/// Tauri-managed controller governing the optional in-app Memory Hub HTTP host.
#[derive(Clone, Default)]
pub struct HubHostController {
    inner: Arc<Mutex<InnerState>>,
    /// Serializes `start()` and `stop()` calls so concurrent transitions never
    /// race or leak a bound TCP listener / audit drainer.
    lifecycle_op: Arc<Mutex<()>>,
    /// Indexes what the servers take in. Outlives each of them.
    indexer: Arc<OnceLock<Arc<dyn AdoptedDocumentIndexer>>>,
}

impl HubHostController {
    pub fn new() -> Self {
        Self::default()
    }

    /// The indexer every server started here shares, made on first use.
    pub(crate) fn indexer_or_init(
        &self,
        make: impl FnOnce() -> Arc<dyn AdoptedDocumentIndexer>,
    ) -> Arc<dyn AdoptedDocumentIndexer> {
        Arc::clone(self.indexer.get_or_init(make))
    }

    /// Returns the current runtime state snapshot without blocking active HTTP traffic.
    /// If the listener task exited unexpectedly, cleans up its `HubHandle` cleanly.
    pub async fn status(&self) -> HubHostRuntimeState {
        match &*self.inner.lock().await {
            InnerState::Running(srv) if !srv.server_task.is_finished() => {
                return HubHostRuntimeState::Running {
                    bound_addr: srv.bound_addr.clone(),
                    started_at: srv.started_at.clone(),
                };
            }
            InnerState::Running(_) => {}
            InnerState::Stopped => return HubHostRuntimeState::Stopped,
            InnerState::Failed(message) => {
                return HubHostRuntimeState::Failed {
                    message: message.clone(),
                };
            }
        }
        // A `start` or `stop` under way cleans up the exited server itself.
        if let Ok(_op_guard) = self.lifecycle_op.try_lock() {
            let exited = matches!(
                &*self.inner.lock().await,
                InnerState::Running(srv) if srv.server_task.is_finished()
            );
            if exited {
                self.stop_locked(Duration::ZERO).await;
            }
        }
        HubHostRuntimeState::Stopped
    }

    /// Starts serving `handle.router` on `bind_addr`, replacing any running server.
    /// Serialized against concurrent `start()`/`stop()` calls. A running server on
    /// another port keeps running when the new address cannot be used.
    pub async fn start(
        &self,
        bind_addr: SocketAddr,
        handle: HubHandle,
    ) -> Result<HubHostRuntimeState> {
        let _op_guard = self.lifecycle_op.lock().await;
        let running_port = match &*self.inner.lock().await {
            InnerState::Running(srv) if !srv.server_task.is_finished() => srv
                .bound_addr
                .parse::<SocketAddr>()
                .ok()
                .map(|addr| addr.port()),
            _ => None,
        };
        // Two servers cannot share a port, so the running one has to give it up first.
        let keeps_running = running_port.is_some_and(|port| port != bind_addr.port());
        if !keeps_running {
            self.stop_locked(UI_DRAIN).await;
        }

        let listener = match TcpListener::bind(bind_addr).await {
            Ok(l) => l,
            Err(err) => {
                let msg = format!("Could not bind Memory Hub to {bind_addr}: {err}");
                handle.shutdown().await;
                if !keeps_running {
                    *self.inner.lock().await = InnerState::Failed(msg.clone());
                }
                return Err(AppError::InvalidInput(msg));
            }
        };
        self.stop_locked(UI_DRAIN).await;
        let actual_addr = listener
            .local_addr()
            .map(|a| a.to_string())
            .unwrap_or_else(|_| bind_addr.to_string());
        let started_at = Utc::now().to_rfc3339();

        let cut_off = CancellationToken::new();
        let request_cut_off = cut_off.clone();
        let router = handle.router.clone().layer(middleware::from_fn(
            move |request: Request, next: Next| {
                let cut_off = request_cut_off.clone();
                async move {
                    tokio::select! {
                        response = next.run(request) => end_when_cut_off(response, cut_off.clone()),
                        () = cut_off.cancelled() => StatusCode::SERVICE_UNAVAILABLE.into_response(),
                    }
                }
            },
        ));
        let serve_shutdown = handle.shutdown_token.clone();
        // raw-spawn: managed in-app HTTP listener joined cleanly in HubHostController::stop()
        let server_task = tokio::spawn(async move {
            let server = axum::serve(listener, router).with_graceful_shutdown(async move {
                serve_shutdown.cancelled().await;
            });
            if let Err(err) = server.await {
                tracing::error!(%err, "In-app Memory Hub HTTP server exited with error");
            }
        });

        let running = RunningServer {
            bound_addr: actual_addr.clone(),
            started_at: started_at.clone(),
            server_task,
            cut_off,
            handle,
        };
        let mut guard = self.inner.lock().await;
        *guard = InnerState::Running(Box::new(running));
        Ok(HubHostRuntimeState::Running {
            bound_addr: actual_addr,
            started_at,
        })
    }

    /// Stops the in-app listener, giving requests in progress `drain` to finish,
    /// stops the staging sweep, and flushes all queued audit records to SQLite.
    pub async fn stop(&self, drain: Duration) -> HubHostRuntimeState {
        let _op_guard = self.lifecycle_op.lock().await;
        self.stop_locked(drain).await
    }

    /// Stops the server because it could not restart with what was saved, and keeps
    /// the reason for the user.
    pub async fn stop_after_failure(&self, message: String) {
        let _op_guard = self.lifecycle_op.lock().await;
        self.stop_locked(UI_DRAIN).await;
        *self.inner.lock().await = InnerState::Failed(message);
    }

    async fn stop_locked(&self, drain: Duration) -> HubHostRuntimeState {
        let taken = {
            let mut guard = self.inner.lock().await;
            std::mem::replace(&mut *guard, InnerState::Stopped)
        };
        if let InnerState::Running(srv) = taken {
            srv.stop(drain).await;
        }
        HubHostRuntimeState::Stopped
    }
}
