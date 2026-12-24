//! Architecture and tensor-layout support for the exact pinned local engine.
//! This is a format check against the bundled `llama-server` binary before
//! downloading gigabytes of weights.
use super::gguf_metadata::{
    is_integer, is_projector_gguf, is_secondary_split_gguf, read_integer, read_string, read_u32,
    read_u64, skip_value, value_type, GGUF_MAGIC,
};
use futures::StreamExt;
use lattice_core::domain::models::llm_architecture::{
    classify_llm_architecture, is_accompanying_file_architecture, LlmArchitectureSupport,
};
use lattice_core::shared::error::{AppError, Result, WithCauses};
use lattice_core::shared::http::may_forward_authorization;
use std::io::Cursor;
use std::time::Duration;

/// Initial HTTP Range block for GGUF header inspection (16 MiB). Most models
/// (including Qwen 3.5 / 3.8 with 248K-token vocabularies at ~10.6 MiB) fit in
/// this first Range request.
const INITIAL_HEADER_RANGE_BYTES: usize = 16 * 1024 * 1024;

/// Physical HTTP Range header-allocation guard (`64 MiB`, ~4× the 15.8 MiB
/// largest curated header documented in `model_management::header_source::MAX_HEADER_BYTES`).
/// Large-vocabulary and MoE GGUF headers exceeding 16 MiB expand progressively
/// (`16 MiB -> 32 MiB -> 64 MiB`) while preventing unbounded in-memory buffering
/// of multi-gigabyte model weight tensors.
const MAX_HEADER_RANGE_BYTES: usize = 64 * 1024 * 1024;

/// How long connecting, or a response going silent, may take before the
/// check gives up. A stall fails it, a slow link does not: the header can be
/// tens of MiB, so a deadline on the whole response would refuse a model to
/// anyone on a slow connection.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);

const PROGRESSIVE_HEADER_LIMITS: [usize; 3] = [
    INITIAL_HEADER_RANGE_BYTES,
    32 * 1024 * 1024,
    MAX_HEADER_RANGE_BYTES,
];
const DEFAULT_ALIGNMENT: u64 = 32;
const MAX_DIMS: u32 = 4;

/// Exact `(type_name, blck_size, type_size)` table from `ggml-org/llama.cpp`
/// `v0.7.0` (`GGML_TYPE_COUNT = 43`). Deprecated/removed slots have `blck_size = 0`.
const GGML_TYPE_TRAITS: [(&str, u64, u64); 43] = [
    ("f32", 1, 4),                // 0
    ("f16", 1, 2),                // 1
    ("q4_0", 32, 18),             // 2
    ("q4_1", 32, 20),             // 3
    ("deprecated", 0, 0),         // 4
    ("deprecated", 0, 0),         // 5
    ("q5_0", 32, 22),             // 6
    ("q5_1", 32, 24),             // 7
    ("q8_0", 32, 34),             // 8
    ("q8_1", 32, 36),             // 9
    ("q2_K", 256, 84),            // 10
    ("q3_K", 256, 110),           // 11
    ("q4_K", 256, 144),           // 12
    ("q5_K", 256, 176),           // 13
    ("q6_K", 256, 210),           // 14
    ("q8_K", 256, 292),           // 15
    ("iq2_xxs", 256, 66),         // 16
    ("iq2_xs", 256, 74),          // 17
    ("iq3_xxs", 256, 98),         // 18
    ("iq1_s", 256, 50),           // 19
    ("iq4_nl", 32, 18),           // 20
    ("iq3_s", 256, 110),          // 21
    ("iq2_s", 256, 82),           // 22
    ("iq4_xs", 256, 136),         // 23
    ("i8", 1, 1),                 // 24
    ("i16", 1, 2),                // 25
    ("i32", 1, 4),                // 26
    ("i64", 1, 8),                // 27
    ("f64", 1, 8),                // 28
    ("iq1_m", 256, 56),           // 29
    ("bf16", 1, 2),               // 30
    ("removed_q4_0_4_4", 0, 0),   // 31
    ("removed_q4_0_4_8", 0, 0),   // 32
    ("removed_q4_0_8_8", 0, 0),   // 33
    ("tq1_0", 256, 54),           // 34
    ("tq2_0", 256, 66),           // 35
    ("removed_iq4_nl_4_4", 0, 0), // 36
    ("removed_iq4_nl_4_8", 0, 0), // 37
    ("removed_iq4_nl_8_8", 0, 0), // 38
    ("mxfp4", 32, 17),            // 39
    ("nvfp4", 64, 36),            // 40
    ("q1_0", 128, 18),            // 41
    ("q2_0", 64, 18),             // 42
];

