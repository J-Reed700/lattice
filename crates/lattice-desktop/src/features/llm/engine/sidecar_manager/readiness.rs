use super::config::beside_gpu_threads;
use super::*;
use lattice_core::domain::models::fit::CHAT_CTX_CHECKPOINTS;
use lattice_core::shared::error::WithCauses;

/// Ports handed out and not yet released: binding `127.0.0.1:0` gives the
/// port back at once, so two racing spawns could be handed the same number.
/// The app's [`SidecarRegistry`] holds the set every spawn reserves from.
#[derive(Default)]
pub(super) struct ReservedPorts {
    pub(super) taken: SyncMutex<BTreeSet<u16>>,
}

/// A port claimed for one sidecar, released when the reservation drops.
/// Held by the handle, so a live server's port is never handed out again.
pub(super) struct PortReservation {
    pub(super) port: u16,
    ports: Arc<ReservedPorts>,
}

impl PortReservation {
    pub(super) fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for PortReservation {
    fn drop(&mut self) {
        self.ports.taken.lock().remove(&self.port);
    }
}

/// Reserve an ephemeral loopback port: bind `127.0.0.1:0`, read the number
/// back, drop the listener, and claim the number in `ports`. llama-server
/// still owns the real bind, so losing that race remains possible — it is
/// classified [`AttemptFailure::Retry`] and retried with a fresh port.
pub(super) fn reserve_free_port(ports: &Arc<ReservedPorts>) -> std::io::Result<PortReservation> {
    const ATTEMPTS: usize = 32;
    for _ in 0..ATTEMPTS {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        drop(listener);
        if ports.taken.lock().insert(port) {
            return Ok(PortReservation {
                port,
                ports: Arc::clone(ports),
            });
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AddrInUse,
        format!("no unreserved loopback port after {ATTEMPTS} attempts"),
    ))
}

/// Tokens between two checkpoints. A hybrid model cannot trim its recurrent
/// state, so a changed prompt rolls back to the last checkpoint before the
/// difference; pure-attention models never consult these checkpoints.
const CHECKPOINT_MIN_STEP: u32 = 1024;

pub(crate) fn build_server_args(config: &SidecarConfig, port: u16) -> Vec<String> {
    if let Some(serving) = &config.pooling {
        return pooling_server_args(config, serving, port);
    }
    let checkpoint_min_step = (config.context_size / CHAT_CTX_CHECKPOINTS).max(CHECKPOINT_MIN_STEP);
    let mut args = vec![
        "-m".to_string(),
        config.model_path.to_string_lossy().to_string(),
        "--port".to_string(),
        port.to_string(),
        "--host".to_string(),
        "127.0.0.1".to_string(), // explicit — never bind public iface
        // Binding loopback keeps the port off the network but not away from
        // other software on the machine: any local process, and any page the
        // user has open, can reach 127.0.0.1. The key makes the port ours
        // (passed as `LLAMA_API_KEY`, never argv — see `SpawnedChild::spawn`),
        // and dropping the bundled web UI removes a whole HTML surface we
        // neither ship on purpose nor audit.
        "--no-webui".to_string(),
        "-ngl".to_string(),
        config.n_gpu_layers.to_string(),
        "--ctx-size".to_string(),
        config.context_size.to_string(),
        // The GGUF's own Jinja chat template is what knows the model's native
        // tool-call format; without it llama-server cannot render `tools` or
        // parse `tool_calls` back out, and the tool loop gets plain text.
        "--jinja".to_string(),
        "--ctx-checkpoints".to_string(),
        CHAT_CTX_CHECKPOINTS.to_string(),
        "--checkpoint-min-step".to_string(),
        checkpoint_min_step.to_string(),
        "--cache-reuse".to_string(),
        "256".to_string(),
    ];
    if config.n_gpu_layers == 0 {
        // Match pooling servers: disable GPU devices completely on CPU fallback
        // so llama-server does not allocate Vulkan/GPU scratch buffers.
        args.extend(["--device".to_string(), "none".to_string()]);
    }
    if let Some(n_max) = config.mtp_draft() {
        // MTP drafting supports one slot only, so the server gives up its
        // parallel slots for it; the scheduler sizes itself from `/props`.
        args.extend([
            "-np".to_string(),
            "1".to_string(),
            "--spec-type".to_string(),
            "draft-mtp".to_string(),
            "--spec-draft-n-max".to_string(),
            n_max.to_string(),
        ]);
    } else if let Some(slots) = config.parallel_slots.filter(|&s| s > 0) {
        args.extend(["-np".to_string(), slots.to_string()]);
        if slots > 1 {
            // llama-server enables unified KV automatically only for `-np -1`;
            // an explicit `-np N` splits `--ctx-size` per slot unless `-kvu` is set.
            args.push("-kvu".to_string());
        }
    }
    if let Some(seed) = config.seed {
        args.extend(["-s".to_string(), seed.to_string()]);
    }
    if config.kv_cache_quantization {
        // V-cache quantization relies on Flash Attention; `-fa auto` is already
        // llama-server's default and is named explicitly here (matching pooling
        // servers) so the requirement stays self-documenting.
        args.extend([
            "-fa".to_string(),
            "auto".to_string(),
            "-ctk".to_string(),
            "q8_0".to_string(),
            "-ctv".to_string(),
            "q8_0".to_string(),
        ]);
    }
    // Beside MTP drafting, not instead of it: the pinned server drafts and
    // sees at once (upstream enabled it in #19493, closing #19712). A build
    // that refuses is reported by `refused_combination`, never worked around.
    if let Some(projector) = &config.projector_path {
        args.extend([
            "--mmproj".to_string(),
            projector.to_string_lossy().to_string(),
        ]);
    }
    args
}

/// An embedding or reranking server's flags, and nothing else: no chat
/// template, prompt cache, speculative decoding, projector or quantized cache.
/// The GGUF names its pooling, so `--pooling` is not passed, and
/// `--embd-normalize` stays at its default (Euclidean), which is the L2
/// normalisation stored vectors have. `-fa auto` is the build's default, named
/// so a change upstream shows here. A server with no layers offloaded uses no
/// device at all (`--device none`), so not even its scratch takes GPU memory a
/// chat model may need.
fn pooling_server_args(config: &SidecarConfig, serving: &PoolingServing, port: u16) -> Vec<String> {
    let mut args = vec![
        "-m".to_string(),
        config.model_path.to_string_lossy().to_string(),
        match serving.task {
            PoolingTask::Embedding => "--embedding",
            PoolingTask::Reranking => "--reranking",
        }
        .to_string(),
        "-c".to_string(),
        config.context_size.to_string(),
    ];
    if let Some(slots) = config.parallel_slots.filter(|&s| s > 0) {
        args.extend(["-np".to_string(), slots.to_string()]);
    }
    args.extend([
        "-b".to_string(),
        serving.ubatch.to_string(),
        "-ub".to_string(),
        serving.ubatch.to_string(),
        "-ngl".to_string(),
        config.n_gpu_layers.to_string(),
    ]);
    let device = match &serving.device {
        _ if config.n_gpu_layers == 0 => Some("none"),
        PoolingDevice::Spare(device) => Some(device.as_str()),
        PoolingDevice::Offload | PoolingDevice::Cpu => None,
    };
    if let Some(device) = device {
        args.extend(["--device".to_string(), device.to_string()]);
    }
    if serving.device == PoolingDevice::Cpu {
        let threads = beside_gpu_threads().to_string();
        args.extend([
            "-t".to_string(),
            threads.clone(),
            "-tb".to_string(),
            threads,
        ]);
    }
    args.extend([
        "-fa".to_string(),
        "auto".to_string(),
        "--host".to_string(),
        "127.0.0.1".to_string(),
        "--port".to_string(),
        port.to_string(),
        "--no-webui".to_string(),
    ]);
    args
}

/// The line an older llama-server prints when asked to draft and see at once.
const DRAFT_AND_SEE_REFUSAL: &str = "speculative decoding is not supported with multimodal";

/// A start the server refused because it cannot run two options together,
/// told as the settings to change rather than retried: every fallback
/// attempt asks for the same two options and is refused the same way.
/// Nothing is switched off for the user.
pub(super) fn refused_combination(output: &[String]) -> Option<AttemptError> {
    output
        .iter()
        .any(|line| line.to_lowercase().contains(DRAFT_AND_SEE_REFUSAL))
        .then(|| AttemptError {
            kind: AttemptFailure::Refused,
            message: "This llama-server cannot draft and see at once. Turn off either Vision \
                      or Speculative decoding for this model in Settings → Models & AI → Models & Roles."
                .to_string(),
        })
}

/// Spawns the long-lived event-drain task for a sidecar. It reads every
/// `ServerEvent` for the sidecar's life (the event channel is bounded, so an
/// unread receiver would stop the output), logs each line
/// under `target = "llama_server"`, keeps the startup `tail`, clears the child
/// slot on `Terminated` (an error if it was still occupied, a stop if not),
/// and fires the returned oneshot once: `Ok(())` at the readiness needle, or
/// how the sidecar ended before it.
pub(super) fn spawn_event_drain(
    background: &lattice_core::shared::runtime::background::BackgroundTasks,
    rx: Receiver<ServerEvent>,
    endpoint: String,
    child_arc: Arc<SyncMutex<Option<ServerProcess>>>,
    tail: Arc<SyncMutex<OutputTail>>,
    signals: Arc<StartupSignals>,
) -> tokio::sync::oneshot::Receiver<Result<(), StartupEnd>> {
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();

    let _ = background.spawn(async move {
        let mut rx = rx;
        let mut ready_tx = Some(ready_tx);

        // Fires the readiness oneshot exactly once. After readiness is
        // signaled we keep draining; the caller has moved on and ignores
        // further outcomes from this task.
        let signal_ready =
            |ready_tx: &mut Option<tokio::sync::oneshot::Sender<Result<(), StartupEnd>>>,
             result: Result<(), StartupEnd>| {
                if let Some(tx) = ready_tx.take() {
                    let _ = tx.send(result);
                }
            };

        while let Some(event) = rx.recv().await {
            let readiness_pending = ready_tx.is_some();
            // Both streams get the same treatment. The pinned build prints
            // everything, readiness line included, on stderr and nothing on
            // stdout — but that is an upstream choice, not a contract.
            let on_line = |trimmed: &str, prefix: &str| {
                if trimmed.is_empty() {
                    return false;
                }
                tracing::debug!(target: "llama_server", "{prefix}{trimmed}");
                if readiness_pending {
                    tail.lock().push(trimmed);
                    signals.observe(trimmed);
                    return trimmed.contains(READY_NEEDLE);
                }
                false
            };
            match event {
                ServerEvent::Stderr(line_bytes) => {
                    let line = String::from_utf8_lossy(&line_bytes);
                    if on_line(line.trim_end(), "") {
                        tracing::info!("llama-server sidecar ready on {endpoint}");
                        signal_ready(&mut ready_tx, Ok(()));
                    }
                }
                ServerEvent::Stdout(line_bytes) => {
                    let line = String::from_utf8_lossy(&line_bytes);
                    if on_line(line.trim_end(), "stdout: ") {
                        tracing::info!("llama-server sidecar ready on {endpoint}");
                        signal_ready(&mut ready_tx, Ok(()));
                    }
                }
                ServerEvent::Error(err) => {
                    if readiness_pending {
                        signal_ready(&mut ready_tx, Err(StartupEnd::EventError(err)));
                    } else {
                        // Mid-flight error post-readiness. Log it; the
                        // request layer will surface its own HTTP error
                        // when the next call fails.
                        tracing::error!(
                            target: "llama_server",
                            endpoint = %endpoint,
                            "llama-server sidecar emitted error event: {err}"
                        );
                    }
                }
                ServerEvent::Terminated(payload) => {
                    let died_on_its_own = child_arc.lock().take().is_some();
                    if readiness_pending {
                        signal_ready(
                            &mut ready_tx,
                            Err(StartupEnd::Exited {
                                code: payload.code,
                                signal: payload.signal,
                            }),
                        );
                    } else if died_on_its_own {
                        tracing::error!(
                            target: "llama_server",
                            endpoint = %endpoint,
                            code = ?payload.code,
                            signal = ?payload.signal,
                            "llama-server sidecar terminated unexpectedly"
                        );
                    } else {
                        tracing::debug!(
                            target: "llama_server",
                            endpoint = %endpoint,
                            code = ?payload.code,
                            signal = ?payload.signal,
                            "llama-server sidecar exited after a stop"
                        );
                    }
                    // The slot is empty now, so kill_all skips a dead PID and
                    // `is_running` reads false.
                    // Channel will close after this; loop exits.
                }
            }
        }

        // Receiver closed without us seeing Terminated — the spawn
        // side task ended without emitting a final event. Treat that
        // as a silent crash if we were still waiting on readiness.
        signal_ready(&mut ready_tx, Err(StartupEnd::StreamClosed));

        tracing::debug!(
            target: "llama_server",
            endpoint = %endpoint,
            "Drain task exiting (channel closed)"
        );
    });

    ready_rx
}

/// One `GET /health` answer. llama-server answers 503 while it is still
/// reading weights and 200 once it can serve, which makes it the only
/// readiness signal that cannot be invalidated by a log reformat upstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HealthProbe {
    Ready,
    /// Answered, but not ready yet — progress all the same.
    Loading,
    /// Nothing listening yet, or the probe timed out.
    Unreachable,
}

