use super::*;

#[test]
fn reserve_free_port_returns_nonzero_loopback_port() {
    let ports = Arc::new(ReservedPorts::default());
    let reservation = reserve_free_port(&ports).expect("port allocation failed");
    assert!(
        reservation.port() > 0,
        "expected a non-zero port, got {}",
        reservation.port()
    );
    let port = reservation.port();
    assert!(ports.taken.lock().contains(&port));
    drop(reservation);
    assert!(!ports.taken.lock().contains(&port));
}

#[test]
fn reserve_free_port_never_hands_out_a_live_reservation() {
    // The OS is free to hand back the same just-released ephemeral port;
    // the reservation set is what stops two sidecars sharing it.
    let ports = Arc::new(ReservedPorts::default());
    let first = reserve_free_port(&ports).expect("first allocation");
    let second = reserve_free_port(&ports).expect("second allocation");
    assert_ne!(first.port(), second.port());
}

#[test]
fn sidecar_config_for_model_offloads_everything_at_the_trained_window() {
    let cfg = SidecarConfig::for_model(PathBuf::from("/tmp/model.gguf"));
    assert_eq!(cfg.n_gpu_layers, config::ALL_GPU_LAYERS);
    assert_eq!(
        cfg.context_size, 0,
        "an unreadable header leaves the window to llama-server, which reads it from the model"
    );
}

#[test]
fn without_gpu_offload_disables_gpu_and_keeps_the_window() {
    let gpu = SidecarConfig {
        context_size: 60_416,
        ..SidecarConfig::for_model(PathBuf::from("/tmp/model.gguf"))
    };
    let cpu = gpu.without_gpu_offload();
    assert_eq!(cpu.n_gpu_layers, 0);
    assert_eq!(cpu.context_size, 60_416, "the window is the user's");
    assert_eq!(cpu.model_path, gpu.model_path);
}

fn make_caps(
    gpu_vendor: Option<crate::features::llm::engine::system::GPUVendor>,
    ram_gb: f64,
) -> SystemCapabilities {
    use crate::features::llm::engine::system::{GPUInfo, Platform};
    SystemCapabilities {
        total_ram_gb: ram_gb,
        available_memory_bytes: None,
        gpu: gpu_vendor.map(|vendor| GPUInfo {
            vendor,
            name: format!("{:?} test GPU", vendor),
            vram_gb: None,
            free_vram_gb: None,
            compute_capability: None,
        }),
        cpu_cores: 8,
        cpu_threads: 16,
        cpu_model: Some("test cpu".to_string()),
        cpu_architecture: Some("x86_64".to_string()),
        platform: Platform::Linux,
        os_version: None,
    }
}

/// Sharing is keyed on the whole config, so two roles only reuse one
/// server if their configs compare equal. That holds because
/// `from_capabilities` is a pure function of the path, the machine and the
/// window — if it ever grows a nondeterministic input (a timestamp, a port,
/// a counter), every role silently gets its own copy of the weights again
/// and the only symptom is memory.
#[test]
fn the_same_model_on_one_machine_is_one_key() {
    use crate::features::llm::engine::system::GPUVendor;
    let caps = make_caps(Some(GPUVendor::Apple), 16.0);
    let chat = SidecarConfig::from_capabilities(PathBuf::from("/tmp/m.gguf"), &caps, 32_768);
    let utility = SidecarConfig::from_capabilities(PathBuf::from("/tmp/m.gguf"), &caps, 32_768);
    assert_eq!(
        chat, utility,
        "the roles must agree on the key or they will not share"
    );

    let other_model =
        SidecarConfig::from_capabilities(PathBuf::from("/tmp/other.gguf"), &caps, 32_768);
    assert_ne!(chat, other_model, "a different model needs its own server");

    // A degraded fallback is a different server, not the same one with a
    // note on it: it runs on the CPU.
    assert_ne!(chat, chat.without_gpu_offload());
}

/// The window is whatever the caller resolved from the user's setting or the
/// model's header. The machine decides only where the layers go.
#[test]
fn from_capabilities_takes_the_window_as_given_on_every_machine() {
    use crate::features::llm::engine::system::GPUVendor;
    for (vendor, ram_gb, offloaded) in [
        (Some(GPUVendor::Apple), 16.0, config::ALL_GPU_LAYERS),
        (Some(GPUVendor::Nvidia), 32.0, config::ALL_GPU_LAYERS),
        (Some(GPUVendor::Apple), 4.0, config::ALL_GPU_LAYERS),
        (None, 16.0, 0),
        (None, 4.0, 0),
        (Some(GPUVendor::Unknown), 16.0, 0),
    ] {
        let caps = make_caps(vendor, ram_gb);
        let cfg = SidecarConfig::from_capabilities(PathBuf::from("/tmp/m.gguf"), &caps, 262_144);
        assert_eq!(cfg.n_gpu_layers, offloaded, "{vendor:?} with {ram_gb} GB");
        assert_eq!(cfg.context_size, 262_144, "{vendor:?} with {ram_gb} GB");
    }
}

fn lines(text: &str) -> Vec<String> {
    text.lines().map(str::to_string).collect()
}

fn exited(code: Option<i32>, signal: Option<i32>) -> StartupEnd {
    StartupEnd::Exited { code, signal }
}

/// The readiness wait's silence bound, as the classifier sees it.
const TIMED_OUT: StartupEnd = StartupEnd::TimedOut(TimeoutKind::Silence(90));

/// Classify using the signals the drain task would have recorded from the
/// same output, so tests exercise the sticky path production uses.
fn classify(binary: SidecarBinary, end: &StartupEnd, output: &[String]) -> AttemptError {
    classify_at(binary, end, output, 262_144, true)
}

/// [`classify`] for a server started at `window` tokens, on the GPU or not.
fn classify_at(
    binary: SidecarBinary,
    end: &StartupEnd,
    output: &[String],
    window: u32,
    gpu_offload: bool,
) -> AttemptError {
    startup_failure(
        binary,
        end,
        output,
        StartupFacts::scan(output),
        window,
        gpu_offload,
    )
}

const BROKEN: AttemptFailure = AttemptFailure::BinaryUnusable(UnusableReason::BrokenInstall);

/// Captured verbatim from the CI-built macOS binary that linked
/// against dylibs which only existed on the build machine.
const DYLD_LIBRARY_NOT_LOADED: &str = "\
dyld[1006]: Library not loaded: @rpath/libllama-common.0.dylib
  Referenced from: <E07A64A7-7995-3D31-9684-B8F16EF758A6> /Users/dev/lattice/src-tauri/binaries/llama-server-aarch64-apple-darwin
  Reason: tried: '/Users/runner/work/lattice/lattice/llama.cpp/build/bin/libllama-common.0.dylib' (no such file), '/System/Volumes/Preboot/Cryptexes/OS/Users/runner/work/lattice/lattice/llama.cpp/build/bin/libllama-common.0.dylib' (no such file), '/Users/runner/work/lattice/lattice/llama.cpp/build/bin/libllama-common.0.dylib' (no such file), '/System/Volumes/Preboot/Cryptexes/OS/Users/runner/work/lattice/lattice/llama.cpp/build/bin/libllama-common.0.dylib' (no such file)";

const DYLD_SYMBOL_NOT_FOUND: &str = "\
dyld[4242]: Symbol not found: _ggml_backend_dev_by_type
  Referenced from: <1B2C3D4E-0000-1111-2222-333344445555> /Applications/Lattice.app/Contents/MacOS/llama-server
  Expected in:     <99887766-5544-3322-1100-AABBCCDDEEFF> /Applications/Lattice.app/Contents/Frameworks/libggml-base.dylib";

const LINUX_MISSING_VULKAN_LOADER: &str = "/usr/lib/lattice/llama-server: error while loading shared libraries: libvulkan.so.1: cannot open shared object file: No such file or directory";

const LINUX_OLD_GLIBC: &str = "/usr/lib/lattice/llama-server: /lib/x86_64-linux-gnu/libc.so.6: version `GLIBC_2.38' not found (required by /usr/lib/lattice/llama-server)";

const LINUX_OLD_LIBSTDCXX: &str = "/usr/lib/lattice/llama-server: /lib/x86_64-linux-gnu/libstdc++.so.6: version `GLIBCXX_3.4.32' not found (required by /usr/lib/lattice/llama-server)";

const CORRUPT_MODEL: &str = "\
build: 6500 (d775992) with cc (GCC) 13.2.0 for x86_64-linux-gnu
system info: n_threads = 8, n_threads_batch = 8, total_threads = 16
main: binding port with default address family
main: loading model
srv    load_model: loading model '/models/broken.gguf'
gguf_init_from_file_impl: invalid magic characters: 'lmth', expected 'GGUF'
llama_model_load: error loading model: llama_model_loader: failed to load model from /models/broken.gguf
llama_model_load_from_file_impl: failed to load model
srv    load_model: failed to load model, '/models/broken.gguf'
main: exiting due to model loading error";

const VULKAN_DEVICE_LOST: &str = "\
build: 6500 (d775992) with cc (GCC) 13.2.0 for x86_64-linux-gnu
ggml_vulkan: Found 1 Vulkan devices:
ggml_vulkan: 0 = Intel(R) UHD Graphics 620 (Intel Corporation) | uma: 1 | fp16: 1 | bf16: 0 | warp: 32 | shared memory: 1 | int dot: 0 | matrix cores: none
terminate called after throwing an instance of 'vk::DeviceLostError'
  what():  vk::Device::waitForFences: ErrorDeviceLost";

const BUILD_BANNER: &str =
    "build: 6500 (d775992) with MSVC 19.44.35211.0 for x64\nsystem info: n_threads = 8";

#[test]
fn dyld_library_not_loaded_is_binary_unusable() {
    let output = lines(DYLD_LIBRARY_NOT_LOADED);
    let err = classify(SidecarBinary::Primary, &exited(None, Some(6)), &output);
    assert_eq!(err.kind, BROKEN);
    assert!(
        err.message.starts_with(
            "The bundled lattice-llama-server can't run on this machine: \
             dyld[1006]: Library not loaded: @rpath/libllama-common.0.dylib. \
             Reinstall Lattice."
        ),
        "{}",
        err.message
    );
    // The path to the fetch script is developer tooling, never user advice.
    assert_eq!(
        err.message.contains("fetch-llama-binaries.sh"),
        cfg!(debug_assertions)
    );
    // The tail rides along for diagnostics, clipped per line.
    assert!(err.message.contains("llama-server output (last 3 lines):"));
    assert!(err.message.contains("Reason: tried: '/Users/runner/work/"));
    assert!(!err.message.contains("GGUF"), "must not blame the model");
}

#[test]
fn loader_and_exec_failures_are_binary_unusable() {
    let cases: &[(&str, Option<i32>, Option<i32>, &str)] = &[
        (
            DYLD_SYMBOL_NOT_FOUND,
            None,
            Some(6),
            "dyld[4242]: Symbol not found: _ggml_backend_dev_by_type",
        ),
        (
            LINUX_MISSING_VULKAN_LOADER,
            Some(127),
            None,
            "error while loading shared libraries: libvulkan.so.1",
        ),
        (LINUX_OLD_GLIBC, Some(1), None, "version `GLIBC_2.38' not found"),
        (
            LINUX_OLD_LIBSTDCXX,
            Some(1),
            None,
            "version `GLIBCXX_3.4.32' not found",
        ),
        (
            "bash: ./llama-server: cannot execute binary file: Exec format error",
            Some(126),
            None,
            "cannot execute binary file",
        ),
        (
            "/usr/lib/lattice/llama-server: symbol lookup error: /usr/lib/lattice/libggml-vulkan.so: undefined symbol: ggml_backend_buffer_init",
            Some(127),
            None,
            "undefined symbol: ggml_backend_buffer_init",
        ),
    ];
    for (output, code, signal, expected_reason) in cases {
        let evidence =
            binary_unusable_reason(SidecarBinary::Primary, *code, *signal, &lines(output))
                .unwrap_or_else(|| panic!("not classified as unusable: {output}"));
        assert!(
            evidence.detail.contains(expected_reason),
            "detail {:?} lacks {expected_reason:?}",
            evidence.detail
        );
        assert!(evidence.conclusive, "loader evidence is deterministic");
        let err = classify(
            SidecarBinary::Primary,
            &exited(*code, *signal),
            &lines(output),
        );
        assert!(
            matches!(err.kind, AttemptFailure::BinaryUnusable(_)),
            "{output}"
        );
    }
}