/// What role a GGUF file plays in a model download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GgufRole {
    /// Primary model weights (standalone GGUF or shard 1 of a split GGUF):
    /// must declare a standalone LLM `general.architecture` and include
    /// `blk.0.*` when transformer layers are present.
    PrimaryModel,
    /// Secondary split-GGUF shard (`*-00002-of-0000N.gguf` .. `N`, or
    /// `split.no > 0` in GGUF KV): omits `general.architecture` and `blk.0.*`,
    /// while still validating GGUF header and tensor types/offsets.
    SecondaryShard,
    /// Accompanying multimodal projector (`mmproj*.gguf` or `*-mmproj.gguf`):
    /// may declare an accompanying/sidecar architecture (such as `clip`) or
    /// omit `general.architecture` and `blk.0.*`, while still validating GGUF
    /// header and tensor types/offsets.
    Projector,
}

fn role_for_filename(filename: &str) -> GgufRole {
    if is_projector_gguf(filename) {
        GgufRole::Projector
    } else if is_secondary_split_gguf(filename) {
        GgufRole::SecondaryShard
    } else {
        GgufRole::PrimaryModel
    }
}

#[cfg(test)]
fn role_from_url(url: &str) -> GgufRole {
    let candidate = url::Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.path_segments()?.next_back().map(str::to_owned));
    match candidate {
        Some(segment) => role_for_filename(&segment),
        None => GgufRole::PrimaryModel,
    }
}

#[cfg(test)]
fn check_architecture(architecture: &str) -> Result<()> {
    check_architecture_for_role(architecture, GgufRole::PrimaryModel)
}

fn check_architecture_for_role(architecture: &str, role: GgufRole) -> Result<()> {
    if role == GgufRole::Projector && is_accompanying_file_architecture(architecture) {
        return Ok(());
    }
    match classify_llm_architecture(architecture) {
        LlmArchitectureSupport::Standalone => Ok(()),
        LlmArchitectureSupport::SidecarOnly if role == GgufRole::Projector => Ok(()),
        LlmArchitectureSupport::SidecarOnly => Err(AppError::InvalidInput(format!(
            "This GGUF file uses the '{architecture}' sidecar/codec architecture rather than a standalone language model. The model weights were not downloaded."
        ))),
        LlmArchitectureSupport::Unsupported => Err(AppError::InvalidInput(format!(
            "This model uses the '{architecture}' architecture, which Lattice's bundled local engine does not support. Update Lattice or choose a compatible model. The model weights were not downloaded."
        ))),
    }
}

#[derive(Debug)]
enum PrefixVerdict {
    Incomplete,
    Compatible,
    Rejected(AppError),
}

/// Inspect a bounded GGUF prefix as a primary standalone model.
#[cfg(test)]
fn inspect_prefix(bytes: &[u8]) -> PrefixVerdict {
    inspect_prefix_for(bytes, GgufRole::PrimaryModel)
}

