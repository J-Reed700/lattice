use super::*;
use crate::llm::engine::gguf_metadata::{read_model_info, GgufModelInfo};
use lattice_core::domain::models::fit::{
    footprint, AcceleratorKind, Footprint, ServerBuffers, CHAT_CTX_CHECKPOINTS, FIT_TARGET_BYTES,
    MICRO_BATCH_TOKENS,
};
use lattice_core::shared::text::group_digits;

/// A bundled llama-server build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidecarBinary {
    /// The accelerated build: Metal on macOS, Vulkan on Windows and Linux.
    Primary,
    /// The CPU-only build, for machines where the primary build cannot load
    /// or cannot bring up its GPU backend. Windows and Linux only.
    Cpu,
}

impl SidecarBinary {
    /// Whether this platform bundles [`SidecarBinary::Cpu`].
    pub const CPU_BUILD_BUNDLED: bool = cfg!(any(target_os = "windows", target_os = "linux"));

    /// Installed sidecar name: the file stem beside the app executable, and
    /// what logs, diagnostics and error messages call this build.
    pub fn label(self) -> &'static str {
        match self {
            Self::Primary => SIDECAR_BIN,
            Self::Cpu => SIDECAR_CPU_BIN,
        }
    }

    /// The installed file's name: the label plus the platform's suffix.
    pub fn file_name(self) -> String {
        format!("{}{}", self.label(), std::env::consts::EXE_SUFFIX)
    }

    /// The installed file, beside the app executable.
    ///
    /// In debug builds (`tauri dev` / `cargo run`), if `tauri-build` did not
    /// copy the sidecar next to the executable (for example after fetching
    /// binaries while `tauri dev` was already watching or with a cached
    /// `build.rs`), fall back to the pinned binary in
    /// `crates/lattice-desktop/binaries/` so developers never hit a broken
    /// install when the sidecar is already present on disk. Unit tests and
    /// builds with the `test-support` feature never fall back.
    pub fn installed_path(self) -> std::io::Result<PathBuf> {
        let exe = lattice_core::shared::process::current_exe_path()?;
        let dir = exe.parent().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "the Lattice executable has no parent directory",
            )
        })?;
        let beside = dir.join(self.file_name());
        #[cfg(all(debug_assertions, not(any(test, feature = "test-support"))))]
        {
            let staged = Some(self.host_staged_path());
            Ok(resolve_installed_path(beside, staged))
        }
        #[cfg(not(all(debug_assertions, not(any(test, feature = "test-support")))))]
        Ok(beside)
    }

    /// The pinned build for `triple` in `crates/lattice-desktop/binaries/`,
    /// where the fetch script installs it.
    pub fn staged_path(self, triple: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../lattice-desktop/binaries")
            .join(format!(
                "{}-{}{}",
                self.label(),
                triple,
                std::env::consts::EXE_SUFFIX
            ))
    }

    /// The pinned build for the platform this was compiled for, as tests and
    /// the standalone tools run it.
    pub fn host_staged_path(self) -> PathBuf {
        let triple = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            "aarch64-apple-darwin"
        } else if cfg!(target_os = "macos") {
            "x86_64-apple-darwin"
        } else if cfg!(target_os = "windows") {
            "x86_64-pc-windows-msvc"
        } else {
            "x86_64-unknown-linux-gnu"
        };
        self.staged_path(triple)
    }

    pub(super) fn bundled() -> &'static [SidecarBinary] {
        if Self::CPU_BUILD_BUNDLED {
            &[Self::Primary, Self::Cpu]
        } else {
            &[Self::Primary]
        }
    }

    /// Where this platform's bundled builds are installed, the accelerated one first.
    pub fn installed_paths() -> Vec<PathBuf> {
        Self::bundled()
            .iter()
            .filter_map(|binary| binary.installed_path().ok())
            .collect()
    }
}