#[test]
fn windows_loader_exit_codes_are_binary_unusable() {
    let cases = [
        (0xC000_0135_u32, "STATUS_DLL_NOT_FOUND"),
        (0xC000_0139_u32, "STATUS_ENTRYPOINT_NOT_FOUND"),
        (0xC000_007B_u32, "STATUS_INVALID_IMAGE_FORMAT"),
        (0xC000_001D_u32, "AVX2"),
    ];
    for (status, expected) in cases {
        // The loader fails before the program prints anything.
        let err = classify(SidecarBinary::Cpu, &exited(Some(status as i32), None), &[]);
        assert!(matches!(err.kind, AttemptFailure::BinaryUnusable(_)));
        assert!(err.message.contains(expected), "{}", err.message);
        assert!(err
            .message
            .starts_with("The bundled lattice-llama-server-cpu can't run on this machine: "));
    }
    // A missing DLL is the graphics driver's business on the GPU build and
    // our own on the CPU build, and each gets its own advice.
    let gpu = classify(
        SidecarBinary::Primary,
        &exited(Some(0xC000_0135_u32 as i32), None),
        &[],
    );
    assert_eq!(
        gpu.kind,
        AttemptFailure::BinaryUnusable(UnusableReason::MissingGpuRuntime)
    );
    assert!(gpu.message.contains("Update your graphics driver"));
    assert!(!gpu.message.contains("Reinstall Lattice"));
    assert!(windows_loader_status(SidecarBinary::Primary, 1).is_none());
    // STATUS_ACCESS_VIOLATION is a crash inside the program, not a loader failure.
    assert!(windows_loader_status(SidecarBinary::Primary, 0xC000_0005_u32 as i32).is_none());
}

#[test]
fn unix_signals_that_mean_the_binary_cannot_run() {
    // SIGILL after the banner: the CPU lacks an instruction set.
    let primary = SidecarBinary::Primary;
    let evidence = binary_unusable_reason(primary, None, Some(SIGILL), &lines(BUILD_BANNER))
        .expect("SIGILL is unusable");
    assert!(evidence.detail.contains("AVX2"));
    assert_eq!(evidence.reason, UnusableReason::UnsupportedCpu);
    // SIGKILL before any output: the OS refused to run it — but memory
    // pressure looks the same, so the verdict must not be cached.
    let signal_only =
        binary_unusable_reason(primary, None, Some(SIGKILL), &[]).expect("SIGKILL is unusable");
    assert!(
        !signal_only.conclusive,
        "signal-only evidence is inconclusive"
    );
    // SIGKILL after output is an OOM kill or similar, not the binary.
    assert!(binary_unusable_reason(primary, None, Some(SIGKILL), &lines(BUILD_BANNER)).is_none());
    // A plain abort without a loader message says nothing about the binary.
    assert!(binary_unusable_reason(primary, None, Some(6), &lines(BUILD_BANNER)).is_none());
}

#[test]
fn corrupt_model_is_a_startup_failure_not_a_binary_failure() {
    let output = lines(CORRUPT_MODEL);
    let err = classify(SidecarBinary::Primary, &exited(Some(1), None), &output);
    assert_eq!(err.kind, AttemptFailure::Startup);
    assert!(err.message.starts_with(
        "lattice-llama-server exited during startup (exit code 1). The model file may be corrupt"
    ));
    assert!(err.message.contains("invalid magic characters"));
    assert!(matches!(
        err.into_llm_error(),
        LLMError::GenerationFailed(_)
    ));
}

#[test]
fn unknown_architectures_report_the_engine_mismatch_without_cpu_retries() {
    for (line, expected) in [
        (
            "llama_model_load: error loading model architecture: unknown model architecture: 'laguna'",
            "laguna",
        ),
        (
            "llama_model_load: error loading model architecture: unknown model architecture: 'future-model-family'",
            "future-model-family",
        ),
        (
            "gguf_init_from_reader: tensor 'output.weight' has invalid ggml type 142. should be in [0, 43)",
            "invalid ggml type 142",
        ),
        (
            "gguf_init_from_reader: tensor 'output_norm.weight' has offset 165015872, expected 174722688",
            "has offset 165015872, expected 174722688",
        ),
        (
            "llama_model_load: error loading model: missing tensor 'blk.32.nextn.eh_proj.weight'",
            "missing tensor 'blk.32.nextn.eh_proj.weight'",
        ),
        (
            "llama_model_load: error loading model: done_getting_tensors: wrong number of tensors; expected 851, got 843",
            "wrong number of tensors; expected 851, got 843",
        ),
    ] {
        let output = lines(line);
        let err = classify(SidecarBinary::Primary, &exited(Some(1), None), &output);
        assert_eq!(err.kind, AttemptFailure::Unsupported);
        assert!(err.message.contains(expected), "{}", err.message);
        assert!(err.message.contains("Update Lattice's model engine"));
        assert!(!err.message.contains("corrupt"));
        assert_eq!(
            next_attempt(
                Attempt {
                    binary: SidecarBinary::Primary,
                    gpu_offload: true
                },
                err.kind,
                true,
            ),
            None
        );
    }
}

#[test]
fn an_unsupported_model_is_the_only_startup_failure_that_condemns_the_file() {
    let unsupported = classify(
        SidecarBinary::Primary,
        &exited(Some(1), None),
        &lines("llama_model_load: error loading model architecture: unknown model architecture: 'laguna'"),
    );
    assert!(matches!(
        unsupported.into_llm_error(),
        LLMError::ModelUnsupported(m) if m.contains("laguna")
    ));

    // The machine, not the file: a readiness timeout, a kill under memory
    // pressure, and an allocation the loader could not make.
    for (end, output) in [
        (
            StartupEnd::TimedOut(TimeoutKind::Budget(120)),
            lines("llama_model_load: loading model tensors"),
        ),
        (
            exited(None, Some(SIGKILL)),
            lines("load_tensors: loading model"),
        ),
        (
            exited(Some(1), None),
            lines("llama_model_load: error loading model: unable to allocate Metal buffer"),
        ),
    ] {
        let err = classify(SidecarBinary::Primary, &end, &output);
        assert_ne!(err.kind, AttemptFailure::Unsupported, "{}", err.message);
        assert!(
            !matches!(err.into_llm_error(), LLMError::ModelUnsupported(_)),
            "{end:?}"
        );
    }
}

#[test]
fn gpu_backend_failures_are_classified_as_gpu_init() {
    let err = classify(
        SidecarBinary::Primary,
        &exited(None, Some(6)),
        &lines(VULKAN_DEVICE_LOST),
    );
    assert_eq!(err.kind, AttemptFailure::GpuInit);
    assert!(err.message.contains("GPU backend"));

    // Windows: abort() surfaces as STATUS_STACK_BUFFER_OVERRUN.
    let err = classify(
        SidecarBinary::Primary,
        &exited(Some(0xC000_0409_u32 as i32), None),
        &lines("ggml_vulkan: vkCreateInstance failed: ErrorIncompatibleDriver"),
    );
    assert_eq!(err.kind, AttemptFailure::GpuInit);
    assert!(
        err.message.contains("exit code 0xC0000409"),
        "{}",
        err.message
    );

    // A crash or hang before the model loader spoke happened in backend init.
    for end in [exited(None, Some(11)), TIMED_OUT] {
        let err = classify(SidecarBinary::Primary, &end, &lines(BUILD_BANNER));
        assert_eq!(err.kind, AttemptFailure::GpuInit, "{end:?}");
    }
}

/// Captured on an 8 GB RTX 4070 laptop starting a 9B model at its trained
/// 262,144 tokens: the backend came up, and the cache did not fit.
const VULKAN_KV_CACHE_OUT_OF_MEMORY: &str = "ggml_vulkan: Found 1 Vulkan devices:
load_tensors: loading model tensors, this can take a while...
ggml_vulkan: Device memory allocation of size 1073741824 failed.
ggml_vulkan: vk::Device::allocateMemory: ErrorOutOfDeviceMemory
0.09.015.731 E ggml_backend_buft_alloc_buffer_n_default: failed to allocate Vulkan1 buffer of size 1073741824
0.09.078.680 E llama_init_from_model: failed to initialize the context: failed to allocate buffer for kv cache";

#[test]
fn a_context_window_that_does_not_fit_is_out_of_memory_not_a_gpu_init_failure() {
    let output = lines(VULKAN_KV_CACHE_OUT_OF_MEMORY);
    for end in [exited(Some(1), None), exited(None, Some(6)), TIMED_OUT] {
        let err = classify(SidecarBinary::Primary, &end, &output);
        assert_eq!(err.kind, AttemptFailure::OutOfMemory, "{end:?}");
        assert!(
            err.message.starts_with(
                "lattice-llama-server ran out of memory loading the model at a context window of 262,144 tokens on the GPU."
            ),
            "{}",
            err.message
        );
        assert!(!err.message.contains("GPU backend"), "{}", err.message);
    }
}

#[test]
fn an_out_of_memory_failure_on_the_cpu_names_the_cpu_and_its_window() {
    let output = lines(
        "ggml_backend_cpu_buffer_type_alloc_buffer: failed to allocate buffer of size 8589934592
         llama_init_from_model: failed to initialize the context: failed to allocate buffer for kv cache",
    );
    let err = classify_at(
        SidecarBinary::Primary,
        &exited(Some(1), None),
        &output,
        65_536,
        false,
    );
    assert_eq!(err.kind, AttemptFailure::OutOfMemory);
    assert!(
        err.message.starts_with(
            "lattice-llama-server ran out of memory loading the model at a context window of 65,536 tokens on the CPU."
        ),
        "{}",
        err.message
    );
}

#[test]
fn running_out_of_memory_is_retried_on_the_cpu_and_the_cpu_attempt_is_the_last() {
    for bundled in [true, false] {
        assert_eq!(
            next_attempt(GPU, AttemptFailure::OutOfMemory, bundled),
            Some(PRIMARY_CPU)
        );
        assert_eq!(
            next_attempt(PRIMARY_CPU, AttemptFailure::OutOfMemory, bundled),
            None
        );
    }
}

#[test]
fn failures_after_model_load_began_are_startup_failures() {
    let mut output = lines(BUILD_BANNER);
    output.push("llama_model_loader: loaded meta data with 30 key-value pairs".to_string());
    for end in [
        exited(None, Some(11)),
        exited(None, Some(SIGKILL)),
        TIMED_OUT,
        StartupEnd::StreamClosed,
        StartupEnd::EventError("wait failed".to_string()),
    ] {
        let err = classify(SidecarBinary::Primary, &end, &output);
        assert_eq!(err.kind, AttemptFailure::Startup, "{end:?}");
    }
    // An orderly non-zero exit is not a crash, banner or not.
    let err = classify(SidecarBinary::Primary, &exited(Some(1), None), &[]);
    assert_eq!(err.kind, AttemptFailure::Startup);
    assert!(err.message.contains("exit code 1"));
}

#[test]
fn normal_vulkan_banner_is_not_a_gpu_failure() {
    let banner = lines(
        "ggml_vulkan: Found 1 Vulkan devices:\n\
         ggml_vulkan: 0 = NVIDIA GeForce RTX 3060 (NVIDIA) | uma: 0 | fp16: 1 | bf16: 0 | warp: 32 | shared memory: 0 | int dot: 1 | matrix cores: KHR_coopmat\n\
         ggml_metal_device_init: GPU name:   MTL0 (Apple M3 Max)",
    );
    assert!(!looks_like_gpu_failure(&banner));
    assert!(!looks_like_gpu_failure(&lines(CORRUPT_MODEL)));
}

#[test]
fn spawn_failures_are_binary_unusable_and_name_the_path() {
    let not_found = std::io::Error::from(std::io::ErrorKind::NotFound);
    let err = spawn_failure(SidecarBinary::Cpu, &not_found);
    assert_eq!(err.kind, BROKEN);
    let expected = resolved_sidecar_path(SidecarBinary::Cpu);
    assert!(
        err.message.starts_with(&format!(
            "The bundled lattice-llama-server-cpu can't run on this machine: {} does not exist. \
             Reinstall Lattice",
            expected.display()
        )),
        "{}",
        err.message
    );
    assert!(matches!(
        err.into_llm_error(),
        LLMError::SidecarBinaryUnusable(_)
    ));

    let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    let err = spawn_failure(SidecarBinary::Primary, &denied);
    assert_eq!(err.kind, BROKEN);
    assert!(err.message.contains("can't run on this machine: starting "));
    // The two properties worth holding: the message names the exact file we
    // tried to start, and it passes the OS's own explanation through. The
    // wording of that explanation is the OS's business — POSIX says
    // "permission denied" where Windows says "Access is denied. (os error
    // 5)" — so it is asserted against the error's own `Display`, never
    // spelled out here. Likewise the path is taken from
    // `resolved_sidecar_path`, so the `.exe` suffix Windows adds is part of
    // the expectation instead of breaking it.
    let expected = resolved_sidecar_path(SidecarBinary::Primary);
    assert!(
        err.message
            .contains(&format!("starting {} failed: {denied}", expected.display())),
        "{}",
        err.message
    );
}

