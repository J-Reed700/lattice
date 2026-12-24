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
use lattice_core::shared::text::truncate_to_bytes;
use rand::RngCore;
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
/// Held by the run compiling the interpreter into the module cache (and shared
/// by readers verifying the `.cwasm` + MAC pair). Its extension is neither of
/// the above, so the stale-artifact sweep keeps it.
const COMPILE_LOCK_NAME: &str = "compile.lock";
/// Per-cache-directory 256-bit HMAC-SHA256 secret (`0o600` on Unix) used to
/// authenticate cached `.cwasm` artifacts before `Module::deserialize`.
const CACHE_KEY_NAME: &str = "cache.key";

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
    captured.truncated |= truncate_to_bytes(&mut stdout, spec.limits.output_bytes);
    let remaining_output = spec.limits.output_bytes.saturating_sub(stdout.len());
    captured.truncated |= truncate_to_bytes(&mut stderr, remaining_output);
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
/// exact bundle and engine is there and passes keyed HMAC-SHA256 verification,
/// otherwise compiled and cached for later runs.
///
/// Runs that start together on a cold cache, such as a lesson's checks being
/// verified in parallel, would each compile the interpreter, multiplying the
/// slowest step of a run by the number of runs. One run compiles under the
/// cache's exclusive lock; readers take a shared lock so they never see a torn
/// `.cwasm` + MAC pair while a writer persists an update. Called from a
/// blocking thread, so waiting on the lock holds no async worker.
fn load_module(engine: &Engine, bundle: &PythonBundle) -> std::result::Result<Module, String> {
    let wasm = bundle.root.join(WASM_NAME);
    let Some(cached) = compiled_module_path(engine, bundle) else {
        return Module::from_file(engine, &wasm).map_err(|error| error.to_string());
    };
    {
        let _reading = lock_cache(&cached, true);
        if let Some(module) = load_cached_module(engine, &cached) {
            return Ok(module);
        }
    }
    let _compiling = lock_cache(&cached, false);
    if let Some(module) = load_cached_module(engine, &cached) {
        return Ok(module);
    }
    let module = Module::from_file(engine, &wasm).map_err(|error| error.to_string())?;
    if let Err(error) = store_compiled_module(&module, &cached) {
        tracing::warn!(%error, "The compiled Python module could not be cached");
    }
    Ok(module)
}

/// The module cached at `cached`, when its keyed MAC verifies and this engine
/// accepts it.
fn load_cached_module(engine: &Engine, cached: &Path) -> Option<Module> {
    let bytes = read_verified_compiled_module(cached)?;
    // SAFETY: `bytes` was written by this executable's own Wasmtime engine
    // from the digest-verified Python bundle into the `0o700` app cache dir
    // (`0o600` files) under a filename bound to that bundle digest and engine
    // compatibility hash. Readers hold a shared lock against writers and verify
    // the keyed HMAC-SHA256 bound to `(filename, bytes)` in memory before
    // deserializing; Wasmtime also validates engine/config compatibility.
    #[allow(unsafe_code)]
    let loaded = unsafe { Module::deserialize(engine, &bytes) };
    loaded.ok()
}

#[cfg(unix)]
fn set_unix_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_unix_mode(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

fn ensure_cache_dir(directory: &Path) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    set_unix_mode(directory, 0o700)
}

fn write_atomic_private(directory: &Path, target: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut staged = tempfile::NamedTempFile::new_in(directory)?;
    set_unix_mode(staged.path(), 0o600)?;
    staged.write_all(bytes)?;
    staged.persist(target).map_err(|error| error.error)?;
    Ok(())
}

fn lock_cache(cached: &Path, shared: bool) -> Option<fs::File> {
    let directory = cached.parent()?;
    ensure_cache_dir(directory).ok()?;
    let lock_path = directory.join(COMPILE_LOCK_NAME);
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .ok()?;
    let _ = set_unix_mode(&lock_path, 0o600);
    if shared {
        file.lock_shared().ok()?;
    } else {
        file.lock().ok()?;
    }
    Some(file)
}

