//! System capabilities detection module.
//!
//! Detects hardware capabilities (RAM, GPU, CPU) to enable intelligent
//! model selection and performance optimization.

pub mod backend_devices;
pub mod capabilities;
pub mod gpu;
pub mod machine_profile;
pub mod platform;

pub use backend_devices::{BackendDevice, BackendDevices};
pub use capabilities::{detect_capabilities, detect_capabilities_with_sidecar, SystemCapabilities};
pub use gpu::{detect_gpu, GPUInfo, GPUVendor};
pub use platform::Platform;