/// Inspect a bounded GGUF prefix through both the key-value header and the
/// tensor info directory. Returns `Incomplete` when more prefix bytes are
/// needed, `Rejected` as soon as an incompatible header key or tensor entry is
/// seen, and `Compatible` only once the entire header and tensor table pass.
fn inspect_prefix_for(bytes: &[u8], role: GgufRole) -> PrefixVerdict {
    if bytes.len() < 4 {
        return PrefixVerdict::Incomplete;
    }
    let mut reader = Cursor::new(bytes);
    if read_u32(&mut reader) != Some(GGUF_MAGIC) {
        return PrefixVerdict::Rejected(AppError::InvalidInput(
            "Selected file is not a valid GGUF model. The model weights were not downloaded."
                .into(),
        ));
    }
    let Some(version) = read_u32(&mut reader) else {
        return PrefixVerdict::Incomplete;
    };
    if !(2..=3).contains(&version) {
        return PrefixVerdict::Rejected(AppError::InvalidInput(format!(
            "This GGUF file uses format version {version}, which Lattice's bundled local engine does not support. The model weights were not downloaded."
        )));
    }
    let Some(tensor_count) = read_u64(&mut reader) else {
        return PrefixVerdict::Incomplete;
    };
    let Some(kv_count) = read_u64(&mut reader) else {
        return PrefixVerdict::Incomplete;
    };
    if tensor_count > 100_000 || kv_count > 100_000 {
        return PrefixVerdict::Rejected(AppError::InvalidInput(
            "This GGUF header declares an invalid metadata or tensor count. The model weights were not downloaded.".into(),
        ));
    }

    let mut architecture: Option<String> = None;
    let mut alignment = DEFAULT_ALIGNMENT;
    let mut block_count: Option<u32> = None;
    let mut split_no: Option<u32> = None;

    for _ in 0..kv_count {
        let Some(key) = read_string(&mut reader) else {
            return PrefixVerdict::Incomplete;
        };
        let Some(kind) = read_u32(&mut reader) else {
            return PrefixVerdict::Incomplete;
        };

        if key.starts_with("prism.hadamard.") {
            return PrefixVerdict::Rejected(AppError::InvalidInput(
                "This model requires a fork-specific Hadamard activation rotation runtime (prism.hadamard metadata) that Lattice's bundled llama.cpp engine does not support. The model weights were not downloaded.".into(),
            ));
        }

        if key == "general.type" && kind == value_type::STRING {
            let Some(file_type) = read_string(&mut reader) else {
                return PrefixVerdict::Incomplete;
            };
            // llama.cpp's converter writes "mmproj" on projector files.
            let expected =
                file_type == "model" || (role == GgufRole::Projector && file_type == "mmproj");
            if !expected {
                return PrefixVerdict::Rejected(AppError::InvalidInput(format!(
                    "This GGUF file is a '{file_type}' artifact rather than a standalone language model. The file was not downloaded."
                )));
            }
            continue;
        }

        if key == "split.no" && is_integer(kind) {
            let Some(parsed) = read_integer(&mut reader, kind) else {
                return PrefixVerdict::Incomplete;
            };
            if let Some(no) = parsed {
                split_no = Some(no);
            }
            continue;
        }

        if key == "general.architecture" && kind == value_type::STRING {
            let Some(arch) = read_string(&mut reader) else {
                return PrefixVerdict::Incomplete;
            };
            if arch.is_empty() {
                return PrefixVerdict::Rejected(AppError::InvalidInput(
                    "This GGUF file declares an empty general.architecture. The model weights were not downloaded.".into(),
                ));
            }
            if let Err(err) = check_architecture_for_role(&arch, role) {
                return PrefixVerdict::Rejected(err);
            }
            architecture = Some(arch);
            continue;
        }

        if key == "general.alignment" && is_integer(kind) {
            let Some(parsed) = read_integer(&mut reader, kind) else {
                return PrefixVerdict::Incomplete;
            };
            match parsed.map(u64::from) {
                Some(val) if val > 0 && val.is_power_of_two() => alignment = val,
                _ => {
                    return PrefixVerdict::Rejected(AppError::InvalidInput(
                        "This GGUF file declares an invalid general.alignment. The model weights were not downloaded.".into(),
                    ));
                }
            }
            continue;
        }

        if key.ends_with(".block_count") && !key.contains(".vision.") && is_integer(kind) {
            let Some(parsed) = read_integer(&mut reader, kind) else {
                return PrefixVerdict::Incomplete;
            };
            if let Some(count) = parsed {
                block_count = Some(count);
            }
            continue;
        }

        if skip_value(&mut reader, kind).is_none() || reader.position() > bytes.len() as u64 {
            return PrefixVerdict::Incomplete;
        }
    }

    let is_secondary_shard = role == GgufRole::SecondaryShard || split_no.is_some_and(|no| no > 0);
    let requires_primary_model = role == GgufRole::PrimaryModel && !is_secondary_shard;

    if requires_primary_model {
        let Some(arch) = architecture else {
            return PrefixVerdict::Rejected(AppError::InvalidInput(
                "Could not determine this model's GGUF architecture from its header. Its compatibility is unknown, so the model weights were not downloaded.".into(),
            ));
        };
        if let Err(err) = check_architecture_for_role(&arch, role) {
            return PrefixVerdict::Rejected(err);
        }
    } else if let Some(arch) = architecture.as_deref() {
        if let Err(err) = check_architecture_for_role(arch, role) {
            return PrefixVerdict::Rejected(err);
        }
    }

    let mut expected_offset = 0u64;
    let mut has_any_blk_tensor = false;
    let mut has_blk_0_tensor = false;

    for _ in 0..tensor_count {
        let Some(name) = read_string(&mut reader) else {
            return PrefixVerdict::Incomplete;
        };
        let Some(n_dims) = read_u32(&mut reader) else {
            return PrefixVerdict::Incomplete;
        };
        if !(1..=MAX_DIMS).contains(&n_dims) {
            return PrefixVerdict::Rejected(AppError::InvalidInput(format!(
                "Tensor '{name}' has an invalid dimension count ({n_dims}). The model weights were not downloaded."
            )));
        }
        let mut ne = [1u64; 4];
        for dim in ne.iter_mut().take(n_dims as usize) {
            let Some(extent) = read_u64(&mut reader) else {
                return PrefixVerdict::Incomplete;
            };
            if extent == 0 {
                return PrefixVerdict::Rejected(AppError::InvalidInput(format!(
                    "Tensor '{name}' has a zero dimension in its GGUF header. The model weights were not downloaded."
                )));
            }
            *dim = extent;
        }
        let Some(tensor_type) = read_u32(&mut reader) else {
            return PrefixVerdict::Incomplete;
        };
        let Some(offset) = read_u64(&mut reader) else {
            return PrefixVerdict::Incomplete;
        };

        let Some((type_name, blck_size, type_size)) = usize::try_from(tensor_type)
            .ok()
            .and_then(|idx| GGML_TYPE_TRAITS.get(idx).copied())
            .filter(|(_, blck_size, _)| *blck_size > 0)
        else {
            return PrefixVerdict::Rejected(AppError::InvalidInput(format!(
                "This model uses an unsupported tensor quantization format (tensor '{name}' has ggml_type {tensor_type}, which Lattice's bundled llama.cpp engine does not support). Choose a standard GGUF quantization. The model weights were not downloaded."
            )));
        };

        if ne[0] % blck_size != 0 {
            return PrefixVerdict::Rejected(AppError::InvalidInput(format!(
                "Tensor '{name}' ({type_name}) has row width {}, which is not divisible by block size {blck_size} in Lattice's bundled llama.cpp engine. The model weights were not downloaded.",
                ne[0]
            )));
        }

        let Some(total_elements) = ne[0]
            .checked_mul(ne[1])
            .and_then(|n| n.checked_mul(ne[2]))
            .and_then(|n| n.checked_mul(ne[3]))
        else {
            return PrefixVerdict::Rejected(AppError::InvalidInput(format!(
                "Tensor '{name}' dimensions overflow in GGUF header. The model weights were not downloaded."
            )));
        };
        let Some(tensor_bytes) = (total_elements / blck_size).checked_mul(type_size) else {
            return PrefixVerdict::Rejected(AppError::InvalidInput(format!(
                "Tensor '{name}' byte size overflows in GGUF header. The model weights were not downloaded."
            )));
        };

        if offset != expected_offset {
            return PrefixVerdict::Rejected(AppError::InvalidInput(format!(
                "This model uses a non-standard '{type_name}' block layout (tensor '{name}' is at byte offset {offset}, expected {expected_offset} for stock llama.cpp). Choose a standard GGUF variant (such as g64 or Q4_K_M). The model weights were not downloaded."
            )));
        }

        let Some(padded_bytes) = tensor_bytes
            .checked_add(alignment - 1)
            .map(|n| (n / alignment) * alignment)
        else {
            return PrefixVerdict::Rejected(AppError::InvalidInput(format!(
                "Tensor '{name}' alignment padding overflows. The model weights were not downloaded."
            )));
        };
        let Some(next_offset) = expected_offset.checked_add(padded_bytes) else {
            return PrefixVerdict::Rejected(AppError::InvalidInput(format!(
                "Tensor '{name}' cumulative offset overflows. The model weights were not downloaded."
            )));
        };
        expected_offset = next_offset;

        if name.starts_with("blk.") {
            has_any_blk_tensor = true;
            if name.starts_with("blk.0.") {
                has_blk_0_tensor = true;
            }
        }
    }

    if requires_primary_model
        && (has_any_blk_tensor || block_count.unwrap_or(0) > 0)
        && tensor_count > 0
        && !has_blk_0_tensor
    {
        return PrefixVerdict::Rejected(AppError::InvalidInput(
            "This GGUF file only contains auxiliary or draft layers (missing base 'blk.0.*' transformer layers) and cannot be loaded as a standalone model. The model weights were not downloaded.".into(),
        ));
    }

    PrefixVerdict::Compatible
}

