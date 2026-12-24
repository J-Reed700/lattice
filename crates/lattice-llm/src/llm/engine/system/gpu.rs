//! GPU detection and capabilities.

use lattice_core::domain::models::fit::AcceleratorKind;
use lattice_core::shared::process::BoundCommand;
use serde::{Deserialize, Serialize};
use sysinfo::{Components, System};

/// GPU vendor/type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GPUVendor {
    /// Apple Silicon (M1, M2, M3, etc.) with Metal
    Apple,
    /// NVIDIA GPU (backend availability is platform-specific)
    Nvidia,
    /// AMD GPU (backend availability is platform-specific)
    AMD,
    /// Intel integrated graphics (backend availability is platform-specific)
    Intel,
    /// Unknown or unsupported GPU
    Unknown,
}

impl GPUVendor {
    /// Get the acceleration backend name for this vendor.
    pub fn backend_name(&self) -> &'static str {
        match self {
            GPUVendor::Apple => "metal",
            GPUVendor::Nvidia => "gpu",
            GPUVendor::AMD => "gpu",
            GPUVendor::Intel => "gpu",
            GPUVendor::Unknown => "cpu",
        }
    }

    pub fn is_accelerated(&self) -> bool {
        !matches!(self, GPUVendor::Unknown)
    }
}

/// Whether a GPU of `vendor` named `name` runs from system RAM, told by its
/// name since neither `--list-devices` nor the OS heuristics give a type.
/// Intel and AMD ship both integrated parts and discrete cards, so only a
/// name known to be a card counts as one; an unrecognised name is treated as
/// integrated, the conservative reading (its cache is RAM the machine loses).
/// Nvidia has no integrated desktop parts; Apple is unified, not "integrated".
pub(super) fn is_integrated_gpu(vendor: GPUVendor, name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    match vendor {
        GPUVendor::Intel => !is_intel_card(&name),
        GPUVendor::AMD => !is_amd_card(&name),
        _ => false,
    }
}

/// Every Arc A-series part is a card. The B-series is not: `B5xx`, `B7xx` and
/// the two-digit Arc Pro models are cards, while `B3xx` is the graphics inside
/// a Core Ultra processor, as are `Arc 140V` and a bare `Arc Graphics`.
fn is_intel_card(name: &str) -> bool {
    has_token(name, "arc")
        && tokens(name).any(|token| {
            let Some((series, model)) = token.split_at_checked(1) else {
                return false;
            };
            let model = model.strip_suffix('m').unwrap_or(model);
            if model.is_empty() || !model.bytes().all(|byte| byte.is_ascii_digit()) {
                return false;
            }
            match series {
                "a" => true,
                "b" => model.len() == 2 || model.starts_with(['5', '7']),
                _ => false,
            }
        })
}

/// `R7` and `HD` name both cards and processor graphics, so those two count
/// only with the model number of a card.
fn is_amd_card(name: &str) -> bool {
    let after = |line: &'static str| {
        tokens(name)
            .zip(tokens(name).skip(1))
            .filter(move |(token, _)| *token == line)
            .map(|(_, model)| model)
    };
    [
        "radeon pro",
        "radeon(tm) pro",
        "firepro",
        "instinct",
        "radeon vii",
    ]
    .iter()
    .any(|line| name.contains(line))
        || has_prefixed_model_token(name, "rx")
        || has_token(name, "r9")
        || after("r7").any(is_r7_card_model)
        || after("hd").any(is_hd_card_model)
}

/// `R7 370` and `R7 M260` are cards; `R7 Graphics` is an APU.
fn is_r7_card_model(model: &str) -> bool {
    model
        .strip_prefix('m')
        .unwrap_or(model)
        .starts_with(|ch: char| ch.is_ascii_digit())
}

/// The HD cards new enough to run Vulkan: `HD 77xx` to `79xx` and `85xx` to
/// `89xx`. An APU in those ranges carries a `D` or `G` suffix (`HD 8670D`).
fn is_hd_card_model(model: &str) -> bool {
    model
        .strip_suffix('m')
        .unwrap_or(model)
        .parse::<u16>()
        .is_ok_and(|number| matches!(number, 7700..=7999 | 8500..=8999))
}

