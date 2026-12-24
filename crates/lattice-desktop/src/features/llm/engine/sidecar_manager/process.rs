use super::*;
use lattice_core::shared::process::BoundCommand;

/// Live sidecar process handle.
///
/// Holds the OS process and the channel of events from it. Dropping
/// the handle terminates the child via `kill()`. The inner mutex uses
/// `parking_lot::Mutex` so `Drop` can lock it without an async runtime.
pub struct SidecarHandle {
    /// `127.0.0.1:<port>` — the HTTP base URL the LLM client posts to.
    pub(super) endpoint: String,

    /// Bearer token this server was launched with. Loopback is not a trust
    /// boundary: without it any local process — including a page in the user's
    /// browser, which can reach 127.0.0.1 — could generate on the user's GPU
    /// and read back the model path. Never logged.
    pub(super) api_token: String,

    /// Process handle. Sync `Mutex` because `Drop` takes the child too.
    /// `Option` so the kill owner takes the child exactly once.
    pub(super) child: Arc<SyncMutex<Option<ServerProcess>>>,

    /// The `--ctx-size` this server was launched with: the window saved for the
    /// model, else the one it was trained for. Prompt budgets must use this
    /// value, or llama-server truncates the prompt server-side.
    pub(super) context_size: u32,

    /// The build that actually started, after any fallback.
    pub(super) binary: SidecarBinary,

    /// The `-ngl` this server was actually launched with, after any fallback.
    pub(super) n_gpu_layers: u32,

    /// The registry slot this handle owns, released when it dies.
    pub(super) registration: Option<Registration>,

    /// Held for the life of the process so no other spawn is handed this port.
    pub(super) _port: PortReservation,

    /// Set when the server that finally ran is not the one that was asked
    /// for: a GPU machine running CPU-only. Callers log it; without it a
    /// degradation is invisible outside a warn line.
    pub(super) degraded: Option<String>,

    /// Admission for this server, shared by every role's client on it: the
    /// roles compete for the same slots and the same window, so they queue in
    /// one place. Sized from the server's `/props` the first time a role
    /// connects.
    pub(super) scheduler: tokio::sync::OnceCell<Arc<InferenceScheduler>>,
}

/// A handle's slot in the process registry. The registry lives in Tauri
/// managed state, so releasing the slot means looking it up again.
pub(super) struct Registration {
    pub(super) app: AppHandle,
    pub(super) id: u64,
}

impl Registration {
    /// Never called while a child mutex is held: `register` locks the registry
    /// and then a child, so the reverse order would be a lock cycle.
    pub(super) fn release(&self) {
        if let Some(registry) = self.app.try_state::<SidecarRegistry>() {
            registry.unregister(self.id);
        }
    }
}

impl SidecarHandle {
    /// This server's scheduler, made by `size` on first use.
    pub(crate) async fn scheduler<F, Fut>(&self, size: F) -> Arc<InferenceScheduler>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = InferenceScheduler>,
    {
        Arc::clone(
            self.scheduler
                .get_or_init(|| async { Arc::new(size().await) })
                .await,
        )
    }

    /// Base URL of the local llama-server HTTP API, e.g.
    /// `http://127.0.0.1:53412`. Pass to `LlamaCppLlm::sidecar`.
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Bearer token every request to this sidecar must carry, `/health`
    /// included. Treat as a secret: it must not reach a log or an error body.
    pub fn api_token(&self) -> &str {
        &self.api_token
    }

    /// Context window, in tokens, that this sidecar was launched with.
    pub fn context_size(&self) -> u32 {
        self.context_size
    }

    /// Which bundled build is serving this handle.
    pub fn binary(&self) -> SidecarBinary {
        self.binary
    }

    /// GPU layers offloaded by this server; `0` means it runs CPU-only.
    pub fn n_gpu_layers(&self) -> u32 {
        self.n_gpu_layers
    }

    /// How this server differs from the configuration that was requested,
    /// if it does. `None` means the request was honoured exactly.
    pub fn degraded(&self) -> Option<&str> {
        self.degraded.as_deref()
    }

    /// Whether the server behind this handle is still up.
    ///
    /// The child slot is emptied by exactly two things: `stop`, and the event
    /// drain when it sees `Terminated`. So this is false for a handle that was
    /// stopped *and* for one whose server exited or crashed on its own — which
    /// is what the pool needs, since a crashed server's handle stays alive as
    /// an `Arc` for as long as any role holds it.
    pub fn is_running(&self) -> bool {
        self.child.lock().is_some()
    }

