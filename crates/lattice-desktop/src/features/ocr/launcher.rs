//! Starting the bundled `llama-server` as the OCR server.
//!
//! This is deliberately not the chat sidecar manager. The chat server is
//! resident for hours, shared between roles and sized for long contexts; it
//! may load its own projector and draft beside it. The OCR server serves a
//! different model with its own small window, and is a two-gigabyte process
//! wanted for a minute at a time: spawn, wait for `/health`, kill. What it shares with the chat sidecar is the binary and the
//! safety rules: loopback only, a per-process bearer key passed in the
//! environment, no web UI.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tracing::warn;

use super::model::OcrModel;
use super::server::{RunningServer, ServerLauncher, ServerProcess};
use crate::infrastructure::security::auth::new_api_token;
use lattice_core::application::ports::OcrError;
use lattice_core::shared::error::WithCauses;
use lattice_core::shared::process::BoundCommand;

/// Context per request: the page image costs about 1,250 tokens at the
/// projector's default pixel cap, and a dense page reads back in about 900.
/// The one slot gets all of it.
pub(crate) const OCR_CONTEXT_TOKENS: u32 = 4096;

/// A cold start reads 1.8 GB of weights; a warm one takes under a second.
const READY_TIMEOUT: Duration = Duration::from_secs(120);
const HEALTH_POLL: Duration = Duration::from_millis(250);
const HEALTH_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Spawns `llama-server` with the OCR model and its projector.
pub struct LlamaServerLauncher {
    /// Builds to try in order; later ones run without GPU offload.
    binaries: Vec<PathBuf>,
    /// A fixed port, for the live smoke check. `None` picks a free one.
    port: Option<u16>,
}

impl LlamaServerLauncher {
    /// One explicit binary.
    pub fn with_binary(binary: PathBuf) -> Self {
        Self::with_binaries(vec![binary])
    }

    /// Builds to try in order: the first with GPU offload, the rest without.
    pub fn with_binaries(binaries: Vec<PathBuf>) -> Self {
        Self {
            binaries,
            port: None,
        }
    }

    pub fn on_port(mut self, port: u16) -> Self {
        self.port = Some(port);
        self
    }

    async fn start(
        &self,
        binary: &Path,
        model: &OcrModel,
        gpu_layers: u32,
    ) -> Result<RunningServer, String> {
        let port = match self.port {
            Some(port) => port,
            None => free_port().map_err(|error| format!("no free port: {error}"))?,
        };
        let api_key = new_api_token();
        let log_file = create_ocr_log_file()
            .map_err(|error| format!("cannot create OCR server log file: {error}"))?;
        let (log, log_path) = log_file.into_parts();
        let child = match BoundCommand::new(binary)
            .args(server_args(model, port, gpu_layers))
            // The key goes in the environment, not argv: argv is readable by
            // every process on the machine.
            .env("LLAMA_API_KEY", &api_key)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            // A file rather than a pipe: llama-server logs every request, and
            // an undrained pipe would eventually block it mid-page.
            .stderr(Stdio::from(log))
            .spawn()
            .await
        {
            Ok(child) => child,
            Err(error) => {
                drop(log_path);
                return Err(format!("could not start {}: {error}", binary.display()));
            }
        };
        let mut pending = ChildProcess::new(child, log_path);
        let endpoint = format!("http://127.0.0.1:{port}");
        let ready = match pending.child.as_mut() {
            Some(child) => wait_ready(child, &endpoint, &api_key).await,
            None => Err("llama-server process handle missing".to_string()),
        };
        match ready {
            Ok(()) => Ok(RunningServer::new(endpoint, api_key, Box::new(pending))),
            Err(reason) => {
                let tail = pending.log_path().map(log_tail).unwrap_or_default();
                let message = format!("{reason}{tail}");
                pending.kill_and_wait().await;
                Err(message)
            }
        }
    }
}