/// GPU information and capabilities.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GPUInfo {
    /// GPU vendor/type
    pub vendor: GPUVendor,

    /// GPU model name (e.g., "Apple M1 Pro", "NVIDIA GeForce RTX 3080")
    pub name: String,

    /// VRAM in GB (if detectable)
    pub vram_gb: Option<f64>,

    /// Memory the device reported free when the sidecar probed it, in GB.
    /// Only the sidecar's own probe reports it.
    #[serde(default)]
    pub free_vram_gb: Option<f64>,

    /// Compute capability or architecture version
    pub compute_capability: Option<String>,
}

impl GPUInfo {
    /// Where this GPU's memory lives: the one classification every memory
    /// estimate shares (see [`AcceleratorKind::classify`]).
    pub fn accelerator_kind(&self) -> AcceleratorKind {
        AcceleratorKind::classify(
            self.vendor == GPUVendor::Apple,
            is_integrated_gpu(self.vendor, &self.name),
        )
    }

    /// Whether this is an accelerator with memory of its own, separate from
    /// system RAM. False for Apple (unified), AMD/Intel integrated parts and
    /// APUs, and when there is no accelerator at all.
    pub fn has_dedicated_memory(&self) -> bool {
        self.vendor.is_accelerated() && self.accelerator_kind().has_dedicated_memory()
    }
}

/// Detect GPU information for the current system.
///
/// This is a best-effort detection that may not work on all systems: it has
/// no sidecar to ask, so it uses the heuristics below. Falls back to CPU-only
/// if GPU cannot be detected.
pub async fn detect_gpu() -> Option<GPUInfo> {
    detect_apple_silicon().await.or_else(detect_gpu_sysinfo)
}

/// The authoritative form: asks the sidecar that will do the offloading,
/// which reports only devices ggml can use. Prefer it wherever a
/// [`SidecarRuntime`](crate::llm::engine::sidecar_manager::SidecarRuntime) is
/// in reach; the heuristics below are for when it cannot run.
pub async fn detect_gpu_with_sidecar(
    runtime: &crate::llm::engine::sidecar_manager::SidecarRuntime,
    devices: &super::backend_devices::BackendDevices,
) -> Option<GPUInfo> {
    if let Some(gpu) = gpu_from_devices(devices.detect(runtime).await) {
        return Some(gpu);
    }
    detect_apple_silicon().await.or_else(detect_gpu_sysinfo)
}

/// The device a server offloads to decides.
fn gpu_from_devices(devices: &[super::backend_devices::BackendDevice]) -> Option<GPUInfo> {
    let device = super::backend_devices::offload_device(devices)?;

    Some(GPUInfo {
        vendor: device.vendor(),
        name: device.name.clone(),
        // Apple's unified memory reports the whole working set here, which is
        // what llama.cpp budgets against, so it is the right number for both.
        vram_gb: (device.total_mib > 0).then(|| device.total_gb()),
        free_vram_gb: (device.total_mib > 0).then(|| device.free_mib as f64 / 1024.0),
        compute_capability: Some(device.backend().to_string()),
    })
}

/// Every Apple Silicon Mac has a Metal GPU, known at compile time. Probing
/// fails there: `sysinfo` names the sensors `PMU tdieN` and returns an empty
/// CPU brand string, which the heuristics below cannot read.
async fn detect_apple_silicon() -> Option<GPUInfo> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return None;
    }

    Some(GPUInfo {
        vendor: GPUVendor::Apple,
        name: apple_silicon_name().await,
        vram_gb: None,
        free_vram_gb: None,
        compute_capability: None,
    })
}

/// The chip name is cosmetic — it reaches logs and the settings screen, never a
/// decision — so an unreadable one falls back to a generic label.
async fn apple_silicon_name() -> String {
    BoundCommand::new("/usr/sbin/sysctl")
        .args(["-n", "machdep.cpu.brand_string"])
        .output()
        .await
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|brand| brand.trim().to_string())
        .filter(|brand| !brand.is_empty())
        .map(|brand| format!("{brand} GPU"))
        .unwrap_or_else(|| "Apple Silicon GPU".to_string())
}