    /// Explicitly kill the sidecar. After this returns, the handle is
    /// inert; `Drop` becomes a no-op. Idempotent — second call is fine.
    pub fn stop(&self) {
        let child = self.child.lock().take();
        if let Some(registration) = self.registration.as_ref() {
            registration.release();
        }
        if let Some(child) = child {
            child.kill();
            tracing::info!("Stopped llama-server sidecar at {}", self.endpoint);
        }
    }

    /// The exit of this server's process, for somebody who must know when it
    /// is over without keeping the server alive. `None` once it has stopped.
    pub(crate) fn exit(self: &Arc<Self>) -> Option<ServerExit> {
        let exited = self.child.lock().as_ref()?.exited_receiver();
        Some(ServerExit {
            server: Arc::downgrade(self),
            exited,
        })
    }
}

/// When a server's process is over, held without owning the server: the
/// clients on it are what keep it running.
#[derive(Debug, Clone)]
pub(crate) struct ServerExit {
    server: Weak<SidecarHandle>,
    exited: watch::Receiver<bool>,
}

impl ServerExit {
    /// Waits until the OS has reaped the process, and with it the GPU memory
    /// it held. Returns at once while a client still owns the server, which
    /// keeps running for it.
    pub(crate) async fn after_release(mut self) {
        if self.server.strong_count() > 0 {
            return;
        }
        // An error means the task that owned the process is gone, and the
        // process with it.
        let _ = self.exited.wait_for(|exited| *exited).await;
    }
}

#[cfg(test)]
impl SidecarHandle {
    /// A handle on no real process: the kill requests it makes, and the exit
    /// the test decides on.
    pub(crate) fn with_test_signals() -> (Arc<Self>, Arc<tokio::sync::Notify>, watch::Sender<bool>)
    {
        let (process, kill, exited) = ServerProcess::with_test_signals();
        let handle = Self {
            endpoint: "http://127.0.0.1:9".to_owned(),
            api_token: String::new(),
            child: Arc::new(SyncMutex::new(Some(process))),
            context_size: 8_704,
            binary: SidecarBinary::Primary,
            n_gpu_layers: ALL_GPU_LAYERS,
            registration: None,
            _port: reserve_free_port(&Arc::default()).expect("a loopback port is free"),
            degraded: None,
            scheduler: tokio::sync::OnceCell::new(),
        };
        (Arc::new(handle), kill, exited)
    }
}

impl Liveness for SidecarHandle {
    fn is_running(&self) -> bool {
        SidecarHandle::is_running(self)
    }
}

impl Drop for SidecarHandle {
    fn drop(&mut self) {
        // Best-effort synchronous kill, a safety net for handles dropped outside
        // app shutdown (the registry is the primary cleanup). No holder awaits
        // while holding the child mutex, so a plain lock cannot stall here.
        self.stop();
        tracing::debug!(
            "SidecarHandle dropped; sidecar at {} stopped",
            self.endpoint
        );
    }
}

/// A spawned sidecar that kills itself if dropped before it becomes a
/// [`SidecarHandle`]. Dropping a [`ServerProcess`] does not kill the OS
/// process, so a future cancelled during the readiness wait would otherwise
/// leave a full-weight server holding its memory and port with no owner.
pub(in crate::features::llm::engine) struct SpawnedChild {
    pub(super) child: Arc<SyncMutex<Option<ServerProcess>>>,
    pub(super) registration: Option<Registration>,
    pub(super) endpoint: String,
    pub(super) armed: bool,
}

impl SpawnedChild {
    /// Spawn `binary` and register it. Registration happens before readiness
    /// so the shutdown sweep can find a child that never became ready.
    pub(super) async fn spawn(
        app: &AppHandle,
        binary: SidecarBinary,
        args: Vec<String>,
        endpoint: &str,
        api_token: &str,
        invalidate_preflight: bool,
    ) -> Result<(Receiver<ServerEvent>, Self), AttemptError> {
        let program = binary
            .installed_path()
            .map_err(|err| spawn_failure(binary, &err))?;
        // The key goes in the environment, not `--api-key`: argv is world-
        // readable through `ps` to every process on the machine, which is the
        // same set of processes the key exists to keep off the port.
        let command = BoundCommand::new(program)
            .args(args)
            .env("LLAMA_API_KEY", api_token);
        let (rx, child) = child::start(command)
            .await
            .map_err(|err| spawn_failure(binary, &err))?;

        // It executed, so whatever a stale preflight says about this build is
        // out of date — including an `Unusable` verdict reached from a bare
        // signal, which is what a jetsam kill looks like.
        let registry = app.try_state::<SidecarRegistry>();
        if invalidate_preflight {
            if let Some(registry) = &registry {
                registry.preflight.forget(binary);
            }
        }

        let child = Arc::new(SyncMutex::new(Some(child)));
        let registration = match registry {
            Some(registry) => match registry.register(&child, endpoint) {
                Some(id) => Some(Registration {
                    app: app.clone(),
                    id,
                }),
                None => {
                    return Err(AttemptError::fatal(
                        "Sidecar registry is shutting down".to_string(),
                    ));
                }
            },
            None => {
                tracing::debug!(
                    "SidecarRegistry not managed by AppHandle; falling back to Drop-only cleanup"
                );
                None
            }
        };

        Ok((
            rx,
            Self {
                child,
                registration,
                endpoint: endpoint.to_string(),
                armed: true,
            },
        ))
    }