// Compiled where it is called: by the debug fallback above, and by its test.
#[cfg(any(test, all(debug_assertions, not(feature = "test-support"))))]
pub(super) fn resolve_installed_path(beside: PathBuf, staged: Option<PathBuf>) -> PathBuf {
    if !beside.is_file() {
        if let Some(staged) = staged.filter(|path| {
            path.metadata()
                .is_ok_and(|meta| meta.is_file() && meta.len() > 0)
        }) {
            return staged;
        }
    }
    beside
}

/// Configuration for spawning a llama-server sidecar.
///
/// Equality is identity for a running server: two roles whose configurations
/// compare equal are asking for the same process, and the pool in
/// [`sidecar_pool`](crate::llm::engine::sidecar_pool) hands them one. Any field added here
/// that changes what the server *is* must therefore be part of the key —
/// which deriving `Eq`/`Hash` over the whole struct takes care of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SidecarConfig {
    /// Path to the GGUF model file.
    pub model_path: PathBuf,

    /// Number of model layers to offload to GPU. [`ALL_GPU_LAYERS`] (`999`)
    /// means "all" (covering >99-layer models such as Llama 3.1 405B);
    /// `0` means CPU-only. Maps to llama-server's `-ngl` flag.
    pub n_gpu_layers: u32,

    /// Context window in tokens. Maps to `--ctx-size`. The one the user
    /// saved for the model, else the largest that fits the machine, up to the
    /// one it was trained for. A saved window is never changed to fit:
    /// [`memory_hint`] only says whether it does.
    pub context_size: u32,

    /// The window of the CPU attempt, fitted to system RAM, when it differs
    /// from [`Self::context_size`]. `None` keeps the window.
    pub cpu_context_size: Option<u32>,

    /// Whether the windows were fitted to the machine because the user saved
    /// none, rather than being the user's.
    pub auto_window: bool,

    /// Whether the GGUF carries a multi-token-prediction head llama-server
    /// can draft with. Only an MTP build of a model has one.
    pub mtp_capable: bool,

    /// The speculative decoding the user opted into. It reaches the server
    /// only when the model is [`Self::mtp_capable`].
    pub speculative_decoding: SpeculativeDecoding,

    /// Optional explicit `--parallel` (`-np`) slot count (LM Studio "Max Concurrent Predictions").
    /// `None` uses llama-server's built-in default (4).
    pub parallel_slots: Option<u32>,

    /// Optional explicit RNG seed (`-s`). `None` uses a random seed.
    pub seed: Option<u32>,

    /// Whether to quantize the KV cache (`-ctk q8_0 -ctv q8_0`), halving KV cache memory.
    pub kv_cache_quantization: bool,

    /// The vision projector to load beside the model (`--mmproj`), when the
    /// model may see and its catalog projector is downloaded.
    pub projector_path: Option<PathBuf>,

    /// `Some` for a server that embeds or reranks with this GGUF rather than
    /// chats. Part of the key, so a chat and an embedding server of one file
    /// would be two processes (no GGUF is both).
    pub pooling: Option<PoolingServing>,
}

/// How a server that pools its inputs is launched beyond its window and slots.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PoolingServing {
    /// `-b` and `-ub`: the per-slot window, so the model sees each input in
    /// one micro-batch (llama.cpp asserts `n_ubatch >= n_tokens` for a pooled
    /// input).
    pub ubatch: u32,
    pub task: PoolingTask,
    pub device: PoolingDevice,
}

impl PoolingServing {
    /// `task` at a micro-batch of `ubatch`, where llama.cpp offloads by itself.
    pub fn new(ubatch: u32, task: PoolingTask) -> Self {
        Self {
            ubatch,
            task,
            device: PoolingDevice::default(),
        }
    }
}

/// Where a pooling server runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum PoolingDevice {
    /// Where llama.cpp offloads by itself: the GPU models are priced against,
    /// or the CPU of a machine with none.
    #[default]
    Offload,
    /// Another GPU, by its `--device` id.
    Spare(String),
    /// The CPU, beside models holding the GPU.
    Cpu,
}

/// What a pooling server answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PoolingTask {
    /// `/v1/embeddings` (`--embedding`).
    Embedding,
    /// `/v1/rerank` (`--reranking`).
    Reranking,
}