#[test]
fn resolved_sidecar_path_is_the_installed_name_next_to_the_executable() {
    let exe_dir = std::env::current_exe()
        .expect("current exe")
        .parent()
        .expect("exe dir")
        .to_path_buf();
    let canonical =
        |path: &std::path::Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    for (binary, name) in [
        (
            SidecarBinary::Primary,
            format!("lattice-llama-server{suffix}"),
        ),
        (
            SidecarBinary::Cpu,
            format!("lattice-llama-server-cpu{suffix}"),
        ),
    ] {
        let path = resolved_sidecar_path(binary);
        assert_eq!(path.file_name(), Some(std::ffi::OsStr::new(name.as_str())));
        // Compare the directories canonically rather than as strings: the
        // production side resolves symlinks (and on macOS `/var` really is
        // a symlink to `/private/var`), so two correct answers can be
        // spelled differently. Canonicalising both sides asks the only
        // question the test cares about — is this the *same* directory the
        // test binary is in.
        assert_eq!(
            canonical(path.parent().expect("sidecar dir")),
            canonical(&exe_dir),
            "{}",
            path.display()
        );
        // ...and the spelling handed onward stays fit to show a user, i.e.
        // not the `\\?\D:\…` form canonicalisation returns on Windows.
        assert!(
            !path.to_string_lossy().starts_with(r"\\?\"),
            "{}",
            path.display()
        );
    }
}

#[test]
fn debug_sidecar_fallback_uses_staged_binary_only_when_installed_copy_is_missing_and_staged_is_non_empty(
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let beside = dir.path().join("lattice-llama-server");
    let staged = dir.path().join("lattice-llama-server-aarch64-apple-darwin");

    // Empty placeholder is ignored so error messages still name the expected installed path.
    std::fs::write(&staged, b"").expect("empty staged");
    assert_eq!(
        config::resolve_installed_path(beside.clone(), Some(staged.clone())),
        beside
    );

    // Non-empty staged binary is used when the copy beside the executable is absent.
    std::fs::write(&staged, b"ELF").expect("non-empty staged");
    assert_eq!(
        config::resolve_installed_path(beside.clone(), Some(staged.clone())),
        staged
    );

    // Once the installed copy exists beside the executable, it always wins.
    std::fs::write(&beside, b"ELF").expect("installed copy");
    assert_eq!(
        config::resolve_installed_path(beside.clone(), Some(staged)),
        beside
    );
}

const GPU: Attempt = Attempt {
    binary: SidecarBinary::Primary,
    gpu_offload: true,
};
const PRIMARY_CPU: Attempt = Attempt {
    binary: SidecarBinary::Primary,
    gpu_offload: false,
};
const CPU_BUILD: Attempt = Attempt {
    binary: SidecarBinary::Cpu,
    gpu_offload: false,
};

#[test]
fn fallback_policy_with_cpu_build_bundled() {
    use AttemptFailure::*;
    let table = [
        (GPU, BROKEN, Some(CPU_BUILD)),
        (GPU, GpuInit, Some(PRIMARY_CPU)),
        (GPU, Startup, Some(PRIMARY_CPU)),
        // A port collision is retried by the caller, not degraded here.
        (GPU, Retry, None),
        (GPU, Fatal, None),
        (PRIMARY_CPU, BROKEN, Some(CPU_BUILD)),
        (PRIMARY_CPU, GpuInit, Some(CPU_BUILD)),
        (PRIMARY_CPU, Startup, None),
        (PRIMARY_CPU, Retry, None),
        (PRIMARY_CPU, Fatal, None),
        (CPU_BUILD, BROKEN, None),
        (CPU_BUILD, GpuInit, None),
        (CPU_BUILD, Startup, None),
        (CPU_BUILD, Retry, None),
        (CPU_BUILD, Fatal, None),
    ];
    for (failed, failure, expected) in table {
        assert_eq!(
            next_attempt(failed, failure, true),
            expected,
            "{failed:?} / {failure:?}"
        );
    }
}

#[test]
fn fallback_policy_without_cpu_build() {
    use AttemptFailure::*;
    let table = [
        // No same-binary retry for a binary that cannot run.
        (GPU, BROKEN, None),
        (GPU, GpuInit, Some(PRIMARY_CPU)),
        (GPU, Startup, Some(PRIMARY_CPU)),
        (GPU, Retry, None),
        (GPU, Fatal, None),
        (PRIMARY_CPU, BROKEN, None),
        (PRIMARY_CPU, GpuInit, None),
        (PRIMARY_CPU, Startup, None),
        (PRIMARY_CPU, Retry, None),
        (PRIMARY_CPU, Fatal, None),
    ];
    for (failed, failure, expected) in table {
        assert_eq!(
            next_attempt(failed, failure, false),
            expected,
            "{failed:?} / {failure:?}"
        );
    }
}

#[test]
fn fallback_chain_always_terminates_without_repeating() {
    use AttemptFailure::*;
    let failures = [BROKEN, GpuInit, OutOfMemory, Startup, Retry, Fatal];
    for bundled in [true, false] {
        for start in [GPU, PRIMARY_CPU] {
            // Every sequence of failures, three deep (the longest chain).
            for a in failures {
                for b in failures {
                    for c in failures {
                        let mut seen = vec![start];
                        let mut current = start;
                        for failure in [a, b, c] {
                            match next_attempt(current, failure, bundled) {
                                Some(next) => {
                                    assert!(!seen.contains(&next), "repeat of {next:?}");
                                    seen.push(next);
                                    current = next;
                                }
                                None => break,
                            }
                        }
                        assert!(seen.len() <= 3);
                        if !bundled {
                            assert!(!seen.contains(&CPU_BUILD));
                        }
                    }
                }
            }
        }
    }
}

fn attempt_error(kind: AttemptFailure, message: &str) -> AttemptError {
    AttemptError {
        kind,
        message: message.to_string(),
    }
}

#[test]
fn reported_error_prefers_binary_unusable_and_summarizes_the_rest() {
    let err = reported_error(vec![
        (
            GPU,
            attempt_error(AttemptFailure::GpuInit, "llama-server crashed\n\noutput"),
        ),
        (
            PRIMARY_CPU,
            attempt_error(AttemptFailure::GpuInit, "llama-server crashed again"),
        ),
        (
            CPU_BUILD,
            attempt_error(
                AttemptFailure::BinaryUnusable(UnusableReason::UnsupportedCpu),
                "The bundled lattice-llama-server-cpu can't run on this machine: AVX2",
            ),
        ),
    ]);
    let message = match err {
        LLMError::SidecarBinaryUnusable(message) => message,
        other => panic!("expected SidecarBinaryUnusable, got {other:?}"),
    };
    assert!(message.starts_with("The bundled lattice-llama-server-cpu can't run"));
    assert!(message.contains("\n- lattice-llama-server (gpu): llama-server crashed\n"));
    assert!(message.ends_with("\n- lattice-llama-server (cpu): llama-server crashed again"));
    assert!(
        !message.contains("output"),
        "only first lines are summarized"
    );
}

#[test]
fn reported_error_falls_back_to_the_requested_configuration() {
    let err = reported_error(vec![
        (GPU, attempt_error(AttemptFailure::Startup, "first")),
        (
            PRIMARY_CPU,
            attempt_error(AttemptFailure::Startup, "second"),
        ),
    ]);
    assert!(
        matches!(&err, LLMError::GenerationFailed(m) if m.starts_with("first\n\nOther startup attempts:"))
    );

    let single = reported_error(vec![(
        GPU,
        attempt_error(AttemptFailure::Fatal, "no model"),
    )]);
    assert!(matches!(&single, LLMError::Other(m) if m == "no model"));

    assert!(matches!(reported_error(Vec::new()), LLMError::Other(_)));
}

#[test]
fn output_tail_is_bounded_by_lines_and_bytes() {
    let mut tail = OutputTail::default();
    for i in 0..100 {
        tail.push(&format!("line {i}"));
    }
    let lines = tail.snapshot();
    assert_eq!(lines.len(), OUTPUT_TAIL_MAX_LINES);
    assert_eq!(lines.last().map(String::as_str), Some("line 99"));

    let mut tail = OutputTail::default();
    let long = "x".repeat(OUTPUT_LINE_MAX_BYTES * 3);
    for _ in 0..10 {
        tail.push(&long);
    }
    let lines = tail.snapshot();
    assert!(lines.iter().all(|l| l.len() == OUTPUT_LINE_MAX_BYTES));
    assert!(lines.iter().map(String::len).sum::<usize>() <= OUTPUT_TAIL_MAX_BYTES);
    assert_eq!(tail.bytes, lines.iter().map(String::len).sum::<usize>());
}

#[test]
fn render_tail_keeps_the_last_lines() {
    assert_eq!(render_tail(&[]), "");
    assert_eq!(render_tail(&lines("\n  \n")), "");
    let output: Vec<String> = (0..20).map(|i| format!("line {i}")).collect();
    let rendered = render_tail(&output);
    assert!(rendered.starts_with("\n\nllama-server output (last 12 lines):\n  line 8\n"));
    assert!(rendered.ends_with("\n  line 19"));
    assert!(!rendered.contains("line 7\n"));
}

#[test]
fn describe_exit_formats_ntstatus_as_hex() {
    assert_eq!(
        describe_exit(Some(0xC000_0135_u32 as i32), None),
        "exit code 0xC0000135"
    );
    assert_eq!(describe_exit(Some(1), None), "exit code 1");
    assert_eq!(describe_exit(None, Some(6)), "signal 6");
    assert_eq!(describe_exit(None, None), "no exit status");
}

#[test]
fn bundled_binaries_follow_the_platform() {
    let bundled = SidecarBinary::bundled();
    assert_eq!(bundled.first(), Some(&SidecarBinary::Primary));
    assert_eq!(
        bundled.contains(&SidecarBinary::Cpu),
        cfg!(any(target_os = "windows", target_os = "linux"))
    );
    assert_eq!(SidecarBinary::Primary.label(), SIDECAR_BIN);
    assert_eq!(SidecarBinary::Cpu.label(), SIDECAR_CPU_BIN);
}

/// `externalBin` file stems in a Tauri config (target triple is added
/// by Tauri at build time, so the configured entry has none).
fn external_bin_stems(file: &str) -> Vec<String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    let json: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|err| panic!("parse {}: {err}", path.display()));
    json["bundle"]["externalBin"]
        .as_array()
        .unwrap_or_else(|| panic!("{file} has no bundle.externalBin array"))
        .iter()
        .map(|entry| {
            let entry = entry.as_str().expect("externalBin entries are strings");
            std::path::Path::new(entry)
                .file_name()
                .and_then(|name| name.to_str())
                .expect("externalBin entry has a file name")
                .to_string()
        })
        .collect()
}

/// The spawn names must be the installed stems of what the bundle
/// ships, per platform: the primary build everywhere (the base config
/// is what macOS uses), the CPU build on Windows and Linux, matching
/// `SidecarBinary::CPU_BUILD_BUNDLED`.
#[test]
fn sidecar_names_match_the_bundle_configuration() {
    assert_eq!(external_bin_stems("tauri.conf.json"), [SIDECAR_BIN]);
    for platform_conf in ["tauri.windows.conf.json", "tauri.linux.conf.json"] {
        assert_eq!(
            external_bin_stems(platform_conf),
            [SIDECAR_BIN, SIDECAR_CPU_BIN],
            "{platform_conf}"
        );
    }
}

#[tokio::test]
async fn an_empty_registry_has_nothing_to_stop_however_often_it_is_swept() {
    let registry = SidecarRegistry::new();
    assert_eq!(registry.live_count(), 0);
    for _ in 0..2 {
        assert_eq!(registry.kill_all_and_wait(Duration::from_secs(2)).await, 0);
    }
    assert_eq!(registry.live_count(), 0);
}

#[tokio::test]
async fn registry_shutdown_closes_the_same_gate_used_for_registration() {
    let registry = SidecarRegistry::new();
    let mut registrations = 0usize;
    assert_eq!(registry.with_open_entries(|_| registrations += 1), Some(()));
    assert_eq!(registrations, 1);

    registry.kill_all_and_wait(Duration::from_secs(2)).await;
    assert_eq!(
        registry.with_open_entries(|_| registrations += 1),
        None,
        "registration closure must not run after shutdown closes admission"
    );
    assert_eq!(registrations, 1);
}

#[tokio::test]
async fn a_released_server_is_waited_for_until_its_process_has_exited() {
    let (server, kill, exited) = SidecarHandle::with_test_signals();
    let exit = server.exit().expect("it is running");
    drop(server);
    kill.notified().await;

    let wait = exit.after_release();
    tokio::pin!(wait);
    assert!(futures::poll!(&mut wait).is_pending());
    exited.send(true).expect("the exit is being waited for");
    wait.await;
}

#[tokio::test]
async fn a_server_somebody_still_uses_is_not_waited_for() {
    let (server, _kill, _exited) = SidecarHandle::with_test_signals();
    let exit = server.exit().expect("it is running");

    exit.after_release().await;

    assert!(server.is_running(), "waiting never stops a server");
}