    pub(super) async fn spawn_probe(
        app: &AppHandle,
        binary: SidecarBinary,
        args: Vec<String>,
        endpoint: &str,
    ) -> Result<(Receiver<ServerEvent>, Self), AttemptError> {
        Self::spawn(app, binary, args, endpoint, "", false).await
    }

    pub(in crate::features::llm::engine) async fn run_bounded_probe(
        app: &AppHandle,
        binary: SidecarBinary,
        arg: &str,
        endpoint: &str,
        probe_timeout: Duration,
    ) -> Option<(Vec<u8>, Vec<u8>)> {
        // A host that never managed a background scope has no shutdown to
        // stop the probe for.
        let cancellation = app
            .try_state::<Arc<lattice_core::shared::runtime::background::BackgroundTasks>>()
            .map(|tasks| tasks.token())
            .unwrap_or_default();
        if cancellation.is_cancelled() {
            return None;
        }
        let (mut rx, child) =
            match Self::spawn_probe(app, binary, vec![arg.to_string()], endpoint).await {
                Ok(spawned) => spawned,
                Err(error) => {
                    tracing::debug!(%error.message, "sidecar probe could not start");
                    return None;
                }
            };

        let collect = async {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let mut total = 0usize;
            while let Some(event) = rx.recv().await {
                match event {
                    ServerEvent::Stdout(bytes)
                        if !append_probe_line(&mut stdout, &bytes, &mut total) =>
                    {
                        tracing::debug!(
                            max_bytes = PROBE_OUTPUT_MAX_BYTES,
                            "sidecar probe output exceeded limit"
                        );
                        return None;
                    }
                    ServerEvent::Stderr(bytes)
                        if !append_probe_line(&mut stderr, &bytes, &mut total) =>
                    {
                        tracing::debug!(
                            max_bytes = PROBE_OUTPUT_MAX_BYTES,
                            "sidecar probe output exceeded limit"
                        );
                        return None;
                    }
                    ServerEvent::Terminated(_) => child.mark_exited(),
                    _ => {}
                }
            }
            Some((stdout, stderr))
        };

        tokio::select! {
            biased;
            _ = cancellation.cancelled() => None,
            result = timeout(probe_timeout, collect) => match result {
                Ok(output) => output,
                Err(_) => {
                    tracing::debug!(arg, "sidecar probe timed out");
                    None
                }
            }
        }
        // `child` remains owned through timeout/cancellation. Its Drop kills
        // unfinished children and unregisters them; completed events clear it.
    }

    /// The child slot, for the drain task to clear when the process exits.
    pub(super) fn child(&self) -> Arc<SyncMutex<Option<ServerProcess>>> {
        Arc::clone(&self.child)
    }

    pub(super) fn mark_exited(&self) {
        self.child.lock().take();
    }

    /// Disarm and hand ownership to the long-lived handle.
    pub(super) fn into_handle(
        mut self,
        config: &SidecarConfig,
        binary: SidecarBinary,
        port: PortReservation,
        api_token: String,
    ) -> SidecarHandle {
        self.armed = false;
        SidecarHandle {
            endpoint: self.endpoint.clone(),
            api_token,
            child: Arc::clone(&self.child),
            context_size: config.context_size,
            binary,
            n_gpu_layers: config.n_gpu_layers,
            registration: self.registration.take(),
            _port: port,
            degraded: None,
            scheduler: tokio::sync::OnceCell::new(),
        }
    }
}

impl Drop for SpawnedChild {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let child = self.child.lock().take();
        if let Some(registration) = self.registration.take() {
            registration.release();
        }
        let Some(child) = child else { return };
        child.kill();
        tracing::warn!(
            endpoint = %self.endpoint,
            "Killed llama-server: its startup was abandoned before it had an owner"
        );
    }
}