/// Speculative decoding a bundled server can be launched with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum SpeculativeDecoding {
    #[default]
    Off,
    /// Draft up to `n_max` tokens a step with the model's own
    /// multi-token-prediction head.
    MtpDraft { n_max: u32 },
}

const BYTES_PER_GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// Sentinel passed to `-ngl` to offload every layer of any model (including
/// >99-layer models like Llama 3.1 405B at 126 layers).
pub const ALL_GPU_LAYERS: u32 = 999;

/// Threads a pooling server gets on the CPU beside models holding the GPU. A
/// pool as wide as the machine stalls on the cores they are using.
pub(super) const BESIDE_GPU_THREADS: u32 = 4;

/// Effective CPU thread count for a pooling server running beside a GPU model:
/// respects the measured `BESIDE_GPU_THREADS` cap without oversubscribing
/// 1–3 core hosts.
pub(super) fn beside_gpu_threads() -> u32 {
    let host_cores = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(BESIDE_GPU_THREADS);
    BESIDE_GPU_THREADS.min(host_cores.max(1))
}

/// Parse a llama.cpp split-GGUF shard suffix (`<stem>-00001-of-0000N.gguf`)
/// returning `(stem, total_shards)` when `model_path` is a multi-shard file.
fn split_gguf_parts(model_path: &std::path::Path) -> Option<(&str, usize)> {
    let file_name = model_path.file_name()?.to_str()?;
    let without_ext = file_name.strip_suffix(".gguf")?;
    let (prefix, total_str) = without_ext.rsplit_once("-of-")?;
    let (stem, index_str) = prefix.rsplit_once('-')?;
    if index_str.len() != 5 || total_str.len() != 5 {
        return None;
    }
    let index: usize = index_str.parse().ok()?;
    let total: usize = total_str.parse().ok()?;
    (index >= 1 && total > 1 && index <= total).then_some((stem, total))
}

/// The weights a server of `model_path` holds: the GGUF (summing all sibling
/// shards when `model_path` is part of a split GGUF `*-00001-of-0000N.gguf`),
/// plus its catalog vision projector once that is downloaded. The projector is
/// counted whether or not a start loads it, so switching Vision never changes
/// what a model is priced at. `None` when the model file cannot be read.
fn resident_weight_bytes(model_path: &std::path::Path) -> Option<u64> {
    let weights = if let Some((stem, total)) = split_gguf_parts(model_path) {
        let dir = model_path.parent()?;
        let mut sum = 0u64;
        for shard in 1..=total {
            let shard_path = dir.join(format!("{stem}-{shard:05}-of-{total:05}.gguf"));
            sum = sum.saturating_add(std::fs::metadata(shard_path).ok()?.len());
        }
        sum
    } else {
        std::fs::metadata(model_path).ok()?.len()
    };
    Some(weights + crate::llm::engine::vision::projector_bytes_on_disk(model_path))
}

/// What a server holds at a window of `window` tokens: its `weights` less what stays in system
/// RAM, and what its header, `info`, says the rest costs. Whatever the header cannot say counts as
/// nothing.
pub(super) fn footprint_from(
    weights: u64,
    info: Option<&GgufModelInfo>,
    window: u32,
    buffers: ServerBuffers,
) -> Footprint {
    footprint(
        weights.saturating_sub(info.map_or(0, |info| info.cpu_weight_bytes)),
        info.map(|info| &info.shape),
        window,
        buffers,
    )
}

/// What a server of `model_path` holds at a window of `context_size` tokens.
/// A GGUF whose header cannot be read still counts its weights.
pub(crate) fn footprint_of(
    model_path: &std::path::Path,
    context_size: u32,
    buffers: ServerBuffers,
) -> Footprint {
    footprint_from(
        resident_weight_bytes(model_path).unwrap_or(0),
        read_model_info(model_path).as_ref(),
        context_size,
        buffers,
    )
}

/// Memory a running server already holds, at the window it was launched with.
pub fn resident_bytes_of(
    model_path: &std::path::Path,
    context_size: u32,
    buffers: ServerBuffers,
) -> u64 {
    footprint_of(model_path, context_size, buffers).total()
}

