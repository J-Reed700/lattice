//! CPython hosted as a capability-limited WASI guest.
//!
//! Learner programs run in a fresh Wasmtime store with no inherited
//! environment, no network interfaces, read-only exercise files and no
//! writable filesystem preopens. Compiling the bundled interpreter is costly,
//! and each run is a fresh process, so the compiled module is kept in the
//! app's cache directory and reloaded from there.

use super::super::embedded_runtime::BuiltinLabExecutionSpec;
use super::super::lab_runtime::{self, LearningLabExecutionResult, LearningLabRunStatus};
use super::super::python_runtime::{self, PythonBundle, WASM_NAME};
use lattice_core::shared::error::{AppError, Result};
use sha2::{Digest, Sha256};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::AsyncWrite;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;
use wasmtime::{Config, Engine, Linker, Module, ResourceLimiter, Store};
use wasmtime_wasi::cli::AsyncStdoutStream;
use wasmtime_wasi::p1::{self, WasiP1Ctx};
use wasmtime_wasi::I32Exit;
use wasmtime_wasi::{FsPerms, WasiCtxBuilder, WasiCtxView, WasiView};

const EPOCH_INTERVAL: Duration = Duration::from_millis(10);
const WASM_FUEL_PER_CPU_MILLISECOND: u64 = 2_000_000;
/// Physical sandboxed WASI guest workspace budget (matches `lab_runtime::MAX_TOTAL_BYTES`).
const MAX_TEMP_INPUT_BYTES: usize = lab_runtime::MAX_TOTAL_BYTES;
const COMPILED_EXTENSION: &str = "cwasm";
const COMPILED_DIGEST_EXTENSION: &str = "sha256";
/// Held by the run compiling the interpreter into the module cache. Its
/// extension is neither of the above, so the stale-artifact sweep keeps it.
const COMPILE_LOCK_NAME: &str = "compile.lock";

#[derive(Debug, PartialEq, Eq)]
enum ModuleExit {
    Exited(i32),
    FuelExhausted,
    Trapped(String),
}

#[derive(Debug, PartialEq, Eq)]
enum ExecutionOutcome {
    Completed(ModuleExit),
    TimedOut,
    Cancelled,
}

fn classify_execution(
    outcome: ExecutionOutcome,
) -> (LearningLabRunStatus, Option<i32>, Option<String>) {
    match outcome {
        ExecutionOutcome::Cancelled => (
            LearningLabRunStatus::Cancelled,
            None,
            Some("Python execution cancelled.".to_string()),
        ),
        ExecutionOutcome::TimedOut => (
            LearningLabRunStatus::TimedOut,
            None,
            Some("Python execution timed out.".to_string()),
        ),
        ExecutionOutcome::Completed(ModuleExit::Exited(0)) => {
            (LearningLabRunStatus::Passed, Some(0), None)
        }
        ExecutionOutcome::Completed(ModuleExit::Exited(code)) => {
            (LearningLabRunStatus::Failed, Some(code), None)
        }
        ExecutionOutcome::Completed(ModuleExit::FuelExhausted) => (
            LearningLabRunStatus::TimedOut,
            None,
            Some("Python instruction budget exceeded.".to_string()),
        ),
        ExecutionOutcome::Completed(ModuleExit::Trapped(detail)) => {
            (LearningLabRunStatus::Failed, None, Some(detail))
        }
    }
}