#[tokio::test]
async fn a_stopped_server_has_no_exit_left_to_wait_for() {
    let (server, _kill, _exited) = SidecarHandle::with_test_signals();
    server.stop();
    assert!(server.exit().is_none());
}

#[test]
fn bounded_probe_output_preserves_line_delimiters_and_caps_both_streams() {
    let mut stdout = Vec::new();
    let mut total = 0;
    assert!(append_probe_line(
        &mut stdout,
        b"Available devices:",
        &mut total
    ));
    assert!(append_probe_line(
        &mut stdout,
        b"  CUDA0: GPU (10 MiB, 9 MiB free)",
        &mut total
    ));
    assert_eq!(
        String::from_utf8(stdout).unwrap(),
        "Available devices:\n  CUDA0: GPU (10 MiB, 9 MiB free)\n"
    );

    let mut other_stream = Vec::new();
    let remaining = PROBE_OUTPUT_MAX_BYTES - total;
    assert!(!append_probe_line(
        &mut other_stream,
        &vec![b'x'; remaining],
        &mut total
    ));
    assert!(other_stream.is_empty());
    assert_eq!(
        total,
        "Available devices:\n  CUDA0: GPU (10 MiB, 9 MiB free)\n".len()
    );
}

/// Nothing listens on this port, so `/health` never answers and the
/// startup phase is the only thing that can resolve the wait.
const DEAD_ENDPOINT: &str = "http://127.0.0.1:18987";

async fn wait(phase: watch::Receiver<StartupPhase>) -> Result<(), StartupEnd> {
    let signals = StartupSignals::default();
    await_ready(
        phase,
        DEAD_ENDPOINT,
        "token",
        &signals,
        Instant::now() + Duration::from_secs(30),
    )
    .await
}

/// When the listening log line fires, `await_ready` immediately probes `/health`
/// and waits until `/health` responds `200 OK` (not `503 Loading`), rather than
/// returning early while weights are still loading.
#[tokio::test]
async fn await_ready_verifies_health_after_listening_line() {
    use wiremock::{
        matchers::{method, path},
        Mock, MockServer, ResponseTemplate,
    };

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/health"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/health"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1..)
        .mount(&server)
        .await;

    let (_tx, phase) = watch::channel(StartupPhase::Listening);
    let signals = StartupSignals::default();
    let result = await_ready(
        phase,
        &server.uri(),
        "token",
        &signals,
        Instant::now() + Duration::from_secs(5),
    )
    .await;
    assert!(result.is_ok(), "{result:?}");
    let hits = server.received_requests().await.expect("requests").len();
    assert!(
        hits >= 2,
        "must poll past initial 503 after listening line; got {hits} /health probe(s)"
    );
}

/// A server that listens while it loads its weights and then dies, as one
/// that runs out of memory does, fails the start at once and keeps what it
/// printed on the way down.
#[tokio::test]
async fn a_sidecar_that_dies_after_the_listening_line_fails_the_start() {
    use wiremock::{matchers::path, Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(path("/health"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;

    let DrainHarness {
        tx,
        phase,
        tail,
        signals,
        background: _background,
        ..
    } = drain_harness();
    let endpoint = server.uri();
    let start = await_ready(
        phase,
        &endpoint,
        "token",
        &signals,
        Instant::now() + Duration::from_secs(30),
    );
    let die = async {
        for line in B8981_STARTUP {
            send(&tx, stderr(line)).await;
        }
        while server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        send(&tx, stderr("ggml_metal: error: Insufficient Memory")).await;
        send(
            &tx,
            ServerEvent::Terminated(ExitReport {
                code: None,
                signal: Some(9),
            }),
        )
        .await;
    };
    let (ended, ()) =
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(start, die) })
            .await
            .expect("the exit ends the wait, not a timeout");
    assert_eq!(
        ended,
        Err(StartupEnd::Exited {
            code: None,
            signal: Some(9)
        })
    );
    assert!(
        tail.lock()
            .snapshot()
            .iter()
            .any(|line| line.contains("Insufficient Memory")),
        "output after the listening line reaches the error report"
    );
}

/// Whatever holds the port may answer `/health` for a server that already
/// exited because it could not bind it.
#[tokio::test]
async fn a_healthy_answer_does_not_outrank_an_exit() {
    use wiremock::{matchers::path, Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(path("/health"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let end = StartupEnd::Exited {
        code: Some(1),
        signal: None,
    };
    let (_tx, phase) = watch::channel(StartupPhase::Ended(end.clone()));
    let signals = StartupSignals::default();
    let ended = await_ready(
        phase,
        &server.uri(),
        "token",
        &signals,
        Instant::now() + Duration::from_secs(5),
    )
    .await;
    assert_eq!(ended, Err(end));
}

#[tokio::test]
async fn await_ready_handles_dropped_sender() {
    let (tx, phase) = watch::channel(StartupPhase::Starting);
    drop(tx);
    assert_eq!(wait(phase).await, Err(StartupEnd::MonitorGone));
}

/// The whole start is bounded once, not once per fallback attempt: a
/// deadline already in the past ends the wait immediately.
#[tokio::test]
async fn await_ready_stops_at_the_shared_budget() {
    let (_tx, phase) = watch::channel(StartupPhase::Starting);
    let signals = StartupSignals::default();
    let end = await_ready(phase, DEAD_ENDPOINT, "token", &signals, Instant::now()).await;
    assert!(
        matches!(end, Err(StartupEnd::TimedOut(TimeoutKind::Budget(_)))),
        "{end:?}"
    );
}

/// The pinned b8981 startup, captured from the bundled macOS binary:
/// every line on stderr, nothing on stdout.
const B8981_STARTUP: &[&str] = &[
    "main: model loaded",
    "main: server is listening on http://127.0.0.1:18099",
    "main: starting the main loop...",
];

struct DrainHarness {
    tx: tokio::sync::mpsc::Sender<ServerEvent>,
    phase: watch::Receiver<StartupPhase>,
    tail: Arc<SyncMutex<OutputTail>>,
    signals: Arc<StartupSignals>,
    child: Arc<SyncMutex<Option<ServerProcess>>>,
    background: lattice_core::shared::runtime::background::BackgroundTasks,
}

/// The drain takes a `Receiver<ServerEvent>`, so a test can play a
/// sidecar's whole life through a channel — no binary, no process.
fn drain_harness() -> DrainHarness {
    let (tx, rx) = tokio::sync::mpsc::channel(32);
    let tail = Arc::new(SyncMutex::new(OutputTail::default()));
    let signals = Arc::new(StartupSignals::default());
    let child = Arc::new(SyncMutex::new(None));
    let background = lattice_core::shared::runtime::background::BackgroundTasks::default();
    let phase = spawn_event_drain(
        &background,
        rx,
        DEAD_ENDPOINT.to_string(),
        Arc::clone(&child),
        Arc::clone(&tail),
        Arc::clone(&signals),
    );
    DrainHarness {
        tx,
        phase,
        tail,
        signals,
        child,
        background,
    }
}

async fn send(tx: &tokio::sync::mpsc::Sender<ServerEvent>, event: ServerEvent) {
    tx.send(event).await.expect("drain is listening");
}

fn stderr(line: &str) -> ServerEvent {
    ServerEvent::Stderr(line.as_bytes().to_vec())
}

/// Plays a sidecar that came up, was handed over as ready, and then exited,
/// until its drain is done. Returns its child slot.
async fn exit_once_ready(harness: DrainHarness) -> Arc<SyncMutex<Option<ServerProcess>>> {
    let DrainHarness {
        tx,
        phase,
        background,
        child,
        ..
    } = harness;
    for line in B8981_STARTUP {
        send(&tx, stderr(line)).await;
    }
    drop(phase);
    send(
        &tx,
        ServerEvent::Terminated(ExitReport {
            code: Some(1),
            signal: None,
        }),
    )
    .await;
    drop(tx);
    background.close();
    tokio::time::timeout(Duration::from_secs(2), background.wait())
        .await
        .expect("drain finished within 2 s");
    child
}

#[tokio::test]
async fn a_sidecar_we_stopped_is_not_logged_as_an_unexpected_exit() {
    let logs = lattice_core::shared::testing::logs::capture_logs(tracing::Level::WARN);
    exit_once_ready(drain_harness()).await;
    assert!(
        !logs.text().contains("terminated unexpectedly"),
        "a sidecar whose slot stop() or the exit sweep already emptied was stopped on purpose: {}",
        logs.text()
    );
}

#[tokio::test]
async fn a_sidecar_that_dies_on_its_own_is_logged_as_an_unexpected_exit() {
    let logs = lattice_core::shared::testing::logs::capture_logs(tracing::Level::WARN);
    let harness = drain_harness();
    *harness.child.lock() = Some(ServerProcess::detached());
    let child = exit_once_ready(harness).await;
    assert!(
        logs.text().contains("terminated unexpectedly"),
        "a sidecar still in its slot died on its own: {}",
        logs.text()
    );
    assert!(
        child.lock().is_none(),
        "the drain clears the dead sidecar's slot"
    );
}

async fn startup_end(harness: DrainHarness) -> StartupEnd {
    let DrainHarness { tx, mut phase, .. } = harness;
    drop(tx);
    let ended = tokio::time::timeout(
        Duration::from_secs(2),
        phase.wait_for(|phase| matches!(phase, StartupPhase::Ended(_))),
    )
    .await
    .expect("drain reported within 2 s")
    .expect("drain did not drop the sender");
    match &*ended {
        StartupPhase::Ended(end) => end.clone(),
        phase => unreachable!("waited for an end, got {phase:?}"),
    }
}

async fn listening(phase: &mut watch::Receiver<StartupPhase>) {
    tokio::time::timeout(
        Duration::from_secs(2),
        phase.wait_for(|phase| *phase == StartupPhase::Listening),
    )
    .await
    .expect("listening within 2 s")
    .expect("drain did not drop the sender");
}

#[tokio::test]
async fn drain_reports_listening_on_the_real_b8981_startup_log() {
    let mut harness = drain_harness();
    for line in B8981_STARTUP {
        send(&harness.tx, stderr(line)).await;
    }
    listening(&mut harness.phase).await;

    let facts = harness.signals.facts();
    assert!(
        facts.model_loader,
        "`main: model loaded` is loader progress"
    );
    assert!(!facts.gpu_failure && !facts.bind_failure);
    assert!(harness
        .tail
        .lock()
        .snapshot()
        .iter()
        .any(|line| line.contains(READY_NEEDLE)));
}

#[tokio::test]
async fn drain_reports_listening_on_semver_engine_startup() {
    let mut harness = drain_harness();
    send(
        &harness.tx,
        stderr("I srv llama_server: listening on http://127.0.0.1:18099"),
    )
    .await;
    listening(&mut harness.phase).await;
}

#[tokio::test]
async fn drain_reports_an_exit_before_readiness_and_keeps_the_bind_signal() {
    let harness = drain_harness();
    send(
        &harness.tx,
        stderr("couldn't bind HTTP server socket, hostname: 127.0.0.1, port: 18099"),
    )
    .await;
    send(
        &harness.tx,
        ServerEvent::Terminated(ExitReport {
            code: Some(1),
            signal: None,
        }),
    )
    .await;
    let tail = Arc::clone(&harness.tail);
    let signals = Arc::clone(&harness.signals);
    let end = startup_end(harness).await;
    assert_eq!(
        end,
        StartupEnd::Exited {
            code: Some(1),
            signal: None
        }
    );
    // A port collision retries the same configuration rather than degrading to
    // CPU-only.
    let err = startup_failure(
        SidecarBinary::Primary,
        &end,
        &tail.lock().snapshot(),
        signals.facts(),
        262_144,
        true,
    );
    assert_eq!(err.kind, AttemptFailure::Retry);
}

#[tokio::test]
async fn drain_reports_a_closed_stream_before_readiness() {
    let harness = drain_harness();
    send(&harness.tx, stderr("build: 8981 (deadbee) with clang")).await;
    assert_eq!(startup_end(harness).await, StartupEnd::StreamClosed);
}

#[tokio::test]
async fn drain_reports_an_error_event_before_readiness() {
    let harness = drain_harness();
    send(&harness.tx, ServerEvent::Error("pipe closed".to_string())).await;
    assert_eq!(
        startup_end(harness).await,
        StartupEnd::EventError("pipe closed".to_string())
    );
}

/// A sticky signal survives the tail rolling over: a big model prints dozens
/// of `load_tensors:` lines after the loader banner.
#[tokio::test]
async fn drain_keeps_startup_signals_after_the_tail_rolls_over() {
    let harness = drain_harness();
    send(&harness.tx, stderr("llama_model_loader: loaded meta data")).await;
    for i in 0..(OUTPUT_TAIL_MAX_LINES * 2) {
        send(&harness.tx, stderr(&format!("load_tensors: layer {i}"))).await;
    }
    send(&harness.tx, stderr("done")).await;
    let signals = Arc::clone(&harness.signals);
    let tail = Arc::clone(&harness.tail);
    let _ = startup_end(harness).await;
    assert!(signals.facts().model_loader);
    assert!(
        !tail
            .lock()
            .snapshot()
            .iter()
            .any(|line| line.contains("llama_model_loader")),
        "the banner has rolled out of the tail, as it does in production"
    );
}

/// The test that would have caught a readiness needle three llama.cpp
/// releases out of date: a binary is shipped that never prints it.
#[test]
fn ready_needle_is_present_in_every_bundled_binary() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("binaries");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return; // no binaries fetched on this machine
    };
    let mut checked = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let is_sidecar = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(SIDECAR_BIN));
        if !is_sidecar || !path.is_file() {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        // A Git LFS pointer or placeholder is not a binary to judge.
        if bytes.len() < 1_000_000 {
            continue;
        }
        assert!(
            bytes
                .windows(READY_NEEDLE.len())
                .any(|window| window == READY_NEEDLE.as_bytes()),
            "{} does not contain the readiness needle {READY_NEEDLE:?}; \
             update the log fast path for this engine (HTTP health remains authoritative)",
            path.display()
        );
        checked += 1;
    }
    tracing::debug!(checked, "checked bundled binaries for the readiness needle");
}

#[test]
fn build_server_args_includes_required_flags() {
    let cfg = SidecarConfig::for_model(PathBuf::from("/models/llama.gguf"));
    let args = build_server_args(&cfg, 12345);

    assert!(args.iter().any(|a| a == "-m"));
    assert!(args.iter().any(|a| a == "/models/llama.gguf"));
    assert!(args.iter().any(|a| a == "--port"));
    assert!(args.iter().any(|a| a == "12345"));
    assert!(args.iter().any(|a| a == "--host"));
    assert!(args.iter().any(|a| a == "127.0.0.1"));
    assert!(args.iter().any(|a| a == "-ngl"));
    assert!(args
        .iter()
        .any(|a| a == &config::ALL_GPU_LAYERS.to_string()));
    assert!(args.iter().any(|a| a == "--jinja"));
    assert!(
        flag_value(&args, "--device").is_none(),
        "GPU-offloaded chat server does not pass --device"
    );

    let cpu_args = build_server_args(&cfg.without_gpu_offload(), 12345);
    assert_eq!(flag_value(&cpu_args, "-ngl"), Some("0"));
    assert_eq!(
        flag_value(&cpu_args, "--device"),
        Some("none"),
        "CPU fallback chat server disables GPU devices so no Vulkan/GPU scratch is allocated"
    );
}

#[test]
fn build_server_args_enables_flash_attention_with_kv_cache_quantization() {
    let cfg = SidecarConfig {
        kv_cache_quantization: true,
        ..SidecarConfig::for_model(PathBuf::from("/models/llama.gguf"))
    };
    let args = build_server_args(&cfg, 12345);
    assert_eq!(flag_value(&args, "-fa"), Some("auto"));
    assert_eq!(flag_value(&args, "-ctk"), Some("q8_0"));
    assert_eq!(flag_value(&args, "-ctv"), Some("q8_0"));
}

#[test]
fn footprint_of_sums_all_sibling_shards_for_split_gguf() {
    let dir = tempfile::tempdir().unwrap();
    let shard1 = dir.path().join("Llama-405B-Q4_K_M-00001-of-00003.gguf");
    let shard2 = dir.path().join("Llama-405B-Q4_K_M-00002-of-00003.gguf");
    let shard3 = dir.path().join("Llama-405B-Q4_K_M-00003-of-00003.gguf");
    std::fs::write(&shard1, vec![0u8; 1024]).unwrap();
    std::fs::write(&shard2, vec![0u8; 2048]).unwrap();
    std::fs::write(&shard3, vec![0u8; 4096]).unwrap();

    let fp = config::footprint_of(&shard1, 4096, ServerBuffers::chat(false));
    assert_eq!(fp.weights, 1024 + 2048 + 4096);
}

/// An unauthenticated loopback port is reachable from every other process
/// on the machine, browsers included, and the bundled web UI is an HTML
/// surface we never meant to serve. The key authenticates the port, so it
/// must not travel in argv, where `ps` hands it to those same processes.
fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|arg| arg == flag)
        .and_then(|at| args.get(at + 1))
        .map(String::as_str)
}