fn detect_gpu_sysinfo() -> Option<GPUInfo> {
    // Intel macOS sidecars have no GPU backend, even when sysinfo sees a GPU.
    if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        return None;
    }
    let components = Components::new_with_refreshed_list();
    let mut system = System::new();
    system.refresh_cpu();

    let mut name = components
        .iter()
        .map(|component| component.label())
        .find(|label| is_gpu_label(label))
        .map(|label| label.to_string());

    if name.is_none() {
        let cpu_brand = system.global_cpu_info().brand().to_string();
        if cpu_brand.to_lowercase().contains("apple") {
            name = Some(format!("{cpu_brand} GPU"));
        }
    }

    let name = name?;
    // A sensor label can look GPU-ish ("GPU 1") without naming a vendor. That is
    // not evidence of no GPU, so fall back to the CPU brand rather than
    // concluding the machine has none.
    let mut vendor = map_vendor_from_name(&name);
    let mut name = name;
    if vendor == GPUVendor::Unknown {
        let cpu_brand = system.global_cpu_info().brand().to_string();
        vendor = map_vendor_from_name(&cpu_brand);
        if vendor == GPUVendor::Unknown {
            return None;
        }
        name = format!("{cpu_brand} GPU");
    }

    Some(GPUInfo {
        vendor,
        name,
        vram_gb: None,
        free_vram_gb: None,
        compute_capability: None,
    })
}

pub(super) fn map_vendor_from_name(name: &str) -> GPUVendor {
    let lower = name.to_ascii_lowercase();
    // Check explicit discrete/integrated vendors before Apple Silicon M-series
    // tokens so cards like "NVIDIA Quadro M2000M", "Tesla M10", or "AMD Radeon
    // R9 M290X" are never misclassified as Apple Metal.
    if lower.contains("nvidia")
        || lower.contains("geforce")
        || lower.contains("rtx")
        || lower.contains("gtx")
        || lower.contains("quadro")
        || lower.contains("tesla")
    {
        GPUVendor::Nvidia
    } else if lower.contains("amd")
        || lower.contains("radeon")
        || lower.contains("instinct")
        || lower.contains("firepro")
        || has_prefixed_model_token(&lower, "rx")
        || lower.contains("vega")
    {
        GPUVendor::AMD
    } else if !lower.contains("xeon")
        && (lower.contains("intel")
            || has_token(&lower, "arc")
            || has_token(&lower, "iris")
            || has_token(&lower, "uhd")
            || has_token(&lower, "xe"))
    {
        GPUVendor::Intel
    } else if lower.contains("apple") || has_apple_m_series_token(&lower) {
        GPUVendor::Apple
    } else {
        GPUVendor::Unknown
    }
}

/// The words of a device name, without punctuation or gaps.
fn tokens(name: &str) -> impl Iterator<Item = &str> {
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
}

fn has_token(lower: &str, needle: &str) -> bool {
    tokens(lower).any(|token| token == needle)
}

fn has_prefixed_model_token(lower: &str, prefix: &str) -> bool {
    tokens(lower).any(|token| {
        token
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(|ch: char| ch.is_ascii_digit()))
    })
}

fn has_apple_m_series_token(lower: &str) -> bool {
    tokens(lower).any(|token| matches!(token, "m1" | "m2" | "m3" | "m4" | "m5"))
}

