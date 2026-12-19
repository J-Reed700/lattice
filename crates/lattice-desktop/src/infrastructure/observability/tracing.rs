//! OpenTelemetry and structured tracing initialization.
//!
//! Provides two tracing modes:
//! - **OTEL mode** (opt-in `--features otel` builds only): Exports spans via OTLP + stdout fmt + rotating file log
//! - **Regular mode** (default): stdout fmt + rotating file log (no OTLP)
//!
//! File logs are written to `<data_dir>/lattice/logs/` with daily rotation.

#[cfg(feature = "otel")]
use opentelemetry::{global, trace::TracerProvider, KeyValue};
#[cfg(feature = "otel")]
use opentelemetry_otlp::{SpanExporter, WithExportConfig};
#[cfg(feature = "otel")]
use opentelemetry_sdk::{trace::SdkTracerProvider, Resource};
use std::sync::{Mutex, OnceLock};
use tracing_appender::non_blocking::{NonBlocking, NonBlockingBuilder, WorkerGuard};
use tracing_appender::rolling;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

/// Global handle to the OTEL tracer provider, used for graceful shutdown.
// global-state: the tracing subscriber is installed process-wide, so the
// provider behind it lives as long as the process.
#[cfg(feature = "otel")]
static TRACER_PROVIDER: OnceLock<SdkTracerProvider> = OnceLock::new();

/// Worker guards for the background log writers, owned for the process so
/// `shutdown_tracing` can flush them. Leaking them instead truncates the log at
/// exit, and the tail is exactly where a stall or a timeout shows up.
// global-state: the guards of the process-wide subscriber's writers.
static WRITER_GUARDS: OnceLock<Mutex<Vec<WorkerGuard>>> = OnceLock::new();

/// Check whether OpenTelemetry export is enabled via environment.
///
/// Returns `true` if either:
/// - `OTEL_ENABLED=true`
/// - `OTEL_TRACES_EXPORTER` contains `"otlp"`
///
/// This is the **single source of truth** for the OTEL-enabled decision.
pub fn is_otel_enabled() -> bool {
    let explicit = std::env::var("OTEL_ENABLED")
        .unwrap_or_else(|_| "false".to_string())
        .parse::<bool>()
        .unwrap_or(false);

    if explicit {
        return true;
    }

    // Also honour the standard OTEL env var
    let traces_exporter = std::env::var("OTEL_TRACES_EXPORTER")
        .unwrap_or_default()
        .to_lowercase();

    traces_exporter.split(',').any(|v| v.trim() == "otlp")
}

/// Initialize OpenTelemetry tracing with OTLP export, stdout, and file logging.
///
/// Returns `Ok(true)` if OTEL was initialized, `Ok(false)` if OTEL is disabled
/// or excluded from this build (caller should set up regular tracing as fallback).
#[cfg(feature = "otel")]
pub fn init_otel_tracing(
    service_name: &str,
    otlp_endpoint: Option<String>,
) -> Result<bool, Box<dyn std::error::Error>> {
    if !is_otel_enabled() {
        eprintln!("[lattice] OpenTelemetry disabled (OTEL_ENABLED not set to true)");
        return Ok(false);
    }

    let protocol = std::env::var("OTEL_EXPORTER_OTLP_PROTOCOL")
        .unwrap_or_else(|_| "http/protobuf".to_string())
        .to_lowercase();

    let default_endpoint = if protocol == "grpc" {
        "http://localhost:4317".to_string()
    } else {
        "http://localhost:4318".to_string()
    };

    let mut endpoint = otlp_endpoint
        .or_else(|| std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT").ok())
        .unwrap_or(default_endpoint);

    if protocol != "grpc" && !endpoint.ends_with("/v1/traces") {
        endpoint = format!("{}/v1/traces", endpoint.trim_end_matches('/'));
    }

    eprintln!(
        "[lattice] Initializing OpenTelemetry — protocol: {}, endpoint: {}",
        protocol, endpoint
    );

    let exporter = if protocol == "grpc" {
        SpanExporter::builder()
            .with_tonic()
            .with_endpoint(endpoint.clone())
            .build()?
    } else {
        SpanExporter::builder()
            .with_http()
            .with_endpoint(endpoint.clone())
            .build()?
    };

    let provider = SdkTracerProvider::builder()
        .with_resource(
            Resource::builder()
                .with_service_name(service_name.to_string())
                .with_attributes([KeyValue::new("service.version", env!("CARGO_PKG_VERSION"))])
                .build(),
        )
        .with_batch_exporter(exporter)
        .build();

    global::set_tracer_provider(provider.clone());

    let _ = TRACER_PROVIDER.set(provider.clone());

    let tracer = provider.tracer("lattice-desktop");
    let telemetry = tracing_opentelemetry::layer().with_tracer(tracer);

    let env_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_filter()));

    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_writer(stdout_writer())
        .with_target(true)
        .with_file(true)
        .with_line_number(true);

    // Rotating file log
    let file_layer = tracing_subscriber::fmt::layer()
        .with_writer(file_writer())
        .with_target(true)
        .with_file(true)
        .with_line_number(true)
        .with_ansi(false);

    tracing_subscriber::registry()
        .with(env_filter)
        .with(telemetry)
        .with(fmt_layer)
        .with(file_layer)
        .try_init()?;

    tracing::info!("OpenTelemetry initialized (endpoint: {})", endpoint);
    tracing::info_span!("otel.startup").in_scope(|| {
        tracing::info!("OpenTelemetry startup span emitted");
    });

    Ok(true)
}