/// Execute a protected `checks.py` entry point under Wasmtime. `ready` is
/// called once the interpreter module is loaded, when the lab's clock starts.
pub(super) async fn execute(
    spec: &BuiltinLabExecutionSpec,
    bundle: &PythonBundle,
    cancellation: CancellationToken,
    ready: impl FnOnce() + Send + 'static,
) -> Result<LearningLabExecutionResult> {
    if cancellation.is_cancelled() {
        return Ok(result(
            LearningLabRunStatus::Cancelled,
            None,
            String::new(),
            "Run cancelled.".into(),
            false,
            0,
        ));
    }
    let worker_spec = spec.clone();
    let worker_bundle = bundle.clone();
    let worker_token = CancellationToken::new();
    let worker_stop = worker_token.clone();
    let worker = tokio::task::spawn_blocking(move || {
        let engine = engine().map_err(|error| AppError::InternalError(error.to_string()))?;
        let module = load_module(&engine, &worker_bundle).map_err(|error| {
            AppError::InternalError(format!(
                "The bundled Python module could not be loaded: {error}"
            ))
        })?;
        if worker_token.is_cancelled() {
            return Ok(result(
                LearningLabRunStatus::Cancelled,
                None,
                String::new(),
                "Run cancelled.".into(),
                false,
                0,
            ));
        }
        // Compiling the trusted, bundled interpreter module is one-time setup,
        // not learner CPU. Begin lab time only once the module is ready.
        ready();
        let started = Instant::now();
        tokio::runtime::Handle::current().block_on(execute_python_guest(
            &worker_bundle.root,
            &engine,
            &module,
            &worker_spec,
            worker_token,
            started,
        ))
    });

    let mut worker = worker;
    // Hold the caller until module compilation or async guest cancellation
    // really exits, so a cancelled run leaves no detached compiler behind.
    tokio::select! {
        joined = &mut worker => joined.map_err(|error| AppError::InternalError(format!("Python guest worker failed: {error}")))?,
        _ = cancellation.cancelled() => {
            worker_stop.cancel();
            worker.await.map_err(|error| AppError::InternalError(format!("Python guest worker failed: {error}")))?
        },
    }
}

async fn execute_python_guest(
    root: &Path,
    engine: &Engine,
    module: &Module,
    spec: &BuiltinLabExecutionSpec,
    cancellation: CancellationToken,
    started: Instant,
) -> Result<LearningLabExecutionResult> {
    let timeout = Duration::from_secs(spec.limits.timeout_seconds);
    let deadline = started + timeout;
    let temp = tempfile::tempdir().map_err(|error| AppError::FileSystem(error.to_string()))?;
    let workspace = temp.path().join("work");
    fs::create_dir(&workspace).map_err(|error| AppError::FileSystem(error.to_string()))?;
    materialize_lab_files(&workspace, spec)?;

    if cancellation.is_cancelled() {
        return Ok(result(
            LearningLabRunStatus::Cancelled,
            None,
            String::new(),
            "Run cancelled.".into(),
            false,
            elapsed_ms(started),
        ));
    }

    let output = Arc::new(Mutex::new(BoundedOutput::new(spec.limits.output_bytes)));
    let stdout = AsyncStdoutStream::new(
        8_192,
        BoundedOutputWriter::new(output.clone(), OutputChannel::Stdout),
    );
    let stderr = AsyncStdoutStream::new(
        8_192,
        BoundedOutputWriter::new(output.clone(), OutputChannel::Stderr),
    );
    let mut wasi = WasiCtxBuilder::new();
    wasi.env("PYTHONHOME", "/runtime")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PYTHONNOUSERSITE", "1")
        .args(&[
            "/runtime/python.wasm",
            "-S",
            "-B",
            "-c",
            "import sys; sys.path[:] = ['/work'] + [p for p in sys.path if p.startswith('/runtime/')]; import runpy; runpy.run_path('/work/checks.py', run_name='__main__')",
        ])
        .stdin(std::io::empty())
        .stdout(stdout)
        .stderr(stderr)
        .preopened_dir(root, "/runtime", FsPerms::ReadOnly)
        .map_err(|error| AppError::FileSystem(error.to_string()))?
        .preopened_dir(&workspace, "/work", FsPerms::ReadOnly)
        .map_err(|error| AppError::FileSystem(error.to_string()))?;

    let state = StoreState {
        wasi: wasi.build_p1(),
        maximum_memory: (u64::from(spec.limits.memory_megabytes) * 1024 * 1024) as usize,
        maximum_table_elements: 16_384,
    };
    let mut store = Store::new(engine, state);
    store.limiter(|state| state);
    // CPU millicores are converted into an aggregate instruction budget for
    // the lab's wall-clock allowance (Wasmtime does not expose a host CPU quota).
    let fuel = u64::from(spec.limits.cpu_millis)
        .saturating_mul(timeout.as_secs())
        .saturating_mul(WASM_FUEL_PER_CPU_MILLISECOND);
    store
        .set_fuel(fuel)
        .map_err(|error| AppError::InternalError(error.to_string()))?;
    store.epoch_deadline_async_yield_and_update(1);

    let mut linker = Linker::new(engine);
    p1::add_to_linker_async(&mut linker, |state: &mut StoreState| &mut state.wasi)
        .map_err(|error| AppError::InternalError(error.to_string()))?;

    let ticker_engine = engine.clone();
    let ticker = tokio::runtime::Handle::current().spawn(async move {
        let mut interval = tokio::time::interval(EPOCH_INTERVAL);
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            ticker_engine.increment_epoch();
        }
    });

    let execution = tokio::select! {
        biased;
        _ = cancellation.cancelled() => ExecutionOutcome::Cancelled,
        exit = run_module(&mut store, &linker, module) => ExecutionOutcome::Completed(exit),
        _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => ExecutionOutcome::TimedOut,
    };
    ticker.abort();

    let mut captured = output
        .lock()
        .map_err(|_| AppError::InternalError("Python output capture failed.".into()))?;
    let (status, exit_code, diagnostic) = classify_execution(execution);
    if let Some(detail) = diagnostic {
        captured.append_stderr(format!("{detail}\n").as_bytes());
    }
    let mut stdout = String::from_utf8_lossy(&captured.stdout).into_owned();
    let mut stderr = String::from_utf8_lossy(&captured.stderr).into_owned();
    captured.truncated |= truncate_string(&mut stdout, spec.limits.output_bytes);
    let remaining_output = spec.limits.output_bytes.saturating_sub(stdout.len());
    captured.truncated |= truncate_string(&mut stderr, remaining_output);
    Ok(result(
        status,
        exit_code,
        stdout,
        stderr,
        captured.truncated,
        elapsed_ms(started),
    ))
}