#[async_trait]
impl ServerLauncher for LlamaServerLauncher {
    async fn launch(&self, model: &OcrModel) -> Result<RunningServer, OcrError> {
        let mut failures = Vec::new();
        for (index, binary) in self.binaries.iter().enumerate() {
            // repository-barrier-allow: the bundled executable is the resource; the CPU build exists on some platforms only.
            if !binary.is_file() {
                continue;
            }
            // The CPU-only build exists for machines where the accelerated
            // one cannot start; offload makes no sense there.
            let gpu_layers = if index == 0 { 99 } else { 0 };
            // A port taken between choosing it and the server binding it is
            // the one failure worth an immediate retry.
            for _ in 0..2 {
                match self.start(binary, model, gpu_layers).await {
                    Ok(server) => return Ok(server),
                    Err(reason) => {
                        warn!(binary = %binary.display(), %reason, "OCR server did not start");
                        let port_race = self.port.is_none() && reason.contains("bind");
                        failures.push(reason);
                        if !port_race {
                            break;
                        }
                    }
                }
            }
        }
        Err(OcrError::Unavailable {
            reason: if failures.is_empty() {
                "the bundled llama-server was not found".into()
            } else {
                failures.join("; ")
            },
        })
    }
}

/// The OCR server's command line.
pub(crate) fn server_args(model: &OcrModel, port: u16, gpu_layers: u32) -> Vec<String> {
    vec![
        "-m".into(),
        model.weights.to_string_lossy().into_owned(),
        "--mmproj".into(),
        model.projector.to_string_lossy().into_owned(),
        "--host".into(),
        "127.0.0.1".into(),
        "--port".into(),
        port.to_string(),
        "--ctx-size".into(),
        OCR_CONTEXT_TOKENS.to_string(),
        // One page at a time; see `OcrServer`.
        "-np".into(),
        "1".into(),
        "-ngl".into(),
        gpu_layers.to_string(),
        // The model card runs at temperature 0; requests say so too.
        "--temp".into(),
        "0".into(),
        // Every page is a new image, so the prompt cache only costs memory
        // (its default ceiling is 8 GB).
        "--cache-ram".into(),
        "0".into(),
        "--no-webui".into(),
    ]
}

/// Poll `/health` until it answers 200, the process exits, or time runs out.
async fn wait_ready(
    child: &mut tokio::process::Child,
    endpoint: &str,
    api_key: &str,
) -> Result<(), String> {
    let http = lattice_core::shared::http::loopback_client_builder()
        .timeout(HEALTH_PROBE_TIMEOUT)
        .build()
        .map_err(|error| format!("no HTTP client: {}", WithCauses(&error)))?;
    let deadline = Instant::now() + READY_TIMEOUT;
    loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            return Err(format!("llama-server exited during startup ({status})"));
        }
        let health = http
            .get(format!("{endpoint}/health"))
            .bearer_auth(api_key)
            .send()
            .await;
        if health.is_ok_and(|response| response.status().is_success()) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "llama-server was not ready after {} s",
                READY_TIMEOUT.as_secs()
            ));
        }
        tokio::time::sleep(HEALTH_POLL).await;
    }
}

/// The last lines of the server log, for an error message.
fn log_tail(path: &Path) -> String {
    let Ok(text) = std::fs::read_to_string(path) else {
        return String::new();
    };
    let lines: Vec<&str> = text.lines().rev().take(6).collect();
    if lines.is_empty() {
        return String::new();
    }
    let tail: Vec<&str> = lines.into_iter().rev().collect();
    format!(": {}", tail.join(" | "))
}

fn free_port() -> std::io::Result<u16> {
    Ok(std::net::TcpListener::bind(("127.0.0.1", 0))?
        .local_addr()?
        .port())
}

/// Create an unpredictable, owner-only (`0o600` on Unix, `O_EXCL`) log file
/// for one `llama-server` run.
fn create_ocr_log_file() -> std::io::Result<tempfile::NamedTempFile> {
    tempfile::Builder::new()
        .prefix("lattice-ocr-server-")
        .suffix(".log")
        .tempfile()
}

/// A spawned `llama-server` and its stderr log file. Killing or dropping it
/// terminates the child and deletes the temporary log file.
struct ChildProcess {
    child: Option<tokio::process::Child>,
    log_path: Option<tempfile::TempPath>,
}

impl ChildProcess {
    fn new(child: tokio::process::Child, log_path: tempfile::TempPath) -> Self {
        Self {
            child: Some(child),
            log_path: Some(log_path),
        }
    }

    fn log_path(&self) -> Option<&Path> {
        self.log_path.as_deref()
    }

    pub async fn kill_and_wait(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
        if let Some(log_path) = self.log_path.take() {
            let _ = tokio::task::spawn_blocking(move || drop(log_path)).await;
        }
    }

