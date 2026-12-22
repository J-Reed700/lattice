//! Managed in-app Memory Hub HTTP server lifecycle controller.
//!
//! Reuses the exact same [`HubHandle`] produced by `mount_hub` as headless
//! `bin/lattice-hub`, ensuring identical security, policy, and audit behavior
//! when running inside Lattice Desktop. Serializes `start()`/`stop()` transitions
//! via a dedicated lifecycle lock while keeping `status()` non-blocking.

use crate::features::hub::HubHandle;
use chrono::Utc;
use lattice_core::shared::error::{AppError, Result};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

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
    handle: HubHandle,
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
}

impl HubHostController {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the current runtime state snapshot without blocking active HTTP traffic.
    /// If the listener task exited unexpectedly, cleans up its `HubHandle` cleanly.
    pub async fn status(&self) -> HubHostRuntimeState {
        let finished_srv = {
            let mut guard = self.inner.lock().await;
            match &*guard {
                InnerState::Running(srv) if !srv.server_task.is_finished() => {
                    return HubHostRuntimeState::Running {
                        bound_addr: srv.bound_addr.clone(),
                        started_at: srv.started_at.clone(),
                    };
                }
                InnerState::Running(_) => {
                    match std::mem::replace(&mut *guard, InnerState::Stopped) {
                        InnerState::Running(srv) => Some(srv),
                        _ => None,
                    }
                }
                InnerState::Stopped => return HubHostRuntimeState::Stopped,
                InnerState::Failed(msg) => {
                    return HubHostRuntimeState::Failed {
                        message: msg.clone(),
                    };
                }
            }
        };
        if let Some(srv) = finished_srv {
            let _ = srv.server_task.await;
            srv.handle.shutdown().await;
        }
        HubHostRuntimeState::Stopped
    }

    /// Starts serving `handle.router` on `bind_addr`. Serialized against concurrent
    /// `start()`/`stop()` calls; stops any previously running listener cleanly first.
    pub async fn start(
        &self,
        bind_addr: SocketAddr,
        handle: HubHandle,
    ) -> Result<HubHostRuntimeState> {
        let _op_guard = self.lifecycle_op.lock().await;
        self.stop_locked().await;

        let listener = match TcpListener::bind(bind_addr).await {
            Ok(l) => l,
            Err(err) => {
                let msg = format!("Could not bind Memory Hub to {bind_addr}: {err}");
                handle.shutdown().await;
                let mut guard = self.inner.lock().await;
                *guard = InnerState::Failed(msg.clone());
                return Err(AppError::InvalidInput(msg));
            }
        };
        let actual_addr = listener
            .local_addr()
            .map(|a| a.to_string())
            .unwrap_or_else(|_| bind_addr.to_string());
        let started_at = Utc::now().to_rfc3339();

        let router = handle.router.clone();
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
            handle,
        };
        let mut guard = self.inner.lock().await;
        *guard = InnerState::Running(Box::new(running));
        Ok(HubHostRuntimeState::Running {
            bound_addr: actual_addr,
            started_at,
        })
    }

    /// Gracefully stops the in-app listener, stops the staging sweep, and flushes
    /// all queued audit records to SQLite.
    pub async fn stop(&self) -> HubHostRuntimeState {
        let _op_guard = self.lifecycle_op.lock().await;
        self.stop_locked().await
    }

    async fn stop_locked(&self) -> HubHostRuntimeState {
        let taken = {
            let mut guard = self.inner.lock().await;
            std::mem::replace(&mut *guard, InnerState::Stopped)
        };
        if let InnerState::Running(srv) = taken {
            srv.handle.shutdown_token.cancel();
            let _ = srv.server_task.await;
            srv.handle.shutdown().await;
        }
        HubHostRuntimeState::Stopped
    }
}