/// A request to the model host failed: say which step and why, in the log
/// and to the user. The URL is dropped first, since a signed CDN link carries
/// a credential.
fn request_failed(step: &str, error: reqwest::Error) -> AppError {
    let error = error.without_url();
    tracing::warn!(error = %WithCauses(&error), "{step}");
    AppError::Network(format!("{step}: {}. Please retry.", WithCauses(&error)))
}

async fn send_range_with_redirects(
    client: &reqwest::Client,
    original_url: &str,
    token: Option<&str>,
    range_start: usize,
    range_end_inclusive: usize,
) -> Result<reqwest::Response> {
    const MAX_REDIRECTS: usize = 10;
    let mut current_url = original_url.to_string();
    for hop in 0..=MAX_REDIRECTS {
        let mut request = client.get(&current_url).header(
            "Range",
            format!("bytes={range_start}-{range_end_inclusive}"),
        );
        if let Some(token) = token.filter(|_| may_forward_authorization(original_url, &current_url))
        {
            request = request.bearer_auth(token);
        }
        let response = request.send().await.map_err(|error| {
            request_failed(
                "Could not read the model header to check compatibility",
                error,
            )
        })?;
        if response.status().is_redirection() {
            if let Some(location) = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
            {
                if hop == MAX_REDIRECTS {
                    return Err(AppError::Network(
                        "The model compatibility check followed too many redirects. Please retry."
                            .into(),
                    ));
                }
                let base = url::Url::parse(&current_url).map_err(|error| {
                    AppError::Network(format!("The model download URL is invalid: {error}."))
                })?;
                current_url = base
                    .join(location)
                    .map_err(|error| {
                        AppError::Network(format!("The model redirect URL is invalid: {error}."))
                    })?
                    .to_string();
                continue;
            }
        }
        return Ok(response);
    }
    Err(AppError::Network(
        "Could not read the model header to check compatibility. Please retry.".into(),
    ))
}