/// A hybrid model rolls back to its last checkpoint on any prefix change; at
/// the server's default spacing that was the start of an 8k prompt.
#[test]
fn build_server_args_checkpoint_the_prompt_cache_every_thousand_tokens() {
    let args = build_server_args(
        &SidecarConfig::for_model(PathBuf::from("/models/qwen.gguf")),
        12345,
    );
    assert_eq!(flag_value(&args, "--ctx-checkpoints"), Some("8"));
    assert_eq!(flag_value(&args, "--checkpoint-min-step"), Some("1024"));
    assert!(
        !args.iter().any(|a| a == "-fa"),
        "flash attention is already the server's default"
    );
}

/// Past 8k tokens the spacing grows with the window, so the server's fixed
/// number of checkpoints still spans it.
#[test]
fn checkpoint_min_step_scales_with_context_size_above_floor() {
    for (context_size, step) in [
        (0, "1024"),
        (8_192, "1024"),
        (32_768, "4096"),
        (131_072, "16384"),
        (262_144, "32768"),
    ] {
        let config = SidecarConfig {
            context_size,
            ..SidecarConfig::for_model(PathBuf::from("/models/qwen.gguf"))
        };
        let args = build_server_args(&config, 12345);
        assert_eq!(
            flag_value(&args, "--checkpoint-min-step"),
            Some(step),
            "context size {context_size}"
        );
    }
}

/// MTP drafting needs both the user's opt-in and a GGUF with the head, and
/// forces a single slot; every other combination launches as before.
#[test]
fn build_server_args_draft_with_mtp_only_when_asked_and_able() {
    let base = SidecarConfig::for_model(PathBuf::from("/models/qwen-mtp.gguf"));
    let combinations = [
        (false, SpeculativeDecoding::Off, None),
        (true, SpeculativeDecoding::Off, None),
        (false, SpeculativeDecoding::MtpDraft { n_max: 4 }, None),
        (true, SpeculativeDecoding::MtpDraft { n_max: 4 }, Some("4")),
    ];
    for (mtp_capable, speculative_decoding, drafted) in combinations {
        let config = SidecarConfig {
            mtp_capable,
            speculative_decoding,
            ..base.clone()
        };
        let args = build_server_args(&config, 12345);
        let case = format!("{mtp_capable} {speculative_decoding:?}");
        assert_eq!(flag_value(&args, "--spec-draft-n-max"), drafted, "{case}");
        match drafted {
            Some(_) => {
                assert_eq!(
                    flag_value(&args, "--spec-type"),
                    Some("draft-mtp"),
                    "{case}"
                );
                assert_eq!(flag_value(&args, "-np"), Some("1"), "{case}");
            }
            None => {
                assert!(flag_value(&args, "--spec-type").is_none(), "{case}");
                assert!(
                    flag_value(&args, "-np").is_none(),
                    "the server keeps its own slot count: {case}"
                );
            }
        }
    }
    // A CPU fallback is the same model, so it drafts the same way.
    let drafting = SidecarConfig {
        mtp_capable: true,
        speculative_decoding: SpeculativeDecoding::MtpDraft { n_max: 2 },
        ..base
    };
    assert_eq!(drafting.without_gpu_offload().mtp_draft(), Some(2));
}

#[test]
fn build_server_args_drop_the_web_ui_and_keep_the_key_out_of_argv() {
    let cfg = SidecarConfig::for_model(PathBuf::from("/models/llama.gguf"));
    let args = build_server_args(&cfg, 12345);

    assert!(args.iter().any(|a| a == "--no-webui"));
    assert!(
        !args.iter().any(|a| a == "--api-key"),
        "the key belongs in LLAMA_API_KEY, not on the command line"
    );
}

use super::config::{footprint_from, hint_for, memory_room};
use crate::features::llm::engine::gguf_metadata::GgufModelInfo;
use lattice_core::domain::models::fit::{Footprint, ServerBuffers, FIT_TARGET_BYTES};
use lattice_core::domain::models::fit::{ModelShape, PerLayer};

const GIB: u64 = 1024 * 1024 * 1024;

/// Ornith-1.5-9B Q4_K_M as its header reads: Qwen 3.5 9B's 32 layers plus one
/// multi-token-prediction block, one layer in four attending to the whole
/// window, and a 248,320-token vocabulary.
fn ornith_9b() -> GgufModelInfo {
    GgufModelInfo {
        architecture: Some("qwen35".into()),
        trained_context_length: Some(262_144),
        shape: ModelShape {
            block_count: Some(33),
            nextn_predict_layers: Some(1),
            full_attention_interval: Some(4),
            head_count_kv: Some(4.into()),
            head_count: Some(16.into()),
            key_length: Some(256),
            value_length: Some(256),
            embedding_length: Some(4096),
            feed_forward_length: Some(12_288),
            ssm_conv_kernel: Some(4),
            ssm_state_size: Some(128),
            ssm_group_count: Some(16),
            ssm_inner_size: Some(4096),
            ..Default::default()
        },
        ..Default::default()
    }
}

const ORNITH_9B_BYTES: u64 = 5_780_090_816;

/// What `llama-server --list-devices` reports for an M3 Max with 36 GB:
/// `MTL0: Apple M3 Max (28753 MiB, 28753 MiB free)`.
const M3_MAX_WORKING_SET: u64 = 28_753 * 1024 * 1024;

fn caps_with_gpu(
    vendor: crate::features::llm::engine::system::GPUVendor,
    vram_gb: Option<f64>,
    free_vram_gb: Option<f64>,
) -> SystemCapabilities {
    let mut caps = make_caps(Some(vendor), 36.0);
    let gpu = caps.gpu.as_mut().unwrap();
    gpu.vram_gb = vram_gb;
    gpu.free_vram_gb = free_vram_gb;
    caps
}

#[test]
fn metal_offers_its_whole_working_set_less_what_other_models_hold() {
    use crate::features::llm::engine::system::GPUVendor;
    let caps = caps_with_gpu(GPUVendor::Apple, Some(28_753.0 / 1024.0), Some(1.0));

    let room = memory_room(&caps, true, GIB).unwrap();

    assert_eq!(room.source, MemorySource::MetalWorkingSet);
    assert_eq!(room.reported, M3_MAX_WORKING_SET, "nothing is held back");
    assert_eq!(room.held, GIB);
    assert_eq!(room.spare(), M3_MAX_WORKING_SET - GIB);
}

fn caps_with_named_gpu(
    vendor: crate::features::llm::engine::system::GPUVendor,
    name: &str,
) -> SystemCapabilities {
    let mut caps = caps_with_gpu(vendor, Some(24.0), Some(23.0));
    caps.gpu.as_mut().unwrap().name = name.to_string();
    caps.available_memory_bytes = Some(16 * GIB);
    caps
}

#[test]
fn one_definition_of_dedicated_gpu_serves_the_registry_and_the_memory_hint() {
    use crate::features::llm::engine::system::GPUVendor;
    let cases = [
        (GPUVendor::Nvidia, "NVIDIA GeForce RTX 4090", true),
        (GPUVendor::AMD, "AMD Radeon RX 7900 XTX", true),
        (GPUVendor::AMD, "AMD Radeon(TM) Graphics", false),
        (GPUVendor::Intel, "Intel(R) UHD Graphics 770", false),
        (GPUVendor::Apple, "Apple M3 Max GPU", false),
    ];
    for (vendor, name, dedicated) in cases {
        let caps = caps_with_named_gpu(vendor, name);
        assert_eq!(
            super::registry::is_dedicated_gpu(&caps),
            dedicated,
            "{name}"
        );
        if vendor == GPUVendor::Apple {
            continue;
        }
        let room = memory_room(&caps, true, 2 * GIB).unwrap();
        assert_eq!(
            room.source == MemorySource::GpuFree,
            dedicated,
            "{name}: the hint treats it the same way"
        );
        if !dedicated {
            assert_eq!(room.source, MemorySource::SystemRam, "{name}");
            assert_eq!(room.reported, 15 * GIB, "{name}: RAM less the fit target");
            assert_eq!(room.held, 0, "{name}: available RAM already excludes it");
        }
    }
}

#[test]
fn a_discrete_gpu_keeps_llama_cpp_s_fit_target_free() {
    use crate::features::llm::engine::system::GPUVendor;
    let caps = caps_with_gpu(GPUVendor::Nvidia, Some(24.0), Some(23.0));

    let room = memory_room(&caps, true, 2 * GIB).unwrap();

    assert_eq!(room.source, MemorySource::GpuFree);
    assert_eq!(
        room.reported,
        22 * GIB,
        "its free memory, less the 1 GiB --fit-target"
    );
    assert_eq!(room.spare(), 20 * GIB);
}

