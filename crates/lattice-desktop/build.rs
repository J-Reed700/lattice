use std::env;
use std::path::PathBuf;

#[path = "build_support/main_thread_stack.rs"]
mod main_thread_stack;
#[path = "build_support/plugin_commands.rs"]
mod plugin_commands;
#[path = "build_support/sidecar_guard.rs"]
mod sidecar_guard;

/// Embed the Windows application manifest into every executable this package
/// links: the app, `export_bindings`, and each test harness.
///
/// `rfd`, pulled in by `tauri-plugin-dialog`, statically imports
/// `TaskDialogIndirect`, which only comctl32 version 6 exports, and version 6
/// is reached by declaring a dependency on it in a manifest. Without one the
/// loader binds comctl32 to the 5.82 copy in System32, cannot resolve that
/// import, and kills the process before `main` with
/// STATUS_ENTRYPOINT_NOT_FOUND. The symptom was the whole Windows test run
/// dying in under a second while `cargo check` stayed green, which is why it
/// read as a broken runner rather than a missing manifest.
///
/// It has to be the un-suffixed `rustc-link-arg`. The `-tests` variant maps to
/// Cargo's `LinkArgTarget::Test`, which matches by target *kind*, so it reaches
/// `tests/*.rs` integration targets and never the lib's own unit-test harness
/// -- the exact binary that was failing (rust-lang/cargo#10937). That was the
/// first attempt at this fix and it was silently dropped.
///
/// Reaching every executable means also reaching the bins, which is why
/// `tauri_build` is constructed with `new_without_app_manifest()` below: two
/// `RT_MANIFEST` resources with id 1 make link.exe fail with CVT1100. Its
/// default manifest is content-identical to this file, so nothing is lost.
fn embed_windows_manifest() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return; // /MANIFEST is a link.exe flag
    }
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("windows-app.manifest");
    println!("cargo::rerun-if-changed=windows-app.manifest");
    println!("cargo::rustc-link-arg=/MANIFEST:EMBED");
    println!(
        "cargo::rustc-link-arg=/MANIFESTINPUT:{}",
        manifest.display()
    );
}

/// Reserve the main thread's stack in the app, `export_bindings` and the
/// examples; the test harnesses run their tests on spawned threads.
fn reserve_main_thread_stack() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    for line in main_thread_stack::directives(&target_os, &target_env) {
        println!("{line}");
    }
}

/// `tauri-build` writes one `.toml` per `InlinedPlugin` command into
/// `$OUT_DIR/plugins/<name>/` and globs that directory without pruning the
/// files of removed commands, so `gen/schemas/*` would go on granting a command
/// that no longer exists. Clearing it before each build keeps them exact.
fn clear_plugin_manifests() -> bool {
    let Some(out_dir) = env::var_os("OUT_DIR") else {
        println!("cargo::error=OUT_DIR is unset; build scripts run under Cargo");
        return false;
    };
    match std::fs::remove_dir_all(PathBuf::from(out_dir).join("plugins")) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(error) => {
            println!("cargo::error=could not clear tauri-build's plugin manifests: {error}");
            false
        }
    }
}

fn main() {
    // An instrumented binary must never use the shipping identity or its data.
    // Keep the WebDriver endpoint opt-in and confined to test-only bundles.
    if env::var_os("CARGO_FEATURE_DESKTOP_E2E").is_some() {
        let target = env::var("TARGET").unwrap_or_default();
        let patch = env::var("TAURI_CONFIG").ok();
        let config = sidecar_guard::load_tauri_config(
            &PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            sidecar_guard::Platform::from_triple(&target),
            patch.as_deref(),
        );
        let isolated = config.ok().is_some_and(|(config, _)| {
            config
                .get("identifier")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|id| id.starts_with("tech.lattice.compatibility."))
        });
        if !isolated {
            println!("cargo::error=desktop-e2e requires a tech.lattice.compatibility.* test identifier; use the desktop test build script");
            return;
        }
    }
    embed_windows_manifest();
    reserve_main_thread_stack();

    if !guard_llama_sidecar() {
        // The guard logged `cargo::error`s; Cargo fails the build once this
        // script exits, so skip tauri-build and keep the output to the fix.
        return;
    }

    if !clear_plugin_manifests() {
        // Logged as a `cargo::error`, which fails the build.
        return;
    }

    // Register custom plugin commands for ACL (Tauri v2 requirement)
    let attributes = plugin_commands::register(
        tauri_build::Attributes::new()
            // `embed_windows_manifest` above embeds the manifest for every
            // executable, this one included; leaving tauri-build's copy in the
            // resource file too would be a duplicate RT_MANIFEST id 1.
            .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest()),
    );
    if let Err(error) = tauri_build::try_build(attributes) {
        eprintln!("failed to run tauri-build: {}", error);
        std::process::exit(1);
    }
}