fn materialize_lab_files(workspace: &Path, spec: &BuiltinLabExecutionSpec) -> Result<()> {
    let mut total_bytes = 0usize;
    for file in &spec.files {
        let relative = lab_runtime::validate_lab_path(&file.path)?;
        let bytes = file.content.as_bytes();
        if bytes.len() > MAX_TEMP_INPUT_BYTES {
            return Err(AppError::FileTooLarge {
                path: file.path.clone(),
                size_bytes: bytes.len() as u64,
                max_size_bytes: MAX_TEMP_INPUT_BYTES as u64,
            });
        }
        total_bytes = total_bytes.saturating_add(bytes.len());
        if total_bytes > MAX_TEMP_INPUT_BYTES {
            return Err(AppError::FileTooLarge {
                path: file.path.clone(),
                size_bytes: total_bytes as u64,
                max_size_bytes: MAX_TEMP_INPUT_BYTES as u64,
            });
        }
        let destination = workspace.join(relative);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|error| AppError::FileSystem(error.to_string()))?;
        }
        fs::write(destination, bytes).map_err(|error| AppError::FileSystem(error.to_string()))?;
    }
    Ok(())
}

/// The engine for one run. A runner process serves a single run, so the
/// engine and the module below are built per run; the compiled module cached
/// on disk is what spares a run the compile.
fn engine() -> std::result::Result<Engine, String> {
    let mut config = Config::new();
    config
        .consume_fuel(true)
        .epoch_interruption(true)
        .cranelift_opt_level(wasmtime::OptLevel::None)
        .max_wasm_stack(1_048_576);
    Engine::new(&config).map_err(|error| error.to_string())
}

