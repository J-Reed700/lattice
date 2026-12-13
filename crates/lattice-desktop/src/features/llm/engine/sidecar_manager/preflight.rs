use super::*;

pub(super) fn append_probe_line(target: &mut Vec<u8>, bytes: &[u8], total: &mut usize) -> bool {
    let Some(next_total) = total.checked_add(bytes.len().saturating_add(1)) else {
        return false;
    };
    if next_total > PROBE_OUTPUT_MAX_BYTES {
        return false;
    }
    target.extend_from_slice(bytes);
    target.push(b'\n');
    *total = next_total;
    true
}

/// Result of running `<binary> --version`.
#[derive(Debug, Clone)]
pub(super) enum PreflightOutcome {
    Runs {
        version: String,
    },
    /// The binary cannot run; `message` is the user-facing error.
    Unusable {
        message: String,
        reason: UnusableReason,
        /// Whether the verdict may be cached — see [`UnusableEvidence`].
        conclusive: bool,
    },
    /// It started but the check proved nothing (hung, or exited non-zero
    /// without a loader signature). The real spawn gets to decide.
    Inconclusive {
        detail: String,
    },
}

impl PreflightOutcome {
    /// Everything is cached for the TTL except an inconclusive `Unusable`.
    /// Caching that one forever is what turned a single signal — a macOS
    /// jetsam kill, an AV hook — into "reinstall Lattice" for every local
    /// model load until the app was restarted, with no retry path.
    pub(super) fn cacheable(&self) -> bool {
        !matches!(
            self,
            Self::Unusable {
                conclusive: false,
                ..
            }
        )
    }
}

/// Preflight verdicts, per build, with a TTL and explicit invalidation.
pub(super) struct PreflightCache {
    pub(super) entries: SyncMutex<Vec<(SidecarBinary, Instant, PreflightOutcome)>>,
    /// Serializes the `--version` runs so two concurrent model loads (chat and
    /// utility prewarm start together) share one.
    pub(super) running: tokio::sync::Mutex<()>,
}

impl PreflightCache {
    pub(super) fn new() -> Self {
        Self {
            entries: SyncMutex::new(Vec::new()),
            running: tokio::sync::Mutex::new(()),
        }
    }

    pub(super) fn get(&self, binary: SidecarBinary) -> Option<PreflightOutcome> {
        self.entries
            .lock()
            .iter()
            .find(|(cached, at, _)| *cached == binary && at.elapsed() < PREFLIGHT_CACHE_TTL)
            .map(|(_, _, outcome)| outcome.clone())
    }

    pub(super) fn put(&self, binary: SidecarBinary, outcome: &PreflightOutcome) {
        let mut entries = self.entries.lock();
        entries.retain(|(cached, at, _)| *cached != binary && at.elapsed() < PREFLIGHT_CACHE_TTL);
        entries.push((binary, Instant::now(), outcome.clone()));
    }

    /// Drop what we know about `binary`, so the next load decides afresh.
    pub(super) fn forget(&self, binary: SidecarBinary) {
        self.entries
            .lock()
            .retain(|(cached, _, _)| *cached != binary);
    }

    /// Clear every cached preflight verdict so diagnostics recovery can
    /// re-probe bundled binaries immediately without restarting Lattice.
    pub(super) fn clear(&self) {
        self.entries.lock().clear();
    }
}

/// Public snapshot of a sidecar binary inspection for diagnostics / Doctor.
#[derive(Debug, Clone)]
pub struct SidecarProbeStatus {
    pub binary_name: String,
    pub resolved_path: PathBuf,
    pub exists: bool,
    pub executable: bool,
    pub version: Option<String>,
    pub usable: bool,
    pub summary: String,
    pub actionable_fix: Option<String>,
}