/// The tauri CLI exports this to the cargo it drives, for `dev` as well as
/// for `build` (including `build --debug`). Plain `cargo check`/`test`/
/// `clippy` — what CI and editors run, against empty placeholder sidecars —
/// never sets it.
const TAURI_CLI_ENV: &str = "TAURI_CLI_VERBOSITY";

/// Refuses any build whose bundled `llama-server` sidecars are unpinned or
/// different from `scripts/llama-server.lock`, or whose Tauri config drifted
/// from the lock. A *missing* sidecar is fatal whenever an app is actually
/// produced — a release build, or anything the tauri CLI drives — and only a
/// warning for a bare `cargo check`, which compiles source and ships nothing.
///
/// `LATTICE_ALLOW_UNPINNED_SIDECAR=1` lets a developer build against a
/// hand-built sidecar. It works in debug builds only and says so loudly; a
/// release build refuses it outright, so no combination of flags can wrap a
/// bundle around a binary the lock has not vouched for.
///
/// Returns `false` when the build must fail.
fn guard_llama_sidecar() -> bool {
    use sidecar_guard::ALLOW_UNPINNED_ENV;

    println!("cargo::rerun-if-env-changed={ALLOW_UNPINNED_ENV}");
    println!("cargo::rerun-if-env-changed={TAURI_CLI_ENV}");
    println!("cargo::rerun-if-env-changed=TAURI_CONFIG");
    let crate_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default());
    let target = env::var("TARGET").unwrap_or_default();
    let config_override = env::var("TAURI_CONFIG").ok();
    let evaluation = sidecar_guard::evaluate(&crate_dir, &target, config_override.as_deref());
    for path in &evaluation.watched {
        println!("cargo::rerun-if-changed={}", path.display());
    }

    let is_release = env::var("PROFILE").as_deref() == Ok("release");
    let allow_unpinned = env::var(ALLOW_UNPINNED_ENV).as_deref() == Ok("1");
    if is_release && allow_unpinned {
        println!(
            "cargo::error={ALLOW_UNPINNED_ENV}=1 is set, but it is a debug-only escape hatch: a \
             release build never ships a sidecar the lock has not vouched for. Unset it, then \
             run: bash crates/lattice-desktop/scripts/fetch-llama-binaries.sh"
        );
        return false;
    }

    let mut fatal: Vec<&String> = evaluation.problems.iter().collect();
    if is_release || env::var_os(TAURI_CLI_ENV).is_some() {
        fatal.extend(&evaluation.placeholders);
    } else {
        for problem in &evaluation.placeholders {
            println!(
                "cargo::warning=no llama-server sidecar, so this build cannot run a local \
                 model: {problem}"
            );
        }
    }
    if fatal.is_empty() {
        return true;
    }

    if allow_unpinned {
        let banner = "!".repeat(72);
        println!("cargo::warning={banner}");
        println!(
            "cargo::warning=! {ALLOW_UNPINNED_ENV}=1: this build for {target} uses an UNVERIFIED"
        );
        println!(
            "cargo::warning=! llama-server sidecar. It is a debug build; DO NOT DISTRIBUTE IT."
        );
        for problem in fatal {
            println!("cargo::warning=!   - {problem}");
        }
        println!("cargo::warning={banner}");
        return true;
    }

    println!("cargo::error=llama-server sidecar guard: refusing to build for {target}:");
    for problem in fatal {
        println!("cargo::error=  - {problem}");
    }
    if !is_release {
        println!(
            "cargo::error=(local experiments only: {ALLOW_UNPINNED_ENV}=1 downgrades these \
             errors to warnings in a debug build; a release build refuses it)"
        );
    }
    false
}