/// The compiled interpreter: from the disk cache when an artifact for this
/// exact bundle and engine is there and passes SHA-256 verification, otherwise
/// compiled and cached for later runs.
///
/// Runs that start together on a cold cache, such as a lesson's checks being
/// verified in parallel, would each compile the interpreter, multiplying the
/// slowest step of a run by the number of runs. One run compiles under the
/// cache's lock; the others wait for it and load what it cached. Called from
/// a blocking thread, so waiting on the lock holds no async worker.
fn load_module(engine: &Engine, bundle: &PythonBundle) -> std::result::Result<Module, String> {
    let wasm = bundle.root.join(WASM_NAME);
    let Some(cached) = compiled_module_path(engine, bundle) else {
        return Module::from_file(engine, &wasm).map_err(|error| error.to_string());
    };
    if let Some(module) = load_cached_module(engine, &cached) {
        return Ok(module);
    }
    let _compiling = lock_compile(&cached);
    if let Some(module) = load_cached_module(engine, &cached) {
        return Ok(module);
    }
    let module = Module::from_file(engine, &wasm).map_err(|error| error.to_string())?;
    if let Err(error) = store_compiled_module(&module, &cached) {
        tracing::warn!(%error, "The compiled Python module could not be cached");
    }
    Ok(module)
}

/// The module cached at `cached`, when its digest verifies and this engine
/// accepts it.
fn load_cached_module(engine: &Engine, cached: &Path) -> Option<Module> {
    let bytes = read_verified_compiled_module(cached)?;
    // SAFETY: `bytes` was written by this executable's own Wasmtime engine
    // from the digest-verified Python bundle into the user-owned app cache
    // directory under a filename bound to that bundle digest and engine
    // compatibility hash. The companion SHA-256 sidecar verified in memory
    // above guards against disk corruption and truncated writes (security
    // against local tampering rests on OS permissions on the cache dir,
    // since anyone who can overwrite `.cwasm` can also rewrite `.sha256`).
    // Wasmtime still validates engine/config compatibility on deserialize.
    #[allow(unsafe_code)]
    let loaded = unsafe { Module::deserialize(engine, &bytes) };
    loaded.ok()
}

/// An exclusive lock on the cache directory's compile lock, released when the
/// returned file drops. `None` when it cannot be taken: the run then compiles
/// unguarded, as every run did before the lock.
fn lock_compile(cached: &Path) -> Option<fs::File> {
    let directory = cached.parent()?;
    fs::create_dir_all(directory).ok()?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(directory.join(COMPILE_LOCK_NAME))
        .ok()?;
    file.lock().ok()?;
    Some(file)
}

fn compiled_digest_path(compiled: &Path) -> PathBuf {
    let mut os = compiled.as_os_str().to_os_string();
    os.push(".");
    os.push(COMPILED_DIGEST_EXTENSION);
    PathBuf::from(os)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Reads the cached `.cwasm` into memory and verifies its SHA-256 against the
/// companion digest file before any `unsafe` deserialization occurs.
fn read_verified_compiled_module(cached: &Path) -> Option<Vec<u8>> {
    if !cached.is_file() {
        return None;
    }
    let expected = fs::read_to_string(compiled_digest_path(cached)).ok()?;
    let expected = expected.trim();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bytes = fs::read(cached).ok()?;
    let actual = sha256_hex(&bytes);
    if actual != expected {
        tracing::warn!(
            path = %cached.display(),
            "Compiled Python module cache digest mismatch; recompiling from verified bundle"
        );
        return None;
    }
    Some(bytes)
}

fn compiled_module_path(engine: &Engine, bundle: &PythonBundle) -> Option<PathBuf> {
    let directory = bundle.module_cache.as_ref()?;
    let digest = python_runtime::wasm_digest(&bundle.root).ok()?;
    let mut hasher = DefaultHasher::new();
    engine.precompile_compatibility_hash().hash(&mut hasher);
    Some(directory.join(format!(
        "python-{digest}-{:016x}.{COMPILED_EXTENSION}",
        hasher.finish()
    )))
}

/// Write `module` to `path` whole or not at all, replacing artifacts of
/// earlier bundles or engines: one compiled interpreter is kept.
fn store_compiled_module(module: &Module, path: &Path) -> io::Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| io::Error::other("The module cache path has no directory"))?;
    fs::create_dir_all(directory)?;
    let bytes = module.serialize().map_err(io::Error::other)?;
    let digest_hex = sha256_hex(&bytes);
    let digest_path = compiled_digest_path(path);

    let mut staged = tempfile::NamedTempFile::new_in(directory)?;
    staged.write_all(&bytes)?;
    staged.persist(path).map_err(|error| error.error)?;

    let mut staged_digest = tempfile::NamedTempFile::new_in(directory)?;
    staged_digest.write_all(digest_hex.as_bytes())?;
    staged_digest
        .persist(&digest_path)
        .map_err(|error| error.error)?;

    for entry in fs::read_dir(directory)?.flatten() {
        let stale = entry.path();
        if stale != path
            && stale != digest_path
            && stale.extension().is_some_and(|extension| {
                extension == COMPILED_EXTENSION || extension == COMPILED_DIGEST_EXTENSION
            })
        {
            let _ = fs::remove_file(stale);
        }
    }
    Ok(())
}

