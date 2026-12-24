//! A started llama-server and the events it produces.
//!
//! One task owns the tokio `Child`. It waits for the exit, reads both output
//! pipes, and acts on kill requests, so a kill can only ever reach this child
//! and never a pid the OS has since handed to another process. If the task is
//! dropped (runtime shutdown) the `Child` drops and `kill_on_drop` ends the
//! process.

use lattice_core::shared::process::{terminate_gracefully, BoundCommand};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, BufReader};
use tokio::sync::mpsc::{channel, Receiver, Sender};
use tokio::sync::{watch, Notify};

/// Output is read as fast as the consumer drains it; one slot keeps a stalled
/// consumer from letting the pipes buffer without bound.
const EVENT_CHANNEL_CAPACITY: usize = 1;
/// Graceful shutdown window before escalating `SIGTERM` to `SIGKILL`, so
/// `llama-server` can release GPU allocations cleanly.
pub(super) const GRACEFUL_KILL_TIMEOUT: Duration = Duration::from_secs(2);
/// OOM protection against a crashing or misbehaving child emitting newline-free
/// or binary output: emit a chunk once a single line reaches 1 MiB rather than
/// letting `Vec<u8>` grow without bound.
const MAX_LINE_BYTES: usize = 1024 * 1024;

/// How a process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::features::llm::engine) struct ExitReport {
    pub(in crate::features::llm::engine) code: Option<i32>,
    /// The signal that ended it. Always `None` on Windows.
    pub(in crate::features::llm::engine) signal: Option<i32>,
}

/// What a sidecar did. Lines include their terminator.
#[derive(Debug, Clone)]
pub(in crate::features::llm::engine) enum ServerEvent {
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    Error(String),
    /// Always the last event, sent after every output line.
    Terminated(ExitReport),
}

/// The handle to a running sidecar: a way to ask for its death and wait for
/// the OS process to finish exiting.
pub(in crate::features::llm::engine) struct ServerProcess {
    kill: Arc<Notify>,
    exited: watch::Receiver<bool>,
}

impl ServerProcess {
    /// Asks the owning task to kill the process. Does not block and is
    /// idempotent: the request is a stored permit, and the task ignores it
    /// once the process has been reaped.
    pub(in crate::features::llm::engine) fn kill(&self) {
        self.kill.notify_one();
    }

    /// Waits until the OS child process has exited and been reaped.
    pub(in crate::features::llm::engine) async fn wait_exited(&self) {
        let mut exited = self.exited.clone();
        let _ = exited.wait_for(|done| *done).await;
    }

    /// Asks the owning task to terminate the process gracefully and waits
    /// until the OS process has exited and been reaped.
    pub(in crate::features::llm::engine) async fn stop_and_wait(&self) {
        self.kill();
        self.wait_exited().await;
    }

    /// Clones the exit-completion watch receiver so a registry sweep can wait
    /// on multiple sidecars concurrently after requesting shutdown.
    pub(in crate::features::llm::engine) fn exited_receiver(&self) -> watch::Receiver<bool> {
        self.exited.clone()
    }

    #[cfg(test)]
    pub(in crate::features::llm::engine) fn detached() -> Self {
        let (tx, exited) = watch::channel(true);
        drop(tx);
        Self {
            kill: Arc::new(Notify::new()),
            exited,
        }
    }

    #[cfg(test)]
    pub(super) fn with_test_signals() -> (Self, Arc<Notify>, watch::Sender<bool>) {
        let kill = Arc::new(Notify::new());
        let (exited_tx, exited) = watch::channel(false);
        (
            Self {
                kill: Arc::clone(&kill),
                exited,
            },
            kill,
            exited_tx,
        )
    }
}

/// Starts `command` with its output piped into the returned events.
pub(super) async fn start(
    command: BoundCommand,
) -> std::io::Result<(Receiver<ServerEvent>, ServerProcess)> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .await?;
    tracing::debug!(pid = child.id(), "sidecar started");
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let kill = Arc::new(Notify::new());
    let (exited_tx, exited) = watch::channel(false);
    let (tx, rx) = channel(EVENT_CHANNEL_CAPACITY);
    let requested = Arc::clone(&kill);

    // raw-spawn: owns the child for its life; a runtime shutdown drops it, which kills it.
    tokio::spawn(async move {
        let (report, _, _) = tokio::join!(
            async {
                let report = wait_or_kill(&mut child, &requested).await;
                let _ = exited_tx.send(true);
                report
            },
            read_pipe(stdout, &tx, ServerEvent::Stdout),
            read_pipe(stderr, &tx, ServerEvent::Stderr),
        );
        let event = match report {
            Ok(report) => ServerEvent::Terminated(report),
            Err(err) => ServerEvent::Error(err.to_string()),
        };
        let _ = tx.send(event).await;
    });

    Ok((rx, ServerProcess { kill, exited }))
}

async fn wait_or_kill(
    child: &mut tokio::process::Child,
    kill: &Notify,
) -> std::io::Result<ExitReport> {
    let status = tokio::select! {
        status = child.wait() => status?,
        () = kill.notified() => {
            terminate_gracefully(child, GRACEFUL_KILL_TIMEOUT).await?
        }
    };
    Ok(ExitReport {
        code: status.code(),
        signal: signal_of(&status),
    })
}

#[cfg(unix)]
fn signal_of(status: &std::process::ExitStatus) -> Option<i32> {
    std::os::unix::process::ExitStatusExt::signal(status)
}

#[cfg(not(unix))]
fn signal_of(_status: &std::process::ExitStatus) -> Option<i32> {
    None
}

async fn read_pipe<R: AsyncRead + Unpin>(
    pipe: Option<R>,
    tx: &Sender<ServerEvent>,
    wrap: fn(Vec<u8>) -> ServerEvent,
) {
    let Some(pipe) = pipe else { return };
    let mut reader = BufReader::new(pipe);
    loop {
        let mut line = Vec::new();
        match read_line(&mut reader, &mut line).await {
            Ok(0) => break,
            Ok(_) => {
                if tx.send(wrap(line)).await.is_err() {
                    break;
                }
            }
            Err(err) => {
                let _ = tx.send(ServerEvent::Error(err.to_string())).await;
                break;
            }
        }
    }
}

/// Reads up to and including the first `\n` in the buffered data; failing
/// that, up to and including the first `\r`; failing that, up to
/// `MAX_LINE_BYTES` bytes per emitted chunk so newline-free output cannot OOM
/// the host. The log readers trim the terminator.
async fn read_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    line: &mut Vec<u8>,
) -> std::io::Result<usize> {
    let mut read = 0;
    loop {
        let remaining = MAX_LINE_BYTES.saturating_sub(line.len());
        if remaining == 0 {
            return Ok(read);
        }
        let (done, used) = {
            let available = reader.fill_buf().await?;
            let capped = available
                .get(..available.len().min(remaining))
                .unwrap_or(available);
            let end = capped
                .iter()
                .position(|byte| *byte == b'\n')
                .or_else(|| capped.iter().position(|byte| *byte == b'\r'))
                .map(|index| index + 1);
            match end {
                Some(end) => {
                    line.extend_from_slice(capped.get(..end).unwrap_or_default());
                    (true, end)
                }
                None => {
                    line.extend_from_slice(capped);
                    (line.len() >= MAX_LINE_BYTES, capped.len())
                }
            }
        };
        reader.consume(used);
        read += used;
        if done || used == 0 {
            return Ok(read);
        }
    }
}

#[cfg(test)]
mod tests;