#[test]
fn a_server_on_the_cpu_is_priced_against_available_ram_less_the_fit_target() {
    let mut caps = make_caps(None, 16.0);
    caps.available_memory_bytes = Some(12 * GIB);

    let room = memory_room(&caps, false, 4 * GIB).unwrap();

    assert_eq!(room.source, MemorySource::SystemRam);
    assert_eq!(room.reported, 11 * GIB);
    assert_eq!(
        room.held, 0,
        "available RAM already leaves out what other models hold"
    );

    // A GPU machine's server that runs on the CPU is priced the same way.
    let mut on_cpu = caps_with_gpu(
        crate::features::llm::engine::system::GPUVendor::Nvidia,
        Some(24.0),
        Some(23.0),
    );
    on_cpu.available_memory_bytes = Some(12 * GIB);
    assert_eq!(
        memory_room(&on_cpu, false, 0).map(|room| room.source),
        Some(MemorySource::SystemRam)
    );
}

#[test]
fn a_device_that_does_not_report_its_memory_offers_no_room() {
    use crate::features::llm::engine::system::GPUVendor;
    assert_eq!(
        memory_room(&caps_with_gpu(GPUVendor::Apple, None, None), true, 0),
        None
    );
    assert_eq!(
        memory_room(&caps_with_gpu(GPUVendor::Nvidia, Some(24.0), None), true, 0),
        None
    );
    assert_eq!(memory_room(&make_caps(None, 16.0), false, 0), None);
}

fn metal_room(held: u64) -> MemoryRoom {
    MemoryRoom {
        source: MemorySource::MetalWorkingSet,
        reported: M3_MAX_WORKING_SET,
        held,
    }
}

/// 60,416 tokens saved for Ornith-1.5-9B, beside the embedding model's
/// 1.19 GB on an M3 Max.
#[test]
fn a_hint_prices_weights_cache_recurrent_state_and_compute() {
    let info = ornith_9b();

    let hint = hint_for(
        ORNITH_9B_BYTES,
        Some(&info),
        60_416,
        ServerBuffers::chat(false),
        metal_room(1_191_586_416),
    );

    assert_eq!(
        hint.needed,
        Footprint {
            weights: ORNITH_9B_BYTES,
            // Nine layers keep a cache (eight full-attention, one MTP) at
            // 4 KiB a token each.
            cache: 60_416 * 9 * 4 * 1024,
            state: info.shape.recurrent_state_bytes(),
            checkpoints: info.shape.recurrent_state_bytes() * 8,
            compute: info.shape.compute_buffer_bytes(60_416, 512),
            window: 60_416,
        }
    );
    assert_eq!(
        hint.needed.total(),
        8_453_959_616 + info.shape.recurrent_state_bytes() * 8
    );
    assert!(hint.fits());
    assert_eq!(
        hint.fits_window,
        Some(262_144),
        "the whole trained window fits beside it"
    );
}

const MIB: u64 = 1024 * 1024;

/// The sizing keys of Qwen3.5-9B-Q4_K_M.gguf, with what it leaves in RAM.
fn qwen_9b() -> GgufModelInfo {
    GgufModelInfo {
        shape: ModelShape {
            block_count: Some(32),
            nextn_predict_layers: None,
            ..ornith_9b().shape
        },
        cpu_weight_bytes: 572_125_184,
        ..ornith_9b()
    }
}