/// Fallback when compiled without `--features otel`: never links OTLP exporters
/// and reports disabled so regular local logging runs instead.
#[cfg(not(feature = "otel"))]
pub fn init_otel_tracing(
    _service_name: &str,
    _otlp_endpoint: Option<String>,
) -> Result<bool, Box<dyn std::error::Error>> {
    if is_otel_enabled() {
        eprintln!(
            "[lattice] OpenTelemetry export requested, but this binary was built without the `otel` feature; rebuild with `--features otel` to enable OTLP export."
        );
    }
    Ok(false)
}

/// `tokenizers` warns once per added token when it loads the Qwen3 tokenizer
/// (IDs it expected but the file leaves implicit) — two dozen lines on every
/// startup for a tokenizer that loads and works.
const DEFAULT_FILTER: &str = "info,tokenizers=error";
const DEBUG_FILTER: &str = "info,lattice=debug,lattice_desktop=debug,tokenizers=error";

/// Daily log files kept on disk. A week covers "it broke on Tuesday"; the
/// files hold URLs read, paths and queries, so they are not kept forever.
const MAX_LOG_FILES: usize = 7;

/// The daily log's file name; the appender adds `.<YYYY-MM-DD>`.
const LOG_FILE_PREFIX: &str = "lattice.log";

/// The filter used when `RUST_LOG` is unset: debug for our crates in a debug
/// build, info in a release build, whose logs are the user's to keep.
fn default_filter() -> &'static str {
    if cfg!(debug_assertions) {
        DEBUG_FILTER
    } else {
        DEFAULT_FILTER
    }
}

/// Initialize regular tracing (stdout + file, no OTEL).
///
/// Called as fallback when OTEL is disabled or fails to initialize.
pub fn init_regular_tracing() {
    let env_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_filter()));

    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_writer(stdout_writer())
        .with_target(true)
        .with_thread_ids(false)
        .with_file(true)
        .with_line_number(true);

    // Rotating file log
    let file_layer = tracing_subscriber::fmt::layer()
        .with_writer(file_writer())
        .with_target(true)
        .with_file(true)
        .with_line_number(true)
        .with_ansi(false);

    tracing_subscriber::registry()
        .with(env_filter)
        .with(fmt_layer)
        .with(file_layer)
        .init();

    tracing::info!("Regular tracing initialized (no OTEL)");
    eprintln!("[lattice] Regular tracing initialized successfully");
}

/// Flush and shut down the OpenTelemetry tracer provider.
///
/// **Must** be called during graceful shutdown to ensure the final batch of
/// spans is exported. Without this, spans from the last few seconds of
/// execution are silently lost.
pub fn shutdown_tracing() {
    tracing::info!("Shutting down tracing");

    #[cfg(feature = "otel")]
    if let Some(provider) = TRACER_PROVIDER.get() {
        // Flush any pending spans before the process exits.
        if let Err(e) = provider.shutdown() {
            eprintln!("[lattice] Error shutting down OTEL tracer provider: {e}");
        } else {
            tracing::info!("OpenTelemetry tracer provider shut down successfully");
        }
    }

    // Last, so the lines above make it out: dropping a guard drains its worker.
    if let Some(guards) = WRITER_GUARDS.get() {
        match guards.lock() {
            Ok(mut guards) => guards.clear(),
            Err(poisoned) => poisoned.into_inner().clear(),
        }
    }
}

/// Stdout through a background writer, so a slow terminal (a busy dev console)
/// is absorbed by the buffer rather than stalling the async workers that log.
fn stdout_writer() -> NonBlocking {
    background_writer(std::io::stdout())
}

/// The rotating file log, written through a background worker.
///
/// Logs go to `<LATTICE_HOME>/logs/lattice.log` when `LATTICE_HOME` is set,
/// else `<data_local_dir>/lattice/logs/lattice.log`.
/// If the directory cannot be determined, falls back to the system temp dir.
fn file_writer() -> NonBlocking {
    let log_dir = log_directory();

    // Ensure the directory exists (best-effort)
    let _ = std::fs::create_dir_all(&log_dir);

    eprintln!("[lattice] Log files: {}", log_dir.display());

    match daily_appender(&log_dir) {
        Ok(appender) => background_writer(appender),
        Err(e) => {
            // No file log beats an unpruned one; stderr still gets every line.
            eprintln!("[lattice] File logging disabled: {e}");
            background_writer(std::io::sink())
        }
    }
}