fn is_gpu_label(label: &str) -> bool {
    let lower = label.to_ascii_lowercase();
    lower.contains("gpu")
        || lower.contains("nvidia")
        || lower.contains("geforce")
        || lower.contains("rtx")
        || lower.contains("gtx")
        || lower.contains("amd")
        || lower.contains("radeon")
        || (!lower.contains("xeon")
            && (lower.contains("intel")
                || has_token(&lower, "arc")
                || has_token(&lower, "iris")
                || has_token(&lower, "uhd")
                || has_token(&lower, "xe")))
        || lower.contains("apple")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_gpu_vendor_backend() {
        assert_eq!(GPUVendor::Apple.backend_name(), "metal");
        assert_eq!(GPUVendor::Nvidia.backend_name(), "gpu");
        assert_eq!(GPUVendor::AMD.backend_name(), "gpu");
        assert_eq!(GPUVendor::Intel.backend_name(), "gpu");
        assert_eq!(GPUVendor::Unknown.backend_name(), "cpu");
    }

    #[test]
    fn map_vendor_handles_nvidia_amd_m_series_and_apple_m4_m5() {
        assert_eq!(
            map_vendor_from_name("NVIDIA Quadro M2000M"),
            GPUVendor::Nvidia
        );
        assert_eq!(map_vendor_from_name("NVIDIA Tesla M10"), GPUVendor::Nvidia);
        assert_eq!(map_vendor_from_name("AMD Radeon R9 M290X"), GPUVendor::AMD);
        assert_eq!(map_vendor_from_name("Intel Arc A770"), GPUVendor::Intel);
        assert_eq!(map_vendor_from_name("Apple M4 Max"), GPUVendor::Apple);
        assert_eq!(map_vendor_from_name("M5 Pro"), GPUVendor::Apple);
    }

    fn gpu(vendor: GPUVendor, name: &str) -> GPUInfo {
        GPUInfo {
            vendor,
            name: name.to_string(),
            vram_gb: None,
            free_vram_gb: None,
            compute_capability: None,
        }
    }

    #[test]
    fn only_a_gpu_with_memory_of_its_own_is_dedicated() {
        for (vendor, name) in [
            (GPUVendor::Nvidia, "NVIDIA GeForce RTX 4090"),
            (GPUVendor::Nvidia, "NVIDIA GeForce RTX 4070 Laptop GPU"),
            (GPUVendor::AMD, "AMD Radeon RX 7900 XTX"),
            (GPUVendor::AMD, "AMD Radeon PRO W7900"),
            (GPUVendor::Intel, "Intel(R) Arc(TM) A770 Graphics"),
        ] {
            let gpu = gpu(vendor, name);
            assert_eq!(gpu.accelerator_kind(), AcceleratorKind::Dedicated, "{name}");
            assert!(gpu.has_dedicated_memory(), "{name}");
        }
    }

    #[test]
    fn integrated_gpus_and_apus_share_system_memory() {
        for (vendor, name) in [
            (GPUVendor::AMD, "AMD Radeon(TM) Graphics"),
            (GPUVendor::AMD, "AMD Radeon 780M Graphics"),
            (GPUVendor::Intel, "Intel(R) Iris(R) Xe Graphics"),
            (GPUVendor::Intel, "Intel(R) UHD Graphics 770"),
        ] {
            let gpu = gpu(vendor, name);
            assert_eq!(
                gpu.accelerator_kind(),
                AcceleratorKind::Integrated,
                "{name}"
            );
            assert!(!gpu.has_dedicated_memory(), "{name}");
        }
    }

    #[test]
    fn apple_is_unified_and_an_unknown_gpu_is_not_dedicated() {
        let apple = gpu(GPUVendor::Apple, "Apple M3 Max GPU");
        assert_eq!(apple.accelerator_kind(), AcceleratorKind::Unified);
        assert!(!apple.has_dedicated_memory());
        assert!(!gpu(GPUVendor::Unknown, "mystery").has_dedicated_memory());
    }

    #[tokio::test]
    async fn test_detect_gpu() {
        let _gpu_info = detect_gpu().await;
    }

    /// The failure this guards against was silent: detection returned `None`,
    /// the sidecar started CPU-only, and the only symptom was everything being
    /// slow. On a Mac that can run Metal, saying "no accelerator" is wrong.
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[tokio::test]
    async fn apple_silicon_always_reports_an_accelerator() {
        let info = detect_gpu().await.expect("Apple Silicon always has Metal");
        assert_eq!(info.vendor, GPUVendor::Apple);
        assert!(info.vendor.is_accelerated());
        assert!(!info.name.is_empty());
    }

    /// Thermal sensors on macOS are named `PMU tdieN` and the CPU brand comes
    /// back empty, which is exactly the input that produced the bug.
    #[tokio::test]
    async fn sensorless_machine_does_not_decide_there_is_no_gpu_on_apple_silicon() {
        assert_eq!(map_vendor_from_name("PMU tdie8"), GPUVendor::Unknown);
        assert_eq!(map_vendor_from_name(""), GPUVendor::Unknown);
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        assert!(detect_apple_silicon().await.is_some());
    }

    /// A vendorless "GPU" sensor label does not abort detection.
    #[test]
    fn a_vendorless_gpu_label_is_still_a_gpu_label() {
        assert!(is_gpu_label("GPU 1"));
        assert_eq!(map_vendor_from_name("GPU 1"), GPUVendor::Unknown);
    }

    #[test]
    fn xeon_cpus_are_never_misclassified_as_intel_gpus() {
        for label in [
            "Intel(R) Xeon(R) Gold 6248 CPU",
            "Intel(R) Xeon(R) W-2245",
            "Xeon E5-2690 v4",
        ] {
            assert!(!is_gpu_label(label), "label={label}");
            assert_eq!(map_vendor_from_name(label), GPUVendor::Unknown, "{label}");
        }
        assert!(is_gpu_label("Intel(R) Iris(R) Xe Graphics"));
        assert_eq!(
            map_vendor_from_name("Intel(R) Iris(R) Xe Graphics"),
            GPUVendor::Intel
        );
        assert_eq!(map_vendor_from_name("Xe Graphics"), GPUVendor::Intel);
    }

    #[test]
    fn expanded_amd_and_intel_discrete_cards_are_classified_as_dedicated() {
        for (vendor, name) in [
            (GPUVendor::AMD, "AMD Instinct MI300X"),
            (GPUVendor::AMD, "AMD Radeon VII"),
            (GPUVendor::AMD, "AMD Radeon R9 290X"),
            (GPUVendor::AMD, "AMD Radeon R7 370"),
            (GPUVendor::AMD, "AMD Radeon(TM) R7 M260"),
            (GPUVendor::AMD, "AMD Radeon HD 7970"),
            (GPUVendor::AMD, "RX 7900 XTX"),
            (GPUVendor::AMD, "RX7800XT"),
            (GPUVendor::AMD, "AMD Radeon(TM) PRO W7900"),
            (GPUVendor::Intel, "Intel(R) Arc(TM) B580 Graphics"),
            (GPUVendor::Intel, "Intel(R) Arc(TM) B770 Graphics"),
            (GPUVendor::Intel, "Intel(R) Arc(TM) A370M Graphics"),
            (GPUVendor::Intel, "Intel(R) Arc(TM) Pro B60 Graphics"),
        ] {
            let info = gpu(vendor, name);
            assert_eq!(
                info.accelerator_kind(),
                AcceleratorKind::Dedicated,
                "{name}"
            );
            assert!(info.has_dedicated_memory(), "{name}");
        }
        // Processor graphics share those product names and stay integrated.
        for (vendor, name) in [
            (GPUVendor::Intel, "Intel(R) Arc(TM) Graphics"),
            (GPUVendor::Intel, "Intel(R) Arc(TM) 140V GPU"),
            (GPUVendor::Intel, "Intel(R) Arc(TM) Pro 140T GPU"),
            (GPUVendor::Intel, "Intel(R) Arc(TM) B390 GPU"),
            (GPUVendor::Intel, "Intel(R) Arc(TM) B370 GPU"),
            (GPUVendor::AMD, "AMD Radeon(TM) R7 Graphics"),
            (GPUVendor::AMD, "AMD Radeon HD 8670D"),
            (GPUVendor::AMD, "AMD Radeon HD 8400"),
            (GPUVendor::AMD, "AMD Radeon(TM) Graphics"),
            (GPUVendor::AMD, "AMD Radeon 780M Graphics"),
            (GPUVendor::AMD, "AMD Radeon Vega 8 Graphics"),
        ] {
            let info = gpu(vendor, name);
            assert_eq!(
                info.accelerator_kind(),
                AcceleratorKind::Integrated,
                "{name}"
            );
            assert!(!info.has_dedicated_memory(), "{name}");
        }
    }
}