fn compiled_digest_path(compiled: &Path) -> PathBuf {
    let mut os = compiled.as_os_str().to_os_string();
    os.push(".");
    os.push(COMPILED_DIGEST_EXTENSION);
    PathBuf::from(os)
}

fn read_cache_key(directory: &Path) -> Option<[u8; 32]> {
    fs::read(directory.join(CACHE_KEY_NAME))
        .ok()?
        .try_into()
        .ok()
}

fn load_or_create_cache_key(directory: &Path) -> io::Result<[u8; 32]> {
    if let Some(key) = read_cache_key(directory) {
        return Ok(key);
    }
    let mut key = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut key);
    write_atomic_private(directory, &directory.join(CACHE_KEY_NAME), &key)?;
    Ok(key)
}

/// RFC 2104 HMAC-SHA256 over `(artifact_filename, 0x00, cwasm_bytes)` as hex.
fn compiled_module_mac(key: &[u8; 32], path: &Path, payload: &[u8]) -> String {
    use std::fmt::Write as _;

    let domain = path
        .file_name()
        .map_or(b"".as_slice(), |n| n.as_encoded_bytes());
    let (mut ipad, mut opad) = ([0x36u8; 64], [0x5cu8; 64]);
    for ((i, o), &k) in ipad.iter_mut().zip(opad.iter_mut()).zip(key.iter()) {
        *i ^= k;
        *o ^= k;
    }
    let inner = Sha256::new()
        .chain_update(ipad)
        .chain_update(domain)
        .chain_update([0u8])
        .chain_update(payload)
        .finalize();
    let mac = Sha256::new()
        .chain_update(opad)
        .chain_update(inner)
        .finalize();

    let mut hex = String::with_capacity(64);
    for byte in mac {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Reads the cached `.cwasm` into memory and verifies its keyed HMAC-SHA256
/// against the companion digest file before any `unsafe` deserialization.
fn read_verified_compiled_module(cached: &Path) -> Option<Vec<u8>> {
    if !cached.is_file() {
        return None;
    }
    let key = read_cache_key(cached.parent()?)?;
    let expected = fs::read_to_string(compiled_digest_path(cached)).ok()?;
    let expected = expected.trim();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bytes = fs::read(cached).ok()?;
    let actual = compiled_module_mac(&key, cached, &bytes);
    let mac_matches = actual.len() == expected.len()
        && actual
            .as_bytes()
            .iter()
            .zip(expected.as_bytes())
            .fold(0u8, |acc, (&x, &y)| acc | (x ^ y))
            == 0;
    if !mac_matches {
        tracing::warn!(
            path = %cached.display(),
            "Compiled Python module cache MAC mismatch; recompiling from verified bundle"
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
    ensure_cache_dir(directory)?;
    let key = load_or_create_cache_key(directory)?;
    let bytes = module.serialize().map_err(io::Error::other)?;
    let mac_hex = compiled_module_mac(&key, path, &bytes);
    let digest_path = compiled_digest_path(path);

    write_atomic_private(directory, path, &bytes)?;
    write_atomic_private(directory, &digest_path, mac_hex.as_bytes())?;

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

/// What a run wrote, each stream kept up to `maximum` on its own: a noisy
/// stderr must not push the case reports, which go to stdout, out. The result
/// is then cut to `maximum` for both together, stdout first.
#[derive(Default)]
struct BoundedOutput {
    maximum: usize,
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
        let kept = match channel {
            OutputChannel::Stdout => &mut self.stdout,
            OutputChannel::Stderr => &mut self.stderr,
        };
        let count = bytes.len().min(self.maximum.saturating_sub(kept.len()));
        if let Some(prefix) = bytes.get(..count) {
            kept.extend_from_slice(prefix);
        }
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
mod tests;