/// `lattice.log.<date>` in `log_dir`, rotated daily, keeping the newest
/// [`MAX_LOG_FILES`].
fn daily_appender(
    log_dir: &std::path::Path,
) -> Result<rolling::RollingFileAppender, rolling::InitError> {
    rolling::Builder::new()
        .rotation(rolling::Rotation::DAILY)
        .filename_prefix(LOG_FILE_PREFIX)
        .max_log_files(MAX_LOG_FILES)
        .build(log_dir)
}

/// Hand `writer` to a background worker and retain its guard for the process.
///
/// `lossy(false)` because the default silently discards lines once the buffer
/// fills, and a burst of them is what a stall or a timeout looks like — the
/// dropped lines would be the ones worth reading. A full buffer therefore backs
/// pressure up onto the caller instead.
fn background_writer<W>(writer: W) -> NonBlocking
where
    W: std::io::Write + Send + 'static,
{
    let (writer, guard) = NonBlockingBuilder::default().lossy(false).finish(writer);

    match WRITER_GUARDS.get_or_init(|| Mutex::new(Vec::new())).lock() {
        Ok(mut guards) => guards.push(guard),
        Err(poisoned) => poisoned.into_inner().push(guard),
    }

    writer
}

/// Determine the log directory path.
///
/// `<LATTICE_HOME>/logs` when `LATTICE_HOME` is set; otherwise the
/// platform-appropriate local data directory:
/// - macOS: `~/Library/Application Support/lattice/logs`
/// - Linux: `~/.local/share/lattice/logs`
/// - Windows: `{FOLDERID_LocalAppData}\lattice\logs`
pub(crate) fn log_directory() -> std::path::PathBuf {
    lattice_core::shared::fs::roots::log_root()
}

/// The daily log files in `log_dir`, newest first. The date suffix sorts by
/// name; a missing or unreadable directory has none.
pub(crate) fn daily_log_files(log_dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let prefix = format!("{LOG_FILE_PREFIX}.");
    let Ok(entries) = std::fs::read_dir(log_dir) else {
        return Vec::new();
    };
    let mut files: Vec<_> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .collect();
    files.sort_unstable_by(|a, b| b.file_name().cmp(&a.file_name()));
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG_PROBE: &str = "LATTICE_LOG_DIRECTORY_PROBE";

    #[test]
    fn print_log_directory() {
        if std::env::var_os(LOG_PROBE).is_none() {
            return;
        }
        println!("LOGS\t{}", log_directory().display());
    }

    fn log_directory_of_child(home: Option<&std::path::Path>) -> std::path::PathBuf {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "infrastructure::observability::tracing::tests::print_log_directory",
                "--nocapture",
            ])
            .env(LOG_PROBE, "1");
        match home {
            Some(home) => child.env(lattice_core::shared::fs::roots::LATTICE_HOME_ENV, home),
            None => child.env_remove(lattice_core::shared::fs::roots::LATTICE_HOME_ENV),
        };
        let output = child.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|line| line.split_once("LOGS\t").map(|(_, path)| path))
            .map(std::path::PathBuf::from)
            .expect("the child printed its log folder")
    }

    #[test]
    fn lattice_home_moves_the_log_folder() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            log_directory_of_child(Some(dir.path())),
            dir.path().join("logs")
        );
    }

    #[test]
    fn without_lattice_home_the_log_folder_stays_in_local_app_data() {
        assert_eq!(
            log_directory_of_child(None),
            dirs::data_local_dir().unwrap().join("lattice").join("logs")
        );
    }

    #[test]
    fn release_builds_default_to_info() {
        if cfg!(debug_assertions) {
            assert_eq!(default_filter(), DEBUG_FILTER);
        } else {
            assert_eq!(default_filter(), DEFAULT_FILTER);
        }
        assert!(!DEFAULT_FILTER.contains("debug"));
    }

    #[test]
    fn the_daily_log_keeps_at_most_a_week_of_files() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        for day in 1..=12 {
            std::fs::write(
                dir.path().join(format!("lattice.log.2026-09-{day:02}")),
                b"old",
            )
            .unwrap();
        }
        let mut appender = daily_appender(dir.path()).unwrap();
        appender.write_all(b"today\n").unwrap();
        appender.flush().unwrap();
        drop(appender);

        let kept = std::fs::read_dir(dir.path()).unwrap().count();
        assert!(kept <= MAX_LOG_FILES, "{kept} log files kept");
    }

    #[test]
    fn test_log_directory_is_reasonable() {
        let dir = log_directory();
        assert!(
            dir.to_string_lossy().contains("lattice"),
            "Log directory should contain 'lattice': {:?}",
            dir
        );
    }

    #[test]
    fn test_log_directory_ends_with_logs() {
        let dir = log_directory();
        assert!(
            dir.ends_with("lattice/logs"),
            "Log directory should end with lattice/logs: {:?}",
            dir
        );
    }

    #[cfg(not(feature = "otel"))]
    #[test]
    fn init_otel_tracing_reports_inactive_when_feature_is_disabled() {
        assert!(!init_otel_tracing("lattice-desktop", None).unwrap());
    }
}