/// Inspect `binary` on disk and, when `app` is available, run or read its
/// `--version` preflight. Never claims a model is missing when the binary
/// itself is absent or unexecutable.
pub async fn probe_sidecar_binary(
    app: Option<&AppHandle>,
    binary: SidecarBinary,
    force_fresh: bool,
) -> SidecarProbeStatus {
    let resolved_path = resolved_sidecar_path(binary);
    let exists = resolved_path.is_file();
    let executable = is_executable_file(&resolved_path);
    let binary_name = binary.label().to_string();

    if !exists {
        let fix = if cfg!(debug_assertions) {
            format!(
                "Bundled {} was not found at {}. Run `crates/lattice-desktop/scripts/fetch-llama-binaries.sh` or rebuild the desktop app, then click Reconnect & Reload.",
                binary_name,
                resolved_path.display()
            )
        } else {
            format!(
                "Bundled {} was not found at {}. Reinstall Lattice to restore the local inference engine.",
                binary_name,
                resolved_path.display()
            )
        };
        return SidecarProbeStatus {
            binary_name,
            resolved_path,
            exists: false,
            executable: false,
            version: None,
            usable: false,
            summary: "Bundled llama-server sidecar binary is missing".to_string(),
            actionable_fix: Some(fix),
        };
    }

    if !executable {
        return SidecarProbeStatus {
            binary_name,
            resolved_path: resolved_path.clone(),
            exists: true,
            executable: false,
            version: None,
            usable: false,
            summary: format!(
                "Found llama-server at {}, but it is not marked executable",
                resolved_path.display()
            ),
            actionable_fix: Some(format!(
                "Restore execute permissions (`chmod +x \"{}\"`), or reinstall Lattice, then click Reconnect & Reload.",
                resolved_path.display()
            )),
        };
    }

    let Some(app) = app else {
        return SidecarProbeStatus {
            binary_name,
            resolved_path,
            exists: true,
            executable: true,
            version: None,
            usable: true,
            summary: "Bundled llama-server binary is present and executable".to_string(),
            actionable_fix: None,
        };
    };

    if force_fresh {
        if let Some(registry) = app.try_state::<SidecarRegistry>() {
            registry.preflight.forget(binary);
        }
    }

    match registered_preflight(app, binary).await {
        PreflightOutcome::Runs { version } => SidecarProbeStatus {
            binary_name,
            resolved_path,
            exists: true,
            executable: true,
            version: Some(version.clone()),
            usable: true,
            summary: format!("Ready ({version})"),
            actionable_fix: None,
        },
        PreflightOutcome::Unusable {
            message, reason, ..
        } => SidecarProbeStatus {
            binary_name,
            resolved_path,
            exists: true,
            executable: true,
            version: None,
            usable: false,
            summary: message,
            actionable_fix: Some(reason.advice().to_string()),
        },
        PreflightOutcome::Inconclusive { detail } => SidecarProbeStatus {
            binary_name,
            resolved_path,
            exists: true,
            executable: true,
            version: None,
            usable: true,
            summary: format!("Present and executable; version probe inconclusive ({detail})"),
            actionable_fix: Some(
                "Click Reconnect & Reload to retry the sidecar probe.".to_string(),
            ),
        },
    }
}

fn is_executable_file(path: &std::path::Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// The preflight for `binary`, cached in the app's [`SidecarRegistry`]. A
/// host that manages no registry has nowhere to keep the verdict, so it runs
/// the check every time; like sharing a server, the cache is an optimization.
pub(super) async fn registered_preflight(
    app: &AppHandle,
    binary: SidecarBinary,
) -> PreflightOutcome {
    match app.try_state::<SidecarRegistry>() {
        Some(registry) => preflight(app, binary, &registry.preflight).await,
        None => run_preflight(app, binary).await,
    }
}

/// The cached preflight for `binary`, running it on first use.
pub(super) async fn preflight(
    app: &AppHandle,
    binary: SidecarBinary,
    cache: &PreflightCache,
) -> PreflightOutcome {
    if let Some(outcome) = cache.get(binary) {
        return outcome;
    }
    let _running = cache.running.lock().await;
    if let Some(outcome) = cache.get(binary) {
        return outcome;
    }
    let outcome = run_preflight(app, binary).await;
    if outcome.cacheable() {
        cache.put(binary, &outcome);
    }
    outcome
}

/// Every sidecar spawn is preceded by this preflight (cached per build),
/// so process-wide spawn setup belongs here.
pub(super) async fn run_preflight(app: &AppHandle, binary: SidecarBinary) -> PreflightOutcome {
    #[cfg(windows)]
    suppress_loader_error_dialogs();

    let started = Instant::now();
    let path = resolved_sidecar_path(binary);
    let outcome = match SpawnedChild::spawn_probe(
        app,
        binary,
        vec!["--version".to_string()],
        &format!("probe://{}/version", binary.label()),
    )
    .await
    {
        Err(err) => preflight_attempt_failure(err),
        Ok((rx, child)) => collect_preflight(binary, rx, child).await,
    };
    let elapsed_ms = started.elapsed().as_millis() as u64;
    match &outcome {
        PreflightOutcome::Runs { version } => tracing::info!(
            binary = binary.label(),
            path = %path.display(),
            elapsed_ms,
            "llama-server preflight: {version}"
        ),
        // A GPU build with no GPU runtime is an ordinary machine, not an
        // incident: the CPU build takes over and the user has nothing to do.
        PreflightOutcome::Unusable {
            message,
            reason: UnusableReason::MissingGpuRuntime,
            ..
        } if SidecarBinary::CPU_BUILD_BUNDLED && binary == SidecarBinary::Primary => {
            tracing::info!(
                binary = binary.label(),
                path = %path.display(),
                elapsed_ms,
                "llama-server preflight: no GPU runtime on this machine; the CPU build will \
                 be used: {message}"
            )
        }
        PreflightOutcome::Unusable { message, .. } => tracing::error!(
            binary = binary.label(),
            path = %path.display(),
            elapsed_ms,
            "llama-server preflight: binary cannot run: {message}"
        ),
        PreflightOutcome::Inconclusive { detail } => tracing::warn!(
            binary = binary.label(),
            path = %path.display(),
            elapsed_ms,
            "llama-server preflight inconclusive; model loads will still try it: {detail}"
        ),
    }
    outcome
}

pub(super) fn preflight_attempt_failure(error: AttemptError) -> PreflightOutcome {
    match error.kind {
        AttemptFailure::BinaryUnusable(reason) => PreflightOutcome::Unusable {
            message: error.message,
            reason,
            conclusive: true,
        },
        _ => PreflightOutcome::Inconclusive {
            detail: error.message,
        },
    }
}

/// Without this, a sidecar with a missing DLL (the Vulkan build without
/// `vulkan-1.dll`) makes Windows show a modal "System Error" box and holds
/// the child until someone dismisses it, so startup hangs instead of
/// failing. Children inherit the error mode; with `SEM_FAILCRITICALERRORS`
/// the loader exits at once with 0xC0000135, which is classified as an
/// unusable binary. For Lattice itself it only suppresses the same class
/// of critical-error boxes (e.g. "no disk in drive"), which then fail as
/// ordinary I/O errors.
#[cfg(windows)]
pub(super) fn suppress_loader_error_dialogs() {
    // global-state: the error mode is a property of this process, so it is
    // set once for the process.
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        const SEM_FAILCRITICALERRORS: u32 = 0x0001;
        // The `windows` crate exposes these behind a feature Lattice does
        // not enable; both are plain kernel32 exports.
        #[link(name = "kernel32")]
        extern "system" {
            fn GetErrorMode() -> u32;
            fn SetErrorMode(mode: u32) -> u32;
        }
        // SAFETY: both calls only read and set this process's error-mode
        // flags; no pointers cross the boundary.
        #[allow(unsafe_code)]
        unsafe {
            SetErrorMode(GetErrorMode() | SEM_FAILCRITICALERRORS);
        }
    });
}