/// Where the memory a new server could have is reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemorySource {
    /// Metal's `recommendedMaxWorkingSetSize`, which `llama-server
    /// --list-devices` reports as the device's total.
    MetalWorkingSet,
    /// The free memory a CUDA or Vulkan device reported to the same probe.
    GpuFree,
    /// The RAM the OS reports available, for a server on the CPU.
    SystemRam,
}

/// The memory this machine reports a new bundled server could have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryRoom {
    pub source: MemorySource,
    /// What the platform reports, less [`FIT_TARGET_BYTES`] where llama.cpp
    /// would keep that free.
    pub reported: u64,
    /// What other models hold of it: other servers, and models running inside
    /// the app on the same device. Available RAM already leaves them out, so
    /// it is 0 there.
    pub held: u64,
}

impl MemoryRoom {
    pub fn spare(self) -> u64 {
        self.reported.saturating_sub(self.held)
    }

    /// Whether `needed` fits what the platform reports, margin and all.
    fn holds(self, needed: u64) -> bool {
        let margin = match self.source {
            MemorySource::GpuFree => FIT_TARGET_BYTES,
            MemorySource::MetalWorkingSet | MemorySource::SystemRam => 0,
        };
        needed.saturating_add(self.held) <= self.reported.saturating_add(margin)
    }
}

/// The memory a server could have beside the `resident_bytes` other models
/// hold on its device: the GPU's when it is `offloaded`, else the system's.
/// `None` when the platform does not report it.
pub(crate) fn memory_room(
    capabilities: &SystemCapabilities,
    offloaded: bool,
    resident_bytes: u64,
) -> Option<MemoryRoom> {
    let gpu = capabilities
        .gpu
        .as_ref()
        .filter(|gpu| offloaded && gpu.vendor.is_accelerated());
    let room = match gpu {
        Some(gpu) if gpu.accelerator_kind() == AcceleratorKind::Unified => MemoryRoom {
            source: MemorySource::MetalWorkingSet,
            reported: gib_to_bytes(gpu.vram_gb?),
            held: resident_bytes,
        },
        Some(gpu) if gpu.has_dedicated_memory() => MemoryRoom {
            source: MemorySource::GpuFree,
            reported: gib_to_bytes(gpu.free_vram_gb?).saturating_sub(FIT_TARGET_BYTES),
            held: resident_bytes,
        },
        // The CPU, or an integrated GPU or APU that draws on system RAM: the
        // RAM the OS reports available already leaves out what loaded models
        // hold, and checkpoints share that pool.
        _ => MemoryRoom {
            source: MemorySource::SystemRam,
            reported: capabilities
                .available_memory_bytes?
                .saturating_sub(FIT_TARGET_BYTES),
            held: 0,
        },
    };
    Some(room)
}

fn gib_to_bytes(gib: f64) -> u64 {
    (gib * BYTES_PER_GIB) as u64
}

/// The largest window at which a server of `weights` and `info` fits
/// `spare_bytes`: the trained length when that fits, else the largest whole
/// thousand of tokens below it that does; 0 when none does. `None` when the
/// header says neither what the cache costs nor how long the model was
/// trained for.
fn largest_window_within(
    weights: u64,
    info: &GgufModelInfo,
    spare_bytes: u64,
    buffers: ServerBuffers,
) -> Option<u32> {
    let trained = info.trained_context_length?;
    // Only whether the header can price a cache at all; `fits` prices it.
    info.shape
        .kv_cache_bytes(trained, buffers.kv_cache_quantization)?;
    let fits =
        |window: u32| footprint_from(weights, Some(info), window, buffers).total() <= spare_bytes;
    if fits(trained) {
        return Some(trained);
    }
    Some(
        (1..=trained / 1024)
            .rev()
            .map(|thousands| thousands * 1024)
            .find(|&window| fits(window))
            .unwrap_or(0),
    )
}