/// Read a GGUF header prefix progressively (`16 MiB -> 32 MiB -> 64 MiB`),
/// including when a server ignores `Range`. Never buffer multi-gigabyte model
/// weights into memory to decide whether downloading is worthwhile.
#[cfg(test)]
pub(crate) async fn check_download(url: &str, token: Option<&str>) -> Result<()> {
    check_download_with_role(url, role_from_url(url), token).await
}

/// Like [`check_download`], classifying the file's [`GgufRole`] from its
/// planned `filename` (so split-GGUF secondary shards `*-00002-of-0000N.gguf`
/// and `mmproj` projectors are validated appropriately even behind opaque URLs).
pub(crate) async fn check_download_for_file(
    url: &str,
    filename: &str,
    token: Option<&str>,
) -> Result<()> {
    check_download_with_role(url, role_for_filename(filename), token).await
}

async fn check_download_with_role(url: &str, role: GgufRole, token: Option<&str>) -> Result<()> {
    let client = lattice_core::shared::http::reqwest_client_builder()
        .connect_timeout(STALL_TIMEOUT)
        .read_timeout(STALL_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| request_failed("Could not start the model compatibility check", error))?;

    let mut prefix = Vec::new();
    let mut next_check_at = 1usize;

    for &window_limit in &PROGRESSIVE_HEADER_LIMITS {
        if prefix.len() >= window_limit {
            continue;
        }
        let range_start = prefix.len();
        let response =
            send_range_with_redirects(&client, url, token, range_start, window_limit - 1).await?;

        if range_start > 0 && response.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            break;
        }
        if !response.status().is_success() {
            return Err(AppError::Network(format!(
                "The model compatibility check failed (HTTP {}). Check access to the selected model and retry.",
                response.status().as_u16()
            )));
        }

        // If the server ignored Range on the first request (200 OK), stream up to
        // MAX_HEADER_RANGE_BYTES from this single response instead of issuing
        // follow-up Range requests.
        let effective_limit = if range_start == 0 && response.status() == reqwest::StatusCode::OK {
            MAX_HEADER_RANGE_BYTES
        } else {
            window_limit
        };

        let mut skip_leading = if range_start > 0 && response.status() == reqwest::StatusCode::OK {
            range_start
        } else {
            0
        };

        let remote_total = response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit('/').next())
            .and_then(|total| total.parse::<usize>().ok());

        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| {
                request_failed("The model header download was interrupted", error)
            })?;
            let slice = if skip_leading > 0 {
                let skipped = skip_leading.min(chunk.len());
                skip_leading -= skipped;
                chunk.get(skipped..).unwrap_or_default()
            } else {
                chunk.as_ref()
            };
            if slice.is_empty() {
                continue;
            }
            prefix.extend(
                slice
                    .iter()
                    .take(effective_limit.saturating_sub(prefix.len())),
            );
            if prefix.len() >= next_check_at || prefix.len() == effective_limit {
                match inspect_prefix_for(&prefix, role) {
                    PrefixVerdict::Compatible => return Ok(()),
                    PrefixVerdict::Rejected(err) => return Err(err),
                    PrefixVerdict::Incomplete => {
                        let step = (prefix.len() / 2).clamp(16 * 1024, 512 * 1024);
                        next_check_at = prefix.len().saturating_add(step).min(effective_limit);
                    }
                }
            }
            if prefix.len() == effective_limit {
                break;
            }
        }

        if prefix.len() < effective_limit
            || effective_limit == MAX_HEADER_RANGE_BYTES
            || remote_total.is_some_and(|total| prefix.len() >= total)
        {
            break;
        }
    }

    match inspect_prefix_for(&prefix, role) {
        PrefixVerdict::Compatible => Ok(()),
        PrefixVerdict::Rejected(err) => Err(err),
        PrefixVerdict::Incomplete => Err(AppError::InvalidInput(
            "Could not verify this model's GGUF header and tensor layout. Its compatibility is unknown, so the model weights were not downloaded.".into(),
        )),
    }
}

#[cfg(test)]
mod tests;