/// The 0.6B Qwen3 embedder and reranker: 28 layers, 8 KV heads.
fn qwen3_0_6b() -> GgufModelInfo {
    GgufModelInfo {
        architecture: Some("qwen3".into()),
        trained_context_length: Some(32_768),
        shape: ModelShape {
            block_count: Some(28),
            head_count_kv: Some(8.into()),
            head_count: Some(16.into()),
            key_length: Some(128),
            value_length: Some(128),
            embedding_length: Some(1024),
            feed_forward_length: Some(3_072),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// What the app's three servers ask of an RTX 4070 Laptop, which reports
/// 7,180 MiB free, against llama-server's own buffers at the app's flags: the
/// estimates are within 3% of the 5,694, 1,260 and 2,128 MiB it allocates.
fn eight_gigabyte_card() -> (
    MemoryHint,
    impl Fn(u64) -> MemoryHint,
    impl Fn(u64) -> MemoryHint,
) {
    let room = |held| MemoryRoom {
        source: MemorySource::GpuFree,
        reported: 7_180 * MIB - FIT_TARGET_BYTES,
        held,
    };
    let chat = hint_for(
        5_680_522_464,
        Some(&qwen_9b()),
        16_384,
        ServerBuffers::chat(false),
        room(0),
    );
    let reranker = move |held| {
        let buffers = ServerBuffers::pooling(4_096);
        hint_for(639_153_184, Some(&qwen3_0_6b()), 4_096, buffers, room(held))
    };
    let embedder = move |held| {
        let buffers = ServerBuffers::pooling(2_048);
        hint_for(
            1_197_629_632,
            Some(&qwen3_0_6b()),
            8_192,
            buffers,
            room(held),
        )
    };
    (chat, reranker, embedder)
}

#[test]
fn a_server_is_priced_at_what_llama_cpp_allocates() {
    let (chat, reranker, embedder) = eight_gigabyte_card();
    let close = |estimate: Footprint, real_mib: u64| {
        let real = real_mib * MIB;
        assert!(
            estimate.total().abs_diff(real) < real * 3 / 100,
            "{} MiB against {real_mib} MiB",
            estimate.total() / MIB
        );
    };

    close(chat.needed, 5_694);
    close(reranker(0).needed, 1_260);
    close(embedder(0).needed, 2_128);
    assert_eq!(reranker(0).needed.cache, 448 * MIB);
    assert_eq!(embedder(0).needed.cache, 896 * MIB);
    assert_eq!(chat.needed.cache, 512 * MIB);
    assert_eq!(chat.needed.state, 201 * MIB);
}

/// All three on this card run chat at a tenth of its speed: they come to about
/// 9 GB of 8, and Windows pages the difference out.
#[test]
fn an_eight_gigabyte_card_seats_a_chat_model_and_the_reranker_and_not_the_embedder() {
    let (chat, reranker, embedder) = eight_gigabyte_card();
    let held = chat.needed.total();

    assert!(chat.fits());
    assert!(!reranker(held).fits());
    assert!(reranker(held).fits_in_margin());
    assert!(!embedder(held).fits_in_margin());
    assert!(!embedder(held + reranker(held).needed.total()).fits_in_margin());
}

#[test]
fn the_search_servers_share_a_card_no_chat_model_is_using() {
    let (_, reranker, embedder) = eight_gigabyte_card();

    assert!(embedder(0).fits());
    assert!(reranker(embedder(0).needed.total()).fits());
}

/// Metal's working set holds nothing back, so there is no margin to go into.
#[test]
fn a_mac_has_no_margin_to_fit_in() {
    let needed = M3_MAX_WORKING_SET + 1;
    let hint = hint_for(needed, None, 0, ServerBuffers::chat(false), metal_room(0));

    assert!(!hint.fits());
    assert!(!hint.fits_in_margin());
}

#[test]
fn the_fitting_window_is_the_largest_thousand_that_fits_and_never_past_the_trained_length() {
    let info = ornith_9b();
    let spare = 10 * GIB;
    let room = MemoryRoom {
        source: MemorySource::GpuFree,
        reported: spare,
        held: 0,
    };

    let chat = ServerBuffers::chat(false);
    let hint = hint_for(ORNITH_9B_BYTES, Some(&info), 262_144, chat, room);

    assert!(!hint.fits());
    let fits = hint.fits_window.unwrap();
    assert_eq!(fits % 1024, 0);
    let total = |window| {
        footprint_from(
            ORNITH_9B_BYTES,
            Some(&info),
            window,
            chat.for_dedicated_gpu(),
        )
        .total()
    };
    assert!(total(fits) <= spare, "the window it names fits");
    assert!(total(fits + 1024) > spare, "and the next thousand does not");

    let quantized = hint_for(
        ORNITH_9B_BYTES,
        Some(&info),
        262_144,
        ServerBuffers::chat(true),
        room,
    );
    assert!(
        quantized.fits_window.unwrap() > fits,
        "a q8_0 cache fits a larger window in the same memory"
    );
}

#[test]
fn weights_past_the_room_fit_no_window_and_an_unreadable_header_says_nothing() {
    let room = MemoryRoom {
        source: MemorySource::GpuFree,
        reported: 4 * GIB,
        held: 0,
    };

    let chat = ServerBuffers::chat(false);
    let too_large = hint_for(ORNITH_9B_BYTES, Some(&ornith_9b()), 8_192, chat, room);
    assert_eq!(too_large.fits_window, Some(0));
    assert!(too_large.describe().contains("Not even its weights fit."));

    let unreadable = hint_for(ORNITH_9B_BYTES, None, 8_192, chat, room);
    assert_eq!(unreadable.fits_window, None);
    assert_eq!(unreadable.needed.weights, ORNITH_9B_BYTES);
    assert_eq!(unreadable.needed.total(), ORNITH_9B_BYTES);
}

#[test]
fn a_hint_tells_the_user_the_numbers_and_the_fix() {
    let hint = hint_for(
        ORNITH_9B_BYTES,
        Some(&ornith_9b()),
        262_144,
        ServerBuffers::chat(false),
        MemoryRoom {
            source: MemorySource::MetalWorkingSet,
            reported: 16 * GIB,
            held: GIB,
        },
    );

    let text = hint.describe();
    assert!(
        text.starts_with("At 262,144 tokens this model needs about 16.9 GB (5.4 GB weights + 9.0 GB context + 0.2 GB recurrent state + 1.6 GB checkpoints + 0.8 GB compute); this Mac's GPU working set is 16.0 GB, and other models hold 1.0 GB of it. About "),
        "{text}"
    );
    assert!(
        text.ends_with(
            " tokens fit. Lower its context length in Settings → Models & AI → Models & Roles."
        ),
        "{text}"
    );
}

#[test]
fn mtp_single_slot_config_prices_one_slot_of_recurrent_state_and_checkpoints() {
    let mut cfg = SidecarConfig::for_model(PathBuf::from("/models/qwen-mtp.gguf"));
    let four_slot = cfg.buffers();
    assert_eq!(four_slot.slots, None);
    assert_eq!(four_slot.ctx_checkpoints, 8);

    cfg.mtp_capable = true;
    cfg.speculative_decoding = SpeculativeDecoding::MtpDraft { n_max: 3 };
    let one_slot = cfg.buffers();
    assert_eq!(one_slot.slots, Some(1));
    assert_eq!(one_slot.ctx_checkpoints, 8);

    let info = ornith_9b();
    let unified_four = hint_for(
        ORNITH_9B_BYTES,
        Some(&info),
        32_768,
        four_slot,
        metal_room(0),
    );
    let unified_one = hint_for(
        ORNITH_9B_BYTES,
        Some(&info),
        32_768,
        one_slot,
        metal_room(0),
    );
    assert_eq!(unified_four.needed.state, unified_one.needed.state * 4);
    assert_eq!(
        unified_four.needed.checkpoints,
        unified_one.needed.checkpoints * 4
    );
    assert_eq!(unified_one.needed.checkpoints, unified_one.needed.state * 8);
}

/// Gemma 4 12B as its header reads: 8 global layers of 1 KV head at 512 + 512,
/// 40 sliding layers of 8 heads at 256 + 256 over a 1024-token window.
fn gemma4_12b() -> GgufModelInfo {
    let pattern: Vec<bool> = (0..48).map(|layer| layer % 6 != 5).collect();
    GgufModelInfo {
        architecture: Some("gemma4".into()),
        trained_context_length: Some(262_144),
        shape: ModelShape {
            block_count: Some(48),
            head_count: Some(16.into()),
            head_count_kv: Some(PerLayer::Layers(
                pattern
                    .iter()
                    .map(|&slides| if slides { 8 } else { 1 })
                    .collect(),
            )),
            key_length: Some(512),
            value_length: Some(512),
            key_length_swa: Some(256),
            value_length_swa: Some(256),
            embedding_length: Some(3840),
            sliding_window: Some(1024),
            sliding_window_pattern: Some(pattern),
            shared_kv_layers: Some(0),
            ..Default::default()
        },
        ..Default::default()
    }
}

const GEMMA4_12B_BYTES: u64 = 7_121_861_440;

/// The sliding layers take a fixed 1.5 GB (320 KiB for each of 4608 cells)
/// and the global layers 16 KiB a token, so a sliding model fits a window
/// many times what charging every layer for the whole window would allow.
#[test]
fn gemma_4_sliding_layers_are_charged_their_window_not_the_whole_context() {
    let room = MemoryRoom {
        source: MemorySource::GpuFree,
        reported: GEMMA4_12B_BYTES + 2 * GIB,
        held: 0,
    };
    let every_layer_global = GgufModelInfo {
        shape: ModelShape {
            sliding_window: None,
            ..gemma4_12b().shape
        },
        ..gemma4_12b()
    };

    let chat = ServerBuffers::chat(false);
    let sliding = hint_for(GEMMA4_12B_BYTES, Some(&gemma4_12b()), 32_768, chat, room);
    let global = hint_for(
        GEMMA4_12B_BYTES,
        Some(&every_layer_global),
        32_768,
        chat,
        room,
    );

    let (sliding, global) = (sliding.fits_window.unwrap(), global.fits_window.unwrap());
    assert!(sliding > 4 * global, "{sliding} against {global}");
}

/// A model file of `bytes` weights whose header cannot be read, so its cache
/// costs nothing and every price below is its weights.
fn weights_file(dir: &tempfile::TempDir, name: &str, bytes: u64) -> PathBuf {
    let path = dir.path().join(name);
    weights_fixture::sparse_file(&path, bytes);
    path
}

fn running(path: &std::path::Path, context_size: u32, n_gpu_layers: u32) -> RunningServer {
    RunningServer {
        config: SidecarConfig {
            context_size,
            ..SidecarConfig::for_model(path.to_path_buf())
        },
        n_gpu_layers,
        context_size,
    }
}

/// A Mac whose GPU working set is 10 GB.
fn gpu_with_ten_gigabytes() -> SystemCapabilities {
    caps_with_gpu(
        crate::features::llm::engine::system::GPUVendor::Apple,
        Some(10.0),
        Some(10.0),
    )
}

#[test]
fn a_second_window_of_the_same_model_counts_against_the_gpu_but_does_not_size_the_first() {
    let dir = tempfile::tempdir().unwrap();
    let ornith = weights_file(&dir, "ornith.gguf", 5 * GIB);
    let qwen = weights_file(&dir, "qwen.gguf", 3 * GIB);
    let servers = [
        running(&ornith, 8_704, 99),
        running(&qwen, 8_192, 99),
        running(&weights_file(&dir, "cpu.gguf", 4 * GIB), 4_096, 0),
    ];
    let larger_window = SidecarConfig {
        context_size: 32_768,
        ..SidecarConfig::for_model(ornith.clone())
    };

    assert_eq!(
        gpu_bytes_where(&servers, false, |running| running != &larger_window),
        8 * GIB,
        "the 8,704-token server is a second process with its own weights"
    );
    assert_eq!(
        gpu_bytes_where(&servers, false, |running| running.model_path != ornith),
        3 * GIB,
        "a window is sized beside other models only, so roles on one model agree on it"
    );
    assert_eq!(
        gpu_bytes_where(&servers, false, |running| running != &servers[0].config),
        3 * GIB,
        "a server never counts against itself, and a CPU server holds no GPU memory"
    );
}

#[test]
fn a_server_on_the_spare_gpu_or_the_cpu_holds_nothing_of_the_priced_one() {
    let dir = tempfile::tempdir().unwrap();
    let embedder = weights_file(&dir, "embedder.gguf", 2 * GIB);
    let on_the_card = SidecarConfig {
        n_gpu_layers: 99,
        pooling: Some(PoolingServing::new(2048, PoolingTask::Embedding)),
        ..SidecarConfig::for_model(embedder)
    };
    let server = |config: SidecarConfig| RunningServer {
        n_gpu_layers: config.n_gpu_layers,
        context_size: 0,
        config,
    };

    assert_eq!(
        gpu_bytes_where(&[server(on_the_card.clone())], false, |_| true),
        2 * GIB
    );
    assert_eq!(
        gpu_bytes_where(
            &[server(on_the_card.off_the_gpu(Some("Vulkan0")))],
            false,
            |_| { true }
        ),
        0
    );
    assert_eq!(
        gpu_bytes_where(&[server(on_the_card.off_the_gpu(None))], false, |_| true),
        0
    );
}

#[test]
fn a_server_that_only_fits_in_the_margin_is_tight() {
    use crate::features::llm::engine::system::GPUVendor;
    let dir = tempfile::tempdir().unwrap();
    let resident = weights_file(&dir, "resident.gguf", 5 * GIB);
    let tight = weights_file(&dir, "tight.gguf", GIB + GIB / 2);
    let large = weights_file(&dir, "large.gguf", 3 * GIB);
    let servers = [running(&resident, 8_192, 99)];
    let gpu = caps_with_gpu(GPUVendor::Nvidia, Some(8.0), Some(7.0));

    let outcome = admission(&servers, &SidecarConfig::for_model(tight), &gpu);
    assert!(matches!(outcome, Admission::Tight { spare, .. } if spare == GIB));
    assert_eq!(outcome.shortfall(), Some(GIB / 2));

    let outcome = admission(&servers, &SidecarConfig::for_model(large), &gpu);
    assert!(matches!(outcome, Admission::Short { .. }));
    assert_eq!(outcome.shortfall(), Some(2 * GIB));
}

#[test]
fn admission_shares_a_running_server_and_otherwise_prices_against_what_is_left() {
    let dir = tempfile::tempdir().unwrap();
    let resident = weights_file(&dir, "resident.gguf", 4 * GIB);
    let small = weights_file(&dir, "small.gguf", 2 * GIB);
    let large = weights_file(&dir, "large.gguf", 7 * GIB);
    let servers = [running(&resident, 8_192, 99)];
    let gpu = gpu_with_ten_gigabytes();
    let config = |path: &PathBuf| SidecarConfig::for_model(path.clone());

    assert_eq!(
        admission(&servers, &servers[0].config, &gpu),
        Admission::Shared
    );
    assert_eq!(
        admission(&servers, &config(&small), &gpu),
        Admission::Fits {
            needed: Footprint {
                weights: 2 * GIB,
                cache: 0,
                state: 0,
                checkpoints: 0,
                compute: 0,
                window: 0,
            },
            spare: 6 * GIB,
        }
    );
    assert!(matches!(
        admission(&servers, &config(&large), &gpu),
        Admission::Short { needed, spare } if needed.total() == 7 * GIB && spare == 6 * GIB
    ));
    assert_eq!(
        admission(&servers, &config(&large).without_gpu_offload(), &gpu),
        Admission::NoOffload
    );
    assert_eq!(
        admission(
            &servers,
            &config(&large),
            &make_caps(
                Some(crate::features::llm::engine::system::GPUVendor::Apple),
                36.0
            )
        ),
        Admission::Unmetered,
        "a GPU that does not report its memory cannot be checked"
    );
}

/// A server that may see loads its projector beside the model and keeps MTP
/// drafting and its single slot exactly as a text-only one does.
#[test]
fn a_seeing_server_loads_its_projector_and_keeps_drafting() {
    let drafting = SidecarConfig {
        mtp_capable: true,
        speculative_decoding: SpeculativeDecoding::MtpDraft { n_max: 3 },
        ..SidecarConfig::for_model(PathBuf::from("/models/qwen/Qwen3.5-9B-Q4_K_M.gguf"))
    };
    let seeing = SidecarConfig {
        projector_path: Some(PathBuf::from("/models/qwen/mmproj.gguf")),
        ..drafting.clone()
    };
    let args = build_server_args(&seeing, 12345);
    assert_eq!(
        flag_value(&args, "--mmproj"),
        Some("/models/qwen/mmproj.gguf")
    );
    assert_eq!(flag_value(&args, "--spec-type"), Some("draft-mtp"));
    assert_eq!(flag_value(&args, "-np"), Some("1"));
    assert!(flag_value(&build_server_args(&drafting, 12345), "--mmproj").is_none());
    assert_ne!(seeing, drafting, "a server that sees is a different server");
    assert_eq!(
        seeing.without_gpu_offload().projector_path,
        seeing.projector_path
    );
}

/// An embedding server is launched with the flags of the design's §5.1 and
/// none of the chat server's.
#[test]
fn an_embedding_server_gets_exactly_its_own_flags() {
    let config = SidecarConfig {
        n_gpu_layers: 99,
        context_size: 8192,
        parallel_slots: Some(4),
        pooling: Some(PoolingServing::new(2048, PoolingTask::Embedding)),
        ..SidecarConfig::for_model(PathBuf::from("/models/Qwen3-Embedding-0.6B-f16.gguf"))
    };
    let expected: Vec<String> = [
        "-m",
        "/models/Qwen3-Embedding-0.6B-f16.gguf",
        "--embedding",
        "-c",
        "8192",
        "-np",
        "4",
        "-b",
        "2048",
        "-ub",
        "2048",
        "-ngl",
        "99",
        "-fa",
        "auto",
        "--host",
        "127.0.0.1",
        "--port",
        "12345",
        "--no-webui",
    ]
    .iter()
    .map(|arg| arg.to_string())
    .collect();
    assert_eq!(build_server_args(&config, 12345), expected);

    let on_cpu = build_server_args(&config.without_gpu_offload(), 12345);
    assert_eq!(flag_value(&on_cpu, "-ngl"), Some("0"));
    for chat_only in [
        "--jinja",
        "--ctx-checkpoints",
        "--cache-reuse",
        "--mmproj",
        "-ctk",
        "--spec-type",
        "--pooling",
    ] {
        assert!(!on_cpu.iter().any(|arg| arg == chat_only), "{chat_only}");
    }
}

/// A reranking server is an embedding server's flags with `--reranking`;
/// on the CPU it uses no device at all, so its scratch takes no GPU memory.
#[test]
fn a_reranking_server_gets_its_flags_and_no_device_on_the_cpu() {
    let config = SidecarConfig {
        n_gpu_layers: 99,
        context_size: 4096,
        parallel_slots: Some(1),
        pooling: Some(PoolingServing::new(4096, PoolingTask::Reranking)),
        ..SidecarConfig::for_model(PathBuf::from("/models/qwen3-reranker-0.6b-q8_0.gguf"))
    };
    let on_gpu = build_server_args(&config, 12345);
    assert!(on_gpu.iter().any(|arg| arg == "--reranking"));
    assert!(!on_gpu.iter().any(|arg| arg == "--embedding"));
    assert_eq!(flag_value(&on_gpu, "-ub"), Some("4096"));
    assert_eq!(flag_value(&on_gpu, "-np"), Some("1"));
    assert!(!on_gpu.iter().any(|arg| arg == "--device"));

    let on_cpu = build_server_args(&config.without_gpu_offload(), 12345);
    assert_eq!(flag_value(&on_cpu, "-ngl"), Some("0"));
    assert_eq!(flag_value(&on_cpu, "--device"), Some("none"));
    assert_eq!(
        flag_value(&on_cpu, "-t"),
        None,
        "a start falling back to the CPU keeps every thread"
    );
}

/// llama-server's `--device` chooses the integrated GPU, or `none` and four
/// threads, as an embedder kept off a full card was measured to run best.
#[test]
fn a_pooling_server_kept_off_the_gpu_names_where_it_runs() {
    let config = SidecarConfig {
        n_gpu_layers: 99,
        context_size: 8192,
        parallel_slots: Some(4),
        pooling: Some(PoolingServing::new(2048, PoolingTask::Embedding)),
        ..SidecarConfig::for_model(PathBuf::from("/models/embedder.gguf"))
    };
    assert!(config.on_offload_gpu());

    let spare = config.off_the_gpu(Some("Vulkan0"));
    assert!(!spare.on_offload_gpu());
    let args = build_server_args(&spare, 12345);
    assert_eq!(flag_value(&args, "--device"), Some("Vulkan0"));
    assert_eq!(flag_value(&args, "-ngl"), Some("99"));
    assert_eq!(flag_value(&args, "-t"), None);

    let cpu = config.off_the_gpu(None);
    assert!(!cpu.on_offload_gpu());
    let args = build_server_args(&cpu, 12345);
    let expected_threads = super::config::beside_gpu_threads().to_string();
    assert_eq!(flag_value(&args, "--device"), Some("none"));
    assert_eq!(flag_value(&args, "-ngl"), Some("0"));
    assert_eq!(flag_value(&args, "-t"), Some(expected_threads.as_str()));
    assert_eq!(flag_value(&args, "-tb"), Some(expected_threads.as_str()));

    assert_ne!(config, spare, "each placement is a server of its own");
    assert_ne!(config, cpu);
    assert_ne!(spare, cpu);

    assert_eq!(
        flag_value(
            &build_server_args(&spare.without_gpu_offload(), 12345),
            "--device"
        ),
        Some("none"),
        "a spare GPU that will not start falls back to no device"
    );
}

/// An embedding server on a machine with no accelerator has every core to
/// itself, so it keeps llama-server's thread count.
#[test]
fn a_pooling_server_on_a_machine_without_a_gpu_keeps_every_thread() {
    let config = SidecarConfig {
        n_gpu_layers: 0,
        pooling: Some(PoolingServing::new(2048, PoolingTask::Embedding)),
        ..SidecarConfig::for_model(PathBuf::from("/models/embedder.gguf"))
    };

    let args = build_server_args(&config, 12345);
    assert_eq!(flag_value(&args, "--device"), Some("none"));
    assert_eq!(flag_value(&args, "-t"), None);
}

/// The embedding field is part of a server's identity, so the pool never
/// hands a chat role an embedding server of the same file or the reverse.
#[test]
fn an_embedding_server_is_keyed_apart_from_a_chat_server_of_one_file() {
    use std::hash::{BuildHasher, RandomState};

    let chat = SidecarConfig::for_model(PathBuf::from("/models/model.gguf"));
    let embedding = SidecarConfig {
        pooling: Some(PoolingServing::new(2048, PoolingTask::Embedding)),
        ..chat.clone()
    };
    let hasher = RandomState::new();
    assert_ne!(chat, embedding);
    assert_ne!(hasher.hash_one(&chat), hasher.hash_one(&embedding));
}

/// An older server that cannot draft and see at once is told as the two
/// switches to choose between, and no fallback start asks it again.
#[test]
fn a_server_that_cannot_draft_and_see_at_once_names_the_two_switches() {
    let output = vec![
        "srv load_model: loading multimodal projector".to_string(),
        "common_init: Speculative decoding is not supported with multimodal".to_string(),
    ];
    let refused = refused_combination(&output).expect("recognised");
    assert_eq!(refused.kind, AttemptFailure::Refused);
    assert!(refused.message.contains("Vision"));
    assert!(refused.message.contains("Speculative decoding"));
    assert!(refused
        .message
        .ends_with("for this model in Settings → Models & AI → Models & Roles."));
    assert!(matches!(
        refused.into_llm_error(),
        LLMError::InvalidConfig(_)
    ));
    let primary = Attempt {
        binary: SidecarBinary::Primary,
        gpu_offload: true,
    };
    assert_eq!(next_attempt(primary, AttemptFailure::Refused, true), None);
    assert!(refused_combination(&["error loading model".to_string()]).is_none());
}

/// A catalog download of the 9B in a temporary models directory, with a
/// sparse projector of `projector_len` bytes beside it when given.
fn catalog_9b(projector_len: Option<u64>) -> (tempfile::TempDir, PathBuf) {
    let models = tempfile::tempdir().unwrap();
    let directory = models.path().join("qwen3.5-9b-q4_k_m");
    std::fs::create_dir_all(&directory).unwrap();
    let weights = directory.join("Qwen3.5-9B-Q4_K_M.gguf");
    std::fs::write(&weights, b"GGUF").unwrap();
    if let Some(len) = projector_len {
        std::fs::File::create(directory.join("mmproj.gguf"))
            .unwrap()
            .set_len(len)
            .unwrap();
    }
    (models, weights)
}

/// The launch arguments for `weights` under the saved per-model `vision`
/// switch, as Settings → Models & AI → Models & Roles saves it.
fn launch_args(weights: &std::path::Path, vision: Option<bool>) -> (SidecarConfig, Vec<String>) {
    use crate::features::llm::engine::factory::{sidecar_config, LocalServerOptions};
    use lattice_core::application::contracts::settings::{LLMSettingsDto, LocalModelConfigDto};
    let saved = LocalModelConfigDto {
        vision,
        ..LocalModelConfigDto::default()
    };
    let server = LocalServerOptions::from_settings(&LLMSettingsDto::default())
        .with_model_config(Some(&saved));
    let config = sidecar_config(weights, -1, 8_192, server, &make_caps(None, 32.0), None);
    let args = build_server_args(&config, 12345);
    (config, args)
}

/// The per-model switch decides whether a downloaded projector is loaded:
/// unset and on load it, off leaves it out, each a different server.
#[test]
fn the_vision_switch_adds_and_removes_the_projector_from_the_launch() {
    let (_models, weights) = catalog_9b(Some(918_166_080));
    let projector = weights.with_file_name("mmproj.gguf");
    let (unset, unset_args) = launch_args(&weights, None);
    let (on, _) = launch_args(&weights, Some(true));
    let (off, off_args) = launch_args(&weights, Some(false));
    assert_eq!(
        flag_value(&unset_args, "--mmproj"),
        Some(projector.to_string_lossy().as_ref())
    );
    assert_eq!(on, unset);
    assert!(flag_value(&off_args, "--mmproj").is_none());
    assert_ne!(off, on, "switching Vision changes which server runs");
}

/// A projector is loaded only once its whole file is on disk, and finishing
/// the download makes the launch a different server from the text-only one.
#[test]
fn a_finished_projector_download_changes_the_server() {
    let (_models, weights) = catalog_9b(Some(918_166_079));
    let (partial, partial_args) = launch_args(&weights, None);
    assert!(flag_value(&partial_args, "--mmproj").is_none());
    std::fs::File::options()
        .write(true)
        .open(weights.with_file_name("mmproj.gguf"))
        .unwrap()
        .set_len(918_166_080)
        .unwrap();
    let (finished, finished_args) = launch_args(&weights, None);
    assert!(flag_value(&finished_args, "--mmproj").is_some());
    assert_ne!(finished, partial);
}

use crate::features::llm::engine::factory::{starting_config, LocalServerOptions};

const ORNITH_TRAINED_WINDOW: u32 = 262_144;

/// An RTX 4070 laptop: 8 GB of VRAM, 7.4 GB of it free.
fn rtx_4070_laptop() -> SystemCapabilities {
    use crate::features::llm::engine::system::GPUVendor;
    caps_with_gpu(GPUVendor::Nvidia, Some(8.0), Some(7.4))
}

fn ornith_on_disk() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = weights_file(&dir, "ornith-1.5-9b-q4_k_m.gguf", ORNITH_9B_BYTES);
    (dir, path)
}

fn start_ornith(
    path: &std::path::Path,
    server: LocalServerOptions,
    capabilities: &SystemCapabilities,
    held: u64,
) -> SidecarConfig {
    let info = ornith_9b();
    starting_config(path, -1, server, capabilities, Some(&info), held)
        .expect("the header names a trained length")
}

fn saved_window(window: u32) -> LocalServerOptions {
    LocalServerOptions {
        context_window: Some(window),
        ..LocalServerOptions::default()
    }
}

/// The window the memory hint says Ornith fits in `room`.
fn ornith_fit(room: MemoryRoom) -> Option<u32> {
    hint_for(
        ORNITH_9B_BYTES,
        Some(&ornith_9b()),
        ORNITH_TRAINED_WINDOW,
        ServerBuffers::chat(false),
        room,
    )
    .fits_window
}

#[test]
fn with_no_window_saved_a_server_starts_at_the_largest_window_that_fits() {
    let (_dir, path) = ornith_on_disk();
    let caps = rtx_4070_laptop();
    let fits = ornith_fit(memory_room(&caps, true, 0).unwrap()).unwrap();
    assert!(0 < fits && fits < ORNITH_TRAINED_WINDOW, "{fits}");

    let config = start_ornith(&path, LocalServerOptions::default(), &caps, 0);
    assert_eq!(config.context_size, fits);

    // What other models hold leaves a smaller window.
    let held = 400_000_000;
    let beside = ornith_fit(memory_room(&caps, true, held).unwrap()).unwrap();
    assert!(0 < beside && beside < fits, "beside {beside}, fits {fits}");
    let config = start_ornith(&path, LocalServerOptions::default(), &caps, held);
    assert_eq!(config.context_size, beside);
}

#[test]
fn with_no_window_saved_a_model_that_fits_at_its_trained_length_starts_there() {
    use crate::features::llm::engine::system::GPUVendor;
    let (_dir, path) = ornith_on_disk();
    let caps = caps_with_gpu(GPUVendor::Nvidia, Some(24.0), Some(23.0));
    let config = start_ornith(&path, LocalServerOptions::default(), &caps, 0);
    assert_eq!(config.context_size, ORNITH_TRAINED_WINDOW);
}

#[test]
fn with_no_window_saved_an_unknown_room_or_no_room_for_the_weights_starts_at_the_trained_length() {
    use crate::features::llm::engine::system::GPUVendor;
    let (_dir, path) = ornith_on_disk();
    let unreported = caps_with_gpu(GPUVendor::Nvidia, Some(8.0), None);
    assert!(memory_room(&unreported, true, 0).is_none());
    let too_small = caps_with_gpu(GPUVendor::Nvidia, Some(4.0), Some(3.0));
    assert_eq!(
        ornith_fit(memory_room(&too_small, true, 0).unwrap()),
        Some(0)
    );

    for caps in [unreported, too_small] {
        let config = start_ornith(&path, LocalServerOptions::default(), &caps, 0);
        assert_eq!(config.context_size, ORNITH_TRAINED_WINDOW);
    }
}

#[test]
fn a_saved_window_is_never_changed_to_fit() {
    let (_dir, path) = ornith_on_disk();
    let caps = rtx_4070_laptop();
    let config = start_ornith(&path, saved_window(200_000), &caps, 0);
    assert_eq!(config.context_size, 200_000);
    assert_eq!(config.cpu_context_size, None);
    let hint = memory_hint(&config, &caps, 0, Some(&ornith_9b())).unwrap();
    assert!(!hint.fits(), "the saved window is more than fits");
}

#[test]
fn a_fitted_server_differs_from_the_one_at_the_trained_length_only_in_its_window() {
    let (_dir, path) = ornith_on_disk();
    let caps = rtx_4070_laptop();
    let fitted = start_ornith(&path, LocalServerOptions::default(), &caps, 0);
    let at_trained = start_ornith(&path, saved_window(ORNITH_TRAINED_WINDOW), &caps, 0);
    assert_ne!(fitted.context_size, ORNITH_TRAINED_WINDOW);
    let refit = SidecarConfig {
        context_size: ORNITH_TRAINED_WINDOW,
        cpu_context_size: None,
        auto_window: false,
        ..fitted
    };
    assert_eq!(refit, at_trained);
}

#[test]
fn the_cpu_attempt_takes_a_window_fitted_to_ram_unless_the_user_saved_one() {
    let (_dir, path) = ornith_on_disk();
    let mut caps = rtx_4070_laptop();
    caps.available_memory_bytes = Some(10 * GIB);
    let cpu_fit = ornith_fit(memory_room(&caps, false, 0).unwrap()).unwrap();
    assert!(cpu_fit > 0 && cpu_fit < ORNITH_TRAINED_WINDOW, "{cpu_fit}");

    let config = start_ornith(&path, LocalServerOptions::default(), &caps, 0);
    let cpu = config.without_gpu_offload();
    assert_eq!(cpu.n_gpu_layers, 0);
    assert_eq!(cpu.context_size, cpu_fit);
    assert_ne!(cpu.context_size, config.context_size, "the GPU fits less");

    let saved = start_ornith(&path, saved_window(100_000), &caps, 0);
    assert_eq!(saved.without_gpu_offload().context_size, 100_000);
}

#[test]
fn the_cpu_attempt_of_a_config_with_its_own_cpu_window_takes_it() {
    let gpu = SidecarConfig {
        context_size: 29_696,
        cpu_context_size: Some(15_360),
        ..SidecarConfig::for_model(PathBuf::from("/tmp/model.gguf"))
    };
    assert_eq!(gpu.without_gpu_offload().context_size, 15_360);
}

#[test]
fn a_role_with_no_saved_window_joins_the_server_running_at_a_fitted_window() {
    let path = PathBuf::from("/models/ornith.gguf");
    let server = |path: &PathBuf, context_size: u32, auto_window: bool| RunningServer {
        config: SidecarConfig {
            context_size,
            auto_window,
            ..SidecarConfig::for_model(path.clone())
        },
        n_gpu_layers: 99,
        context_size,
    };
    let asked = SidecarConfig {
        context_size: ORNITH_TRAINED_WINDOW,
        auto_window: true,
        ..SidecarConfig::for_model(path.clone())
    };

    let fitted = server(&path, 29_696, true);
    assert_eq!(
        running_alike(std::slice::from_ref(&fitted), &asked),
        Some(fitted.config.clone())
    );

    // A window the user saved is its own server, on either side.
    assert_eq!(running_alike(&[server(&path, 29_696, false)], &asked), None);
    let asked_saved = SidecarConfig {
        auto_window: false,
        ..asked.clone()
    };
    assert_eq!(running_alike(&[fitted], &asked_saved), None);

    // Another model, or the same one set up differently, is not it.
    let other = PathBuf::from("/models/other.gguf");
    assert_eq!(running_alike(&[server(&other, 29_696, true)], &asked), None);
    let quantized = SidecarConfig {
        kv_cache_quantization: true,
        ..asked
    };
    assert_eq!(
        running_alike(&[server(&path, 29_696, true)], &quantized),
        None
    );
}