pub(super) async fn collect_preflight(
    binary: SidecarBinary,
    mut rx: Receiver<ServerEvent>,
    child: SpawnedChild,
) -> PreflightOutcome {
    let mut tail = OutputTail::default();
    let mut output_bytes = 0usize;
    let mut output_exceeded = false;
    let exit = timeout(PREFLIGHT_TIMEOUT, async {
        let mut exit = (None, None);
        while let Some(event) = rx.recv().await {
            match event {
                ServerEvent::Stderr(bytes) | ServerEvent::Stdout(bytes) => {
                    let remaining = PROBE_OUTPUT_MAX_BYTES.saturating_sub(output_bytes);
                    if bytes.len() > remaining {
                        output_exceeded = true;
                        break;
                    }
                    output_bytes = output_bytes.saturating_add(bytes.len());
                    let line = String::from_utf8_lossy(&bytes);
                    let line = line.trim_end();
                    if !line.is_empty() {
                        tail.push(line);
                    }
                }
                ServerEvent::Error(err) => tail.push(&format!("(event error) {err}")),
                ServerEvent::Terminated(payload) => {
                    exit = (payload.code, payload.signal);
                    child.mark_exited();
                }
            }
        }
        exit
    })
    .await;

    if output_exceeded {
        return PreflightOutcome::Inconclusive {
            detail: format!("`--version` output exceeded {PROBE_OUTPUT_MAX_BYTES} bytes"),
        };
    }
    let Ok((code, signal)) = exit else {
        return PreflightOutcome::Inconclusive {
            detail: format!(
                "`--version` did not exit within {} s",
                PREFLIGHT_TIMEOUT.as_secs()
            ),
        };
    };

    let output = tail.snapshot();
    if let Some(evidence) = binary_unusable_reason(binary, code, signal, &output) {
        return PreflightOutcome::Unusable {
            message: binary_unusable_message(binary, &evidence, &output),
            reason: evidence.reason,
            conclusive: evidence.conclusive,
        };
    }
    if code == Some(0) {
        let version = output
            .iter()
            .find(|line| line.starts_with("version:"))
            .or_else(|| output.last())
            .cloned()
            .unwrap_or_else(|| "version: unknown".to_string());
        return PreflightOutcome::Runs { version };
    }
    PreflightOutcome::Inconclusive {
        detail: format!(
            "`--version` ended with {}{}",
            describe_exit(code, signal),
            render_tail(&output)
        ),
    }
}

/// Run the `--version` preflight for every bundled build in the background,
/// so the log records at startup whether local models can run at all. Never
/// blocks the caller; the result is cached for the first model load.
pub fn spawn_binary_preflight(
    app: &AppHandle,
    devices: Arc<crate::features::llm::engine::system::BackendDevices>,
    background: &lattice_core::shared::runtime::background::BackgroundTasks,
) {
    let app = app.clone();
    let cancellation = background.token();
    let _ = background.spawn(async move {
        for &binary in SidecarBinary::bundled() {
            tokio::select! {
                biased;
                _ = cancellation.cancelled() => return,
                _ = registered_preflight(&app, binary) => {}
            }
        }
        // Warm the device probe on the same startup pass. Callers that reach
        // for it without an `AppHandle` can only read the cache, and the log
        // line it emits is the record of what this machine can offload to.
        tokio::select! {
            biased;
            _ = cancellation.cancelled() => {},
            _ = devices.detect(&app) => {}
        }
    });
}