    /// Non-blocking synchronous kill fallback for `ServerProcess::kill` and
    /// `Drop`. Never blocks a Tokio worker thread with `std::thread::sleep`:
    /// after `start_kill()` + non-blocking `try_wait()`, dropping the
    /// `tokio::process::Child` hands any not-yet-exited child to Tokio's
    /// built-in orphan reaper (async callers use [`Self::kill_and_wait`]).
    fn terminate_and_cleanup(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
            let _ = child.try_wait();
            drop(child);
        }
        self.log_path = None;
    }
}

#[async_trait]
impl ServerProcess for ChildProcess {
    fn has_exited(&mut self) -> bool {
        let Some(child) = self.child.as_mut() else {
            return true;
        };
        match child.try_wait() {
            Ok(None) => false,
            Ok(Some(_)) | Err(_) => {
                self.child = None;
                self.log_path = None;
                true
            }
        }
    }

    fn kill(&mut self) {
        self.terminate_and_cleanup();
    }

    async fn kill_and_wait(&mut self) {
        ChildProcess::kill_and_wait(self).await;
    }
}

impl Drop for ChildProcess {
    fn drop(&mut self) {
        self.terminate_and_cleanup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_is_loopback_only_single_slot_and_loads_the_projector() {
        let model = OcrModel::in_dir("ocr", Path::new("/m"), "OCR:");
        let args = server_args(&model, 8096, 99).join(" ");
        // The paths come from `Path::join`, so they carry the platform separator.
        let weights = model.weights.to_string_lossy();
        let projector = model.projector.to_string_lossy();

        assert!(args.contains(&format!("-m {weights} --mmproj {projector}")));
        assert!(args.contains("--host 127.0.0.1 --port 8096"));
        assert!(args.contains("-np 1"));
        assert!(args.contains("--cache-ram 0"));
        assert!(args.contains("--no-webui"));
        assert!(!args.contains("--api-key"), "the key must not be in argv");
    }

    #[tokio::test]
    async fn a_missing_binary_is_reported_as_unavailable() {
        let launcher = LlamaServerLauncher::with_binary(PathBuf::from("/nonexistent/llama-server"));
        let model = OcrModel::in_dir("ocr", Path::new("/m"), "OCR:");

        let error = launcher.launch(&model).await.err().expect("no server");

        match error {
            OcrError::Unavailable { reason } => assert!(reason.contains("not found"), "{reason}"),
            other => panic!("expected Unavailable, got {other:?}"),
        }
    }

    #[test]
    fn ocr_log_file_is_private_unpredictable_and_cleaned_on_drop() {
        let first = create_ocr_log_file().unwrap();
        let second = create_ocr_log_file().unwrap();
        let first_path = first.path().to_path_buf();
        let second_path = second.path().to_path_buf();
        assert_ne!(
            first_path, second_path,
            "each server start must get a distinct unpredictable log file"
        );
        let name = first_path.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("lattice-ocr-server-"));
        assert!(name.ends_with(".log"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&first_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "OCR server log must be owner-only (0o600)");
        }

        drop(first);
        drop(second);
        assert!(!first_path.exists());
        assert!(!second_path.exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn child_process_kill_terminates_child_and_removes_log_file() {
        let log_file = create_ocr_log_file().unwrap();
        let (_file, temp_path) = log_file.into_parts();
        let log_path = temp_path.to_path_buf();
        std::fs::write(&log_path, b"startup log").unwrap();
        let child = BoundCommand::new("sleep")
            .arg("60")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .await
            .unwrap();
        let mut process = ChildProcess::new(child, temp_path);
        assert!(!process.has_exited());
        process.kill();
        assert!(process.has_exited());
        assert!(!log_path.exists(), "temp log file must be removed on kill");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn child_process_kill_and_wait_reaps_async_and_removes_log_file() {
        let log_file = create_ocr_log_file().unwrap();
        let (_file, temp_path) = log_file.into_parts();
        let log_path = temp_path.to_path_buf();
        std::fs::write(&log_path, b"startup log").unwrap();
        let child = BoundCommand::new("sleep")
            .arg("60")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .await
            .unwrap();
        let mut process = ChildProcess::new(child, temp_path);
        assert!(!process.has_exited());
        process.kill_and_wait().await;
        assert!(process.has_exited());
        assert!(
            !log_path.exists(),
            "temp log file must be removed on kill_and_wait"
        );
    }
}