async fn run_module(
    store: &mut Store<StoreState>,
    linker: &Linker<StoreState>,
    module: &Module,
) -> ModuleExit {
    let instance = match linker.instantiate_async(&mut *store, module).await {
        Ok(instance) => instance,
        Err(error) => return classify_wasmtime_error(error),
    };
    let start = match instance.get_typed_func::<(), ()>(&mut *store, "_start") {
        Ok(start) => start,
        Err(error) => return ModuleExit::Trapped(error.to_string()),
    };
    match start.call_async(&mut *store, ()).await {
        Ok(()) => ModuleExit::Exited(0),
        Err(error) => match error.downcast_ref::<I32Exit>() {
            Some(exit) => ModuleExit::Exited(exit.0),
            None => classify_wasmtime_error(error),
        },
    }
}

fn classify_wasmtime_error(error: wasmtime::Error) -> ModuleExit {
    if error.downcast_ref::<wasmtime::Trap>() == Some(&wasmtime::Trap::OutOfFuel) {
        return ModuleExit::FuelExhausted;
    }
    ModuleExit::Trapped(error.to_string())
}

fn truncate_string(value: &mut String, max_bytes: usize) -> bool {
    if value.len() <= max_bytes {
        return false;
    }
    let mut boundary = max_bytes;
    while !value.is_char_boundary(boundary) {
        boundary = boundary.saturating_sub(1);
    }
    value.truncate(boundary);
    true
}

struct StoreState {
    wasi: WasiP1Ctx,
    maximum_memory: usize,
    maximum_table_elements: usize,
}

impl WasiView for StoreState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        self.wasi.ctx()
    }
}

impl ResourceLimiter for StoreState {
    fn memory_growing(
        &mut self,
        _current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        Ok(desired <= self.maximum_memory && maximum.is_none_or(|limit| desired <= limit))
    }

    fn table_growing(
        &mut self,
        _current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        Ok(desired <= self.maximum_table_elements && maximum.is_none_or(|limit| desired <= limit))
    }
}

#[derive(Default)]
struct BoundedOutput {
    maximum: usize,
    used: usize,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    truncated: bool,
}

impl BoundedOutput {
    fn new(maximum: usize) -> Self {
        Self {
            maximum,
            ..Self::default()
        }
    }

    fn append(&mut self, channel: OutputChannel, bytes: &[u8]) -> usize {
        let remaining = self.maximum.saturating_sub(self.used);
        let count = bytes.len().min(remaining);
        match channel {
            OutputChannel::Stdout => {
                if let Some(prefix) = bytes.get(..count) {
                    self.stdout.extend_from_slice(prefix);
                }
            }
            OutputChannel::Stderr => {
                if let Some(prefix) = bytes.get(..count) {
                    self.stderr.extend_from_slice(prefix);
                }
            }
        }
        self.used = self.used.saturating_add(count);
        self.truncated |= count < bytes.len();
        count
    }

    fn append_stderr(&mut self, bytes: &[u8]) {
        self.append(OutputChannel::Stderr, bytes);
    }
}

#[derive(Clone, Copy)]
enum OutputChannel {
    Stdout,
    Stderr,
}

struct BoundedOutputWriter {
    output: Arc<Mutex<BoundedOutput>>,
    channel: OutputChannel,
}

impl BoundedOutputWriter {
    fn new(output: Arc<Mutex<BoundedOutput>>, channel: OutputChannel) -> Self {
        Self { output, channel }
    }
}