/// What a server would ask of this machine's memory. A hint for the user: it
/// never changes a saved window, and never stops a server from starting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryHint {
    /// What the server takes at the window it is launched with.
    pub needed: Footprint,
    /// What this machine reports it could have.
    pub room: MemoryRoom,
    /// The largest window that fits the room, up to the trained length;
    /// `None` when the header cannot say.
    pub fits_window: Option<u32>,
}

impl MemoryHint {
    /// Whether the server fits the room this machine reports.
    pub fn fits(self) -> bool {
        self.needed.total() <= self.room.spare()
    }

    /// Whether it fits at all, in the margin [`Self::fits`] keeps free.
    pub fn fits_in_margin(self) -> bool {
        self.room.holds(self.needed.total())
    }

    /// The numbers, for a server that failed to start or ran degraded, and
    /// what the user can do about them.
    pub fn describe(self) -> String {
        let needed = self.needed;
        let state = if needed.state > 0 {
            format!(" + {} recurrent state", gigabytes(needed.state))
        } else {
            String::new()
        };
        let checkpoints = if needed.checkpoints > 0 {
            format!(" + {} checkpoints", gigabytes(needed.checkpoints))
        } else {
            String::new()
        };
        let room = match self.room.source {
            MemorySource::MetalWorkingSet => format!(
                "this Mac's GPU working set is {}",
                gigabytes(self.room.reported)
            ),
            MemorySource::GpuFree => format!(
                "the GPU reports {} free, after the 1 GB llama.cpp keeps free",
                gigabytes(self.room.reported)
            ),
            MemorySource::SystemRam => format!(
                "the system reports {} of RAM available, after the 1 GB llama.cpp keeps free",
                gigabytes(self.room.reported)
            ),
        };
        let held = if self.room.held > 0 {
            format!(
                ", and other models hold {} of it",
                gigabytes(self.room.held)
            )
        } else {
            String::new()
        };
        let fit = match self.fits_window {
            Some(0) => " Not even its weights fit.".to_owned(),
            Some(window) if window < needed.window => {
                format!(" About {} tokens fit.", group_digits(window.into()))
            }
            _ => String::new(),
        };
        format!(
            "At {window} tokens this model needs about {total} ({weights} weights + {cache} \
             context{state}{checkpoints} + {compute} compute); {room}{held}.{fit} Lower its context length \
             in Settings → Models & AI → Models & Roles.",
            window = group_digits(needed.window.into()),
            total = gigabytes(needed.total()),
            weights = gigabytes(needed.weights),
            cache = gigabytes(needed.cache),
            compute = gigabytes(needed.compute),
        )
    }
}

/// The memory hint for a server started for `config`, beside the
/// `resident_bytes` other models hold on its device, from `info`, its
/// model's header as the caller read it. `None` when the platform does not
/// report its memory.
pub fn memory_hint(
    config: &SidecarConfig,
    capabilities: &SystemCapabilities,
    resident_bytes: u64,
    info: Option<&GgufModelInfo>,
) -> Option<MemoryHint> {
    let room = memory_room(capabilities, config.n_gpu_layers > 0, resident_bytes)?;
    let weights = resident_weight_bytes(&config.model_path).unwrap_or(0);
    Some(hint_for(
        weights,
        info,
        config.context_size,
        config.buffers(),
        room,
    ))
}

/// The arithmetic behind [`memory_hint`], separated from reading the disk so
/// it can be checked against known models.
pub(super) fn hint_for(
    weights: u64,
    info: Option<&GgufModelInfo>,
    window: u32,
    buffers: ServerBuffers,
    room: MemoryRoom,
) -> MemoryHint {
    // `GpuFree` is reported only for a GPU with memory of its own (see
    // `memory_room`), the case `GPUInfo::has_dedicated_memory` names.
    let buffers = match room.source {
        MemorySource::GpuFree => buffers.for_dedicated_gpu(),
        MemorySource::MetalWorkingSet | MemorySource::SystemRam => buffers,
    };
    MemoryHint {
        needed: footprint_from(weights, info, window, buffers),
        room,
        fits_window: info
            .and_then(|info| largest_window_within(weights, info, room.spare(), buffers)),
    }
}