pub(super) async fn probe_health(
    http: &reqwest::Client,
    endpoint: &str,
    api_token: &str,
) -> HealthProbe {
    // Current llama.cpp exempts `/health` from the API-key check, but an
    // unauthenticated probe would turn any future tightening of that list into a
    // model load that never finishes starting.
    let request = http
        .get(format!("{endpoint}/health"))
        .bearer_auth(api_token)
        .send();
    match timeout(HEALTH_PROBE_TIMEOUT, request).await {
        Ok(Ok(response)) if response.status().is_success() => HealthProbe::Ready,
        Ok(Ok(_)) => HealthProbe::Loading,
        _ => HealthProbe::Unreachable,
    }
}

/// Waits until the sidecar can serve: `/health` answering 200 (triggered
/// immediately when the listening log line appears, or on the poll cadence).
/// Silence is bounded, not duration: the idle bound resets on every output
/// line and every 503, an absolute cap bounds one attempt, and `deadline`
/// bounds the whole start across fallbacks.
pub(super) async fn await_ready(
    ready_rx: tokio::sync::oneshot::Receiver<Result<(), StartupEnd>>,
    endpoint: &str,
    api_token: &str,
    signals: &StartupSignals,
    deadline: Instant,
) -> Result<(), StartupEnd> {
    let mut ready_rx = Some(ready_rx);
    // Without a client we still have the log line and the exit signal; a
    // failure to build one must not become a panic on a model load.
    let http = match lattice_core::shared::http::loopback_client_builder().build() {
        Ok(client) => Some(client),
        Err(err) => {
            tracing::warn!(
                endpoint = %endpoint,
                error = %WithCauses(&err),
                "No HTTP client for readiness polling; falling back to the log line alone"
            );
            None
        }
    };

    let cap = Instant::now() + READINESS_ATTEMPT_CAP;
    let mut idle_deadline = Instant::now() + READINESS_IDLE_TIMEOUT;
    let mut seen_lines = signals.line_count();

    loop {
        tokio::select! {
            outcome = async {
                match ready_rx.as_mut() {
                    Some(rx) => rx.await,
                    None => std::future::pending().await,
                }
            } => {
                ready_rx = None;
                match outcome {
                    Ok(Ok(())) => {
                        // The process printed `"listening on"`, which can appear
                        // before weights finish loading (`/health` still returns
                        // 503). Fall through to probe `/health` immediately and
                        // only accept the log line alone if no HTTP client could
                        // be built.
                        idle_deadline = Instant::now() + READINESS_IDLE_TIMEOUT;
                        if http.is_none() {
                            return Ok(());
                        }
                    }
                    Ok(Err(end)) => return Err(end),
                    // Sender dropped without sending — drain task panicked
                    // or exited unexpectedly.
                    Err(_) => return Err(StartupEnd::MonitorGone),
                }
            }
            _ = tokio::time::sleep(HEALTH_POLL_INTERVAL) => {}
        }

        if let Some(http) = http.as_ref() {
            match probe_health(http, endpoint, api_token).await {
                HealthProbe::Ready => {
                    tracing::info!("llama-server sidecar answered /health on {endpoint}");
                    return Ok(());
                }
                HealthProbe::Loading => idle_deadline = Instant::now() + READINESS_IDLE_TIMEOUT,
                HealthProbe::Unreachable => {}
            }
        }

        let lines = signals.line_count();
        if lines != seen_lines {
            seen_lines = lines;
            idle_deadline = Instant::now() + READINESS_IDLE_TIMEOUT;
        }

        let now = Instant::now();
        if now >= deadline {
            return Err(StartupEnd::TimedOut(TimeoutKind::Budget(
                STARTUP_TOTAL_BUDGET.as_secs(),
            )));
        }
        if now >= cap {
            return Err(StartupEnd::TimedOut(TimeoutKind::Cap(
                READINESS_ATTEMPT_CAP.as_secs(),
            )));
        }
        if now >= idle_deadline {
            return Err(StartupEnd::TimedOut(TimeoutKind::Silence(
                READINESS_IDLE_TIMEOUT.as_secs(),
            )));
        }
    }
}

#[cfg(test)]
mod checkpoint_step_tests {
    use super::*;

    fn checkpoint_min_step(context_size: u32) -> Option<String> {
        let mut cfg = SidecarConfig::for_model(PathBuf::from("/models/qwen.gguf"));
        cfg.context_size = context_size;
        let args = build_server_args(&cfg, 12345);
        args.iter()
            .position(|arg| arg == "--checkpoint-min-step")
            .and_then(|idx| args.get(idx + 1))
            .cloned()
    }

    #[test]
    fn checkpoint_min_step_scales_with_context_size_above_floor() {
        assert_eq!(checkpoint_min_step(0).as_deref(), Some("1024"));
        assert_eq!(checkpoint_min_step(8_192).as_deref(), Some("1024"));
        assert_eq!(checkpoint_min_step(32_768).as_deref(), Some("4096"));
        assert_eq!(checkpoint_min_step(131_072).as_deref(), Some("16384"));
        assert_eq!(checkpoint_min_step(262_144).as_deref(), Some("32768"));
    }
}