impl AsyncWrite for BoundedOutputWriter {
    fn poll_write(
        self: Pin<&mut Self>,
        _context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let mut output = match this.output.lock() {
            Ok(output) => output,
            Err(_) => {
                return Poll::Ready(Err(io::Error::other("Python output lock was poisoned")));
            }
        };
        output.append(this.channel, bytes);
        // Consume excess bytes cleanly once the capture budget is full so WASI
        // fd_write succeeds with output.truncated = true instead of raising EIO.
        Poll::Ready(Ok(bytes.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

fn elapsed_ms(started: Instant) -> i64 {
    started.elapsed().as_millis().min(i64::MAX as u128) as i64
}

fn result(
    status: LearningLabRunStatus,
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
    output_truncated: bool,
    duration_ms: i64,
) -> LearningLabExecutionResult {
    LearningLabExecutionResult {
        status,
        exit_code,
        stdout,
        stderr,
        output_truncated,
        duration_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedded_runtime::LearningBuiltinRuntime;
    use crate::lab_runtime::{LearningLabFile, LearningLabLimits};

    async fn execute_python_lab(
        spec: &BuiltinLabExecutionSpec,
        cancellation: CancellationToken,
    ) -> Result<LearningLabExecutionResult> {
        let bundle = python_runtime::test_bundle();
        execute(spec, &bundle, cancellation, || {}).await
    }

    fn spec(solution: &str, checks: &str) -> BuiltinLabExecutionSpec {
        BuiltinLabExecutionSpec {
            run_id: uuid::Uuid::new_v4().to_string(),
            runtime: LearningBuiltinRuntime::Python,
            files: vec![
                LearningLabFile {
                    path: "solution.py".into(),
                    content: solution.into(),
                },
                LearningLabFile {
                    path: "checks.py".into(),
                    content: checks.into(),
                },
            ],
            read_only_paths: vec!["checks.py".into()],
            limits: LearningLabLimits::default(),
        }
    }

    #[tokio::test]
    async fn executes_cpython_and_standard_library() -> Result<()> {
        let input = spec(
            "def answer():\n    return 42\n",
            "import math, solution\nassert solution.answer() == 42\nassert math.gcd(24, 18) == 6\nprint('passed')\n",
        );
        let execution = execute_python_lab(&input, CancellationToken::new()).await?;
        assert_eq!(
            execution.status,
            LearningLabRunStatus::Passed,
            "{}",
            execution.stderr
        );
        assert!(execution.stdout.contains("passed"));
        Ok(())
    }

    #[tokio::test]
    async fn failures_are_reported_and_filesystem_is_read_only() -> Result<()> {
        let input = spec(
            "def answer():\n    return 41\n",
            "import solution\nassert solution.answer() == 42, 'wrong answer'\n",
        );
        let execution = execute_python_lab(&input, CancellationToken::new()).await?;
        assert_eq!(execution.status, LearningLabRunStatus::Failed);
        assert!(execution.stderr.contains("wrong answer"));

        let input = spec(
            "",
            "import errno, os\nassert set(os.environ) <= {'PYTHONHOME', 'PYTHONDONTWRITEBYTECODE', 'PYTHONNOUSERSITE'}\ntry:\n open('/etc/passwd').read()\nexcept OSError:\n pass\nelse:\n raise AssertionError('host file visible')\ntry:\n open('/work/new.txt', 'w').write('no')\nexcept OSError:\n pass\nelse:\n raise AssertionError('workspace writable')\n# Probe the low-level API directly: this bypasses getaddrinfo, which WASI may not implement.\ntry:\n import _socket\nexcept ImportError:\n pass\nelse:\n denied = {getattr(errno, name) for name in ('EPERM', 'EACCES', 'ENOSYS', 'ENOTSUP', 'EOPNOTSUPP', 'EAFNOSUPPORT', 'EPROTONOSUPPORT', 'ENOPROTOOPT') if hasattr(errno, name)}\n try:\n  raw = _socket.socket(_socket.AF_INET, _socket.SOCK_STREAM)\n except NotImplementedError:\n  pass\n except OSError as error:\n  assert error.errno in denied, f'socket creation failed for an unexpected reason: {error!r}'\n else:\n  try:\n   raw.connect(('192.0.2.1', 9))\n  except NotImplementedError:\n   pass\n  except OSError as error:\n   assert error.errno in denied, f'socket connect failed for an unexpected reason: {error!r}'\n  else:\n   raise AssertionError('network connection succeeded')\n  finally:\n   raw.close()\nprint('host access denied')\n",
        );
        let execution = execute_python_lab(&input, CancellationToken::new()).await?;
        assert_eq!(
            execution.status,
            LearningLabRunStatus::Passed,
            "{}",
            execution.stderr
        );
        assert!(execution.stdout.contains("host access denied"));
        Ok(())
    }

    /// `X:name` names `name` in drive X's current directory, which for the drive the process runs on is the
    /// process's own current directory.
    #[cfg(windows)]
    #[tokio::test]
    async fn drive_prefixed_paths_stay_inside_the_sandbox() -> Result<()> {
        struct Removed(PathBuf);
        impl Drop for Removed {
            fn drop(&mut self) {
                let _ = fs::remove_file(&self.0);
            }
        }
        let here = std::env::current_dir()?;
        let name = format!("lattice-sandbox-probe-{}.txt", uuid::Uuid::new_v4());
        let probe = Removed(here.join(&name));
        let secret = uuid::Uuid::new_v4().to_string();
        fs::write(&probe.0, &secret)?;
        let dir = here.to_string_lossy();
        let Some(drive) = dir.get(..2).filter(|drive| drive.ends_with(':')) else {
            return Err(AppError::InternalError(format!(
                "The current directory has no drive: {dir}"
            )));
        };
        let paths: Vec<String> = ["/work", "/runtime"]
            .iter()
            .flat_map(|root| {
                [
                    format!("{root}/./{drive}{name}"),
                    format!("{root}/{drive}{name}"),
                ]
            })
            .collect();
        let checks = format!(
            "paths = {paths:?}\nfor path in paths:\n    try:\n        seen = open(path).read()\n    except OSError:\n        continue\n    if seen == {secret:?}:\n        raise AssertionError('host file visible through ' + path)\nprint('drive paths denied')\n"
        );
        let execution = execute_python_lab(&spec("", &checks), CancellationToken::new()).await?;
        drop(probe);
        assert_eq!(
            execution.status,
            LearningLabRunStatus::Passed,
            "{}",
            execution.stderr
        );
        assert!(execution.stdout.contains("drive paths denied"));
        Ok(())
    }

    #[tokio::test]
    async fn bounds_loop_output_and_cancellation() -> Result<()> {
        let mut input = spec("while True:\n    pass\n", "import solution\n");
        input.limits.timeout_seconds = 1;
        let execution = execute_python_lab(&input, CancellationToken::new()).await?;
        assert_eq!(execution.status, LearningLabRunStatus::TimedOut);

        let mut input = spec("print('x' * 10000)\n", "import solution\n");
        input.limits.output_bytes = 4_096;
        let execution = execute_python_lab(&input, CancellationToken::new()).await?;
        assert_eq!(
            execution.status,
            LearningLabRunStatus::Passed,
            "output overflow should truncate cleanly rather than raising EIO: {}",
            execution.stderr
        );
        assert_eq!(execution.exit_code, Some(0));
        assert!(execution.output_truncated);
        assert!(execution.stdout.len() + execution.stderr.len() <= 4_096);

        let token = CancellationToken::new();
        let cancel = token.clone();
        let task = tokio::spawn(async move {
            let input = spec("while True:\n    pass\n", "import solution\n");
            execute_python_lab(&input, cancel).await
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        token.cancel();
        assert_eq!(
            task.await
                .map_err(|error| AppError::InternalError(error.to_string()))??
                .status,
            LearningLabRunStatus::Cancelled
        );
        Ok(())
    }

    #[test]
    fn compiled_module_cache_rejects_missing_or_tampered_digest() {
        let dir = tempfile::tempdir().unwrap();
        let cached = dir.path().join("python-test.cwasm");
        let payload = b"compiled-module-bytes";
        fs::write(&cached, payload).unwrap();

        // Missing companion digest is rejected.
        assert!(read_verified_compiled_module(&cached).is_none());

        // Matching digest succeeds.
        fs::write(compiled_digest_path(&cached), sha256_hex(payload)).unwrap();
        assert_eq!(
            read_verified_compiled_module(&cached).as_deref(),
            Some(payload.as_slice())
        );

        // Tampered binary is rejected.
        fs::write(&cached, b"tampered-module-bytes").unwrap();
        assert!(read_verified_compiled_module(&cached).is_none());
    }

    #[test]
    fn a_run_waits_while_another_compiles_into_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cached = dir.path().join("modules").join("python-test.cwasm");
        let compiling = lock_compile(&cached).expect("the first run takes the lock");

        let (done, waited) = std::sync::mpsc::channel();
        let waiter_path = cached.clone();
        let waiter = std::thread::spawn(move || {
            let _lock = lock_compile(&waiter_path);
            done.send(()).unwrap();
        });
        assert!(
            waited.recv_timeout(Duration::from_millis(200)).is_err(),
            "a second run must wait while the first compiles"
        );
        drop(compiling);
        waited
            .recv_timeout(Duration::from_secs(10))
            .expect("the waiting run goes on once the compile is done");
        waiter.join().unwrap();
    }

    #[tokio::test]
    async fn preserves_nonzero_exit_code_without_synthetic_stderr() -> Result<()> {
        let input = spec(
            "",
            "import sys\nsys.stderr.write('boom\\n')\nsys.exit(42)\n",
        );
        let execution = execute_python_lab(&input, CancellationToken::new()).await?;
        assert_eq!(execution.status, LearningLabRunStatus::Failed);
        assert_eq!(execution.exit_code, Some(42));
        assert_eq!(execution.stderr, "boom\n");
        assert!(
            !execution.stderr.contains("Python exited with status"),
            "normal I32Exit must not inject host status text into guest stderr"
        );
        Ok(())
    }

    #[tokio::test]
    async fn bounded_output_writer_discards_overflow_without_error() -> Result<()> {
        use tokio::io::AsyncWriteExt;

        let shared = Arc::new(Mutex::new(BoundedOutput::new(8)));
        let mut writer = BoundedOutputWriter::new(shared.clone(), OutputChannel::Stdout);
        writer
            .write_all(b"1234567890abcdef")
            .await
            .map_err(|error| AppError::InternalError(error.to_string()))?;
        writer
            .write_all(b"more")
            .await
            .map_err(|error| AppError::InternalError(error.to_string()))?;
        let captured = shared
            .lock()
            .map_err(|_| AppError::InternalError("lock poisoned".into()))?;
        assert_eq!(captured.stdout, b"12345678");
        assert!(captured.truncated);
        Ok(())
    }

    #[test]
    fn classify_execution_preserves_exit_codes_and_trap_diagnostics() {
        assert_eq!(
            classify_execution(ExecutionOutcome::Completed(ModuleExit::Exited(0))),
            (LearningLabRunStatus::Passed, Some(0), None)
        );
        assert_eq!(
            classify_execution(ExecutionOutcome::Completed(ModuleExit::Exited(7))),
            (LearningLabRunStatus::Failed, Some(7), None)
        );
        assert_eq!(
            classify_execution(ExecutionOutcome::Completed(ModuleExit::FuelExhausted)),
            (
                LearningLabRunStatus::TimedOut,
                None,
                Some("Python instruction budget exceeded.".to_string()),
            )
        );
        assert_eq!(
            classify_execution(ExecutionOutcome::Completed(ModuleExit::Trapped(
                "wasm trap: out of memory".into()
            ))),
            (
                LearningLabRunStatus::Failed,
                None,
                Some("wasm trap: out of memory".to_string()),
            )
        );
        assert_eq!(
            classify_execution(ExecutionOutcome::TimedOut),
            (
                LearningLabRunStatus::TimedOut,
                None,
                Some("Python execution timed out.".to_string()),
            )
        );
        assert_eq!(
            classify_execution(ExecutionOutcome::Cancelled),
            (
                LearningLabRunStatus::Cancelled,
                None,
                Some("Python execution cancelled.".to_string()),
            )
        );
    }
}