/// Bytes in gigabytes to one decimal.
fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / BYTES_PER_GIB)
}

impl SidecarConfig {
    /// `model_path` with everything offloaded to the GPU, at the window its
    /// header says it was trained for; 0, which llama-server reads as the
    /// same, when the header does not say. Use `from_capabilities()` in
    /// production code paths so the offload matches the user's hardware.
    pub fn for_model(model_path: PathBuf) -> Self {
        let context_size = read_model_info(&model_path)
            .and_then(|info| info.trained_context_length)
            .unwrap_or(0);
        Self {
            model_path,
            n_gpu_layers: ALL_GPU_LAYERS,
            context_size,
            cpu_context_size: None,
            auto_window: false,
            mtp_capable: false,
            speculative_decoding: SpeculativeDecoding::Off,
            parallel_slots: None,
            seed: None,
            kv_cache_quantization: false,
            projector_path: None,
            pooling: None,
        }
    }

    /// Tokens to draft a step, when this server drafts with an MTP head:
    /// the user asked for it and the model has one.
    pub fn mtp_draft(&self) -> Option<u32> {
        match self.speculative_decoding {
            SpeculativeDecoding::MtpDraft { n_max } if self.mtp_capable => Some(n_max),
            _ => None,
        }
    }

    /// The same model with GPU offload disabled, for fallback attempts, at
    /// the window fitted to system RAM when none was saved.
    pub fn without_gpu_offload(&self) -> Self {
        Self {
            n_gpu_layers: 0,
            context_size: self.cpu_context_size.unwrap_or(self.context_size),
            cpu_context_size: None,
            ..self.clone()
        }
    }

    /// What sizes its buffers beside its window.
    pub fn buffers(&self) -> ServerBuffers {
        if let Some(pooling) = &self.pooling {
            return ServerBuffers::pooling(pooling.ubatch);
        }
        let slots = if self.mtp_draft().is_some() {
            Some(1)
        } else {
            self.parallel_slots.filter(|&s| s > 0)
        };
        ServerBuffers {
            kv_cache_quantization: self.kv_cache_quantization,
            micro_batch: MICRO_BATCH_TOKENS,
            ctx_checkpoints: CHAT_CTX_CHECKPOINTS,
            slots,
        }
    }

    /// Whether it holds memory on the GPU models are priced against.
    pub fn on_offload_gpu(&self) -> bool {
        let spare = self
            .pooling
            .as_ref()
            .is_some_and(|pooling| matches!(pooling.device, PoolingDevice::Spare(_)));
        self.n_gpu_layers > 0 && !spare
    }

    /// The same pooling server kept off that GPU: on the GPU `spare` names, or
    /// on the CPU.
    pub fn off_the_gpu(&self, spare: Option<&str>) -> Self {
        let mut config = match spare {
            Some(_) => self.clone(),
            None => self.without_gpu_offload(),
        };
        if let Some(pooling) = config.pooling.as_mut() {
            pooling.device = spare.map_or(PoolingDevice::Cpu, |device| {
                PoolingDevice::Spare(device.to_owned())
            });
        }
        config
    }

    /// `model_path` at a window of `context_size` tokens, every layer
    /// offloaded when the machine has an accelerator and none when it does
    /// not. The caller resolves the window.
    pub fn from_capabilities(
        model_path: PathBuf,
        capabilities: &SystemCapabilities,
        context_size: u32,
    ) -> Self {
        let has_accelerator = capabilities
            .gpu
            .as_ref()
            .map(|gpu| gpu.vendor.is_accelerated())
            .unwrap_or(false);

        Self {
            model_path,
            n_gpu_layers: if has_accelerator { ALL_GPU_LAYERS } else { 0 },
            context_size,
            cpu_context_size: None,
            auto_window: false,
            mtp_capable: false,
            speculative_decoding: SpeculativeDecoding::Off,
            parallel_slots: None,
            seed: None,
            kv_cache_quantization: false,
            projector_path: None,
            pooling: None,
        }
    }
}
