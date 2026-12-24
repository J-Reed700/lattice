//! A minimal reader for the GGUF header: what a model was trained for and
//! what a server of it costs in memory. Context sizing needs the model's own
//! `context_length`, since asking for more makes llama.cpp silently
//! rope-scale. Only the key/value header and the tensor list are parsed; an
//! unreadable file yields `None` and the caller sizes from hardware alone.

use lattice_core::domain::models::fit::{ModelShape, PerLayer};
use std::fs::File;
use std::io::{BufReader, Read, Seek};
use std::path::Path;

pub(super) const GGUF_MAGIC: u32 = 0x4655_4747; // "GGUF", little-endian

/// GGUF metadata value types, as written in the header.
pub(super) mod value_type {
    pub const UINT8: u32 = 0;
    pub const INT8: u32 = 1;
    pub const UINT16: u32 = 2;
    pub const INT16: u32 = 3;
    pub const UINT32: u32 = 4;
    pub const INT32: u32 = 5;
    pub const FLOAT32: u32 = 6;
    pub const BOOL: u32 = 7;
    pub const STRING: u32 = 8;
    pub const ARRAY: u32 = 9;
    pub const UINT64: u32 = 10;
    pub const INT64: u32 = 11;
    pub const FLOAT64: u32 = 12;
}

/// What the header says about a model, as far as context sizing cares.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GgufModelInfo {
    /// `general.architecture`, e.g. `llama`, `qwen3`.
    pub architecture: Option<String>,
    /// `{architecture}.context_length`: the window the model was trained for.
    pub trained_context_length: Option<u32>,
    /// Whether `tokenizer.chat_template` in the GGUF header declares tool-calling
    /// markers (`tools`, `tool_call`, or `tool_calls`).
    pub chat_template_supports_tools: bool,
    /// Whether `tokenizer.chat_template` in the GGUF header declares thinking
    /// markers (`enable_thinking`, `<think>`, or `</think>`).
    pub chat_template_supports_thinking: bool,
    /// `{architecture}.pooling_type` (llama.cpp's `LLM_KV_POOLING_TYPE`): how
    /// an embedding model pools its token states. 0 none, 1 mean, 2 CLS,
    /// 3 last, 4 rank. Absent in a chat model.
    pub pooling_type: Option<u32>,
    /// `general.file_type` (`LLM_KV_GENERAL_FILE_TYPE`): the weights'
    /// precision as llama.cpp's `llama_ftype`, 1 for F16.
    pub file_type: Option<u32>,
    /// `split.no` (0-based shard index) for split GGUF files; `None` for single-file GGUFs.
    pub split_no: Option<u32>,
    /// `split.count` (total shard count) for split GGUF files; `None` for single-file GGUFs.
    pub split_count: Option<u32>,
    /// Bytes of the file that stay in RAM however many layers are offloaded.
    pub cpu_weight_bytes: u64,
    /// The memory facts of the header in the core's one description, which prices a server.
    pub shape: ModelShape,
}

impl GgufModelInfo {
    /// Whether the GGUF metadata indicates this model supports native tool calling
    /// in `llama-server` (either via its embedded Jinja `tokenizer.chat_template`
    /// or its architecture family).
    pub fn supports_tool_calling(&self) -> bool {
        if self.chat_template_supports_tools {
            return true;
        }
        matches!(
            self.architecture.as_deref(),
            Some("qwen2" | "qwen3" | "qwen3moe" | "qwen35" | "qwen35moe" | "gemma4")
        )
    }

    /// Whether the GGUF metadata indicates this model supports native thinking
    /// (either via its embedded Jinja `tokenizer.chat_template` or a known
    /// thinking-capable architecture family).
    pub fn supports_thinking(&self) -> bool {
        if self.chat_template_supports_thinking {
            return true;
        }
        self.architecture.as_deref().is_some_and(|arch| {
            let lower = arch.to_ascii_lowercase();
            // Note: `deepseek2` is shared by non-thinking DeepSeek-V2/V3 chat models,
            // so DeepSeek-R1 is detected via `chat_template_supports_thinking` (`<think>`).
            matches!(
                lower.as_str(),
                "qwen3" | "qwen3moe" | "qwen35" | "qwen35moe" | "laguna" | "gpt-oss"
            )
        })
    }
}

/// Whether a Jinja `chat_template` declares native thinking markers
/// (`enable_thinking`, `<think>`, or `</think>`). Used for both local GGUF
/// headers (`tokenizer.chat_template`) and remote llama-server `/props`.
pub fn chat_template_supports_thinking(template: &str) -> bool {
    template.contains("enable_thinking")
        || template.contains("<think>")
        || template.contains("</think>")
}

/// Whether a local model file name belongs to a known thinking-capable model
/// family. Used only when a local GGUF header is unreadable; remote
/// llama-server endpoints detect thinking from `/props` `chat_template`.
pub fn model_name_supports_thinking(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "qwen3",
        "laguna",
        "deepseek-r1",
        "deepseek_r1",
        "qwq",
        "gpt-oss",
    ]
    .iter()
    .any(|family| lower.contains(family))
}

/// Whether the model file at `path` supports native thinking: its parsed GGUF
/// `info` says so (via chat template or architecture), or, when the header
/// could not establish an architecture, its file name matches a known thinking
/// family.
pub fn file_supports_thinking(path: &Path, info: Option<&GgufModelInfo>) -> bool {
    if let Some(info) = info {
        if info.supports_thinking() {
            return true;
        }
        // Header outranks file name once an architecture was read.
        if info.architecture.is_some() {
            return false;
        }
    }
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(model_name_supports_thinking)
}

/// Whether the model file at `path` can call tools: the curated catalog says
/// so by its file name, or `info`, its header, does.
pub fn file_supports_tool_calling(path: &Path, info: Option<&GgufModelInfo>) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(lattice_core::domain::models::curated::chat_model_file_supports_tool_calling)
        || info.is_some_and(GgufModelInfo::supports_tool_calling)
}

/// Parse a llama.cpp split-GGUF shard filename (`<stem>-0000K-of-0000N.gguf`),
/// returning `(stem, shard_index_1_based, total_shards)` when `filename` is a
/// multi-shard GGUF file (`1 <= K <= N`, `N > 1`).
pub(crate) fn parse_split_gguf_filename(filename: &str) -> Option<(&str, usize, usize)> {
    let base = filename.rsplit('/').next().unwrap_or(filename);
    let base = base.rsplit('\\').next().unwrap_or(base);
    let (without_ext, ext) = base.rsplit_once('.')?;
    if !ext.eq_ignore_ascii_case("gguf") {
        return None;
    }
    let (prefix, total_str) = without_ext.rsplit_once("-of-")?;
    let (stem, index_str) = prefix.rsplit_once('-')?;
    if stem.is_empty() || index_str.len() != 5 || total_str.len() != 5 {
        return None;
    }
    if !index_str.bytes().all(|b| b.is_ascii_digit())
        || !total_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let index: usize = index_str.parse().ok()?;
    let total: usize = total_str.parse().ok()?;
    (index >= 1 && total > 1 && index <= total).then_some((stem, index, total))
}

/// True when `filename` is a secondary split-GGUF shard (`*-00002-of-0000N.gguf` .. `N`).
pub(crate) fn is_secondary_split_gguf(filename: &str) -> bool {
    parse_split_gguf_filename(filename).is_some_and(|(_, index, _)| index > 1)
}

/// True when `filename` is an accompanying multimodal projector GGUF (`mmproj*.gguf` or `*-mmproj.gguf`).
pub(crate) fn is_projector_gguf(filename: &str) -> bool {
    let base = filename.rsplit('/').next().unwrap_or(filename);
    let base = base.rsplit('\\').next().unwrap_or(base);
    let lower = base.to_ascii_lowercase();
    lower.ends_with(".gguf") && lower.contains("mmproj")
}

/// Read what the GGUF header says about a model.
///
/// Returns `None` when the file cannot be read or is not GGUF. A truncated or
/// unfamiliar header yields whatever was learned before the reader gave up,
/// because a partial answer is still better than a guess. When `path` is a
/// secondary split-GGUF shard (`*-00002-of-0000N.gguf`) that omits model-level
/// metadata, this falls back to sibling shard 1 if present on disk.
pub fn read_model_info(path: &Path) -> Option<GgufModelInfo> {
    let file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    let info = read_model_info_from(file, file_len)?;
    if info.architecture.is_none() {
        if let Some(file_name) = path.file_name().and_then(|name| name.to_str()) {
            if let Some((stem, index, total)) = parse_split_gguf_filename(file_name) {
                if index > 1 {
                    let shard1 = path.with_file_name(format!("{stem}-00001-of-{total:05}.gguf"));
                    if let Ok(primary_file) = File::open(&shard1) {
                        if let Ok(meta) = primary_file.metadata() {
                            if let Some(primary_info) =
                                read_model_info_from(primary_file, meta.len())
                            {
                                return Some(primary_info);
                            }
                        }
                    }
                }
            }
        }
    }
    Some(info)
}

/// Read what the GGUF header says about a model from any seekable reader of a file `file_len`
/// bytes long, such as a header fetched by HTTP range request.
pub fn read_model_info_from<R: Read + Seek>(reader: R, file_len: u64) -> Option<GgufModelInfo> {
    let mut reader = BufReader::new(reader);

    if read_u32(&mut reader)? != GGUF_MAGIC {
        return None;
    }
    let version = read_u32(&mut reader)?;
    if !(2..=3).contains(&version) {
        // v1 wrote 32-bit lengths. No model ships it any more, and guessing at
        // the layout would be worse than declining to answer.
        return None;
    }

    let tensor_count = read_u64(&mut reader)?;
    let kv_count = read_u64(&mut reader)?;

    let mut architecture = None;
    let mut context_lengths: Vec<(String, u32)> = Vec::new();
    let mut info = GgufModelInfo::default();

    let mut pairs = 0..kv_count;
    for _ in pairs.by_ref() {
        let Some(key) = read_string(&mut reader) else {
            break;
        };
        let Some(kind) = read_u32(&mut reader) else {
            break;
        };

        if key == "general.architecture" && kind == value_type::STRING {
            architecture = read_string(&mut reader);
            continue;
        }

        if key == "tokenizer.chat_template" && kind == value_type::STRING {
            let Some(template) = read_string(&mut reader) else {
                break;
            };
            info.chat_template_supports_tools = template.contains("tools")
                || template.contains("tool_call")
                || template.contains("tool_calls");
            info.chat_template_supports_thinking = chat_template_supports_thinking(&template);
            continue;
        }

        // Numbers and short lists of them are kept; everything else, the
        // tokenizer vocabularies above all, is skipped without being
        // materialised.
        let Some(value) = read_value(&mut reader, kind) else {
            break;
        };

        // Sizing keys are `{architecture}.{name}`. A longer prefix, such as a
        // vision tower's `{architecture}.vision.block_count`, is not the
        // language model's.
        if key == "general.file_type" {
            if let Value::Number(file_type) = value {
                info.file_type = Some(file_type);
            }
            continue;
        }
        if key == "split.no" {
            if let Value::Number(split_no) = value {
                info.split_no = Some(split_no);
            }
            continue;
        }
        if key == "split.count" {
            if let Value::Number(split_count) = value {
                info.split_count = Some(split_count);
            }
            continue;
        }

        let Some((_, name)) = key.split_once('.') else {
            continue;
        };
        match (name, value) {
            ("context_length", Value::Number(length)) => context_lengths.push((key, length)),
            ("block_count", Value::Number(count)) => info.shape.block_count = Some(count),
            ("attention.head_count_kv", value) => info.shape.head_count_kv = value.per_layer(),
            ("attention.head_count", value) => info.shape.head_count = value.per_layer(),
            ("attention.key_length", Value::Number(length)) => info.shape.key_length = Some(length),
            ("attention.value_length", Value::Number(length)) => {
                info.shape.value_length = Some(length);
            }
            ("attention.key_length_swa", Value::Number(length)) => {
                info.shape.key_length_swa = Some(length);
            }
            ("attention.value_length_swa", Value::Number(length)) => {
                info.shape.value_length_swa = Some(length);
            }
            ("embedding_length", Value::Number(length)) => {
                info.shape.embedding_length = Some(length)
            }
            ("attention.sliding_window", Value::Number(window)) => {
                info.shape.sliding_window = Some(window);
            }
            ("attention.sliding_window_pattern", Value::Numbers(flags)) => {
                info.shape.sliding_window_pattern =
                    Some(flags.iter().map(|&flag| flag != 0).collect());
            }
            ("full_attention_interval", Value::Number(interval)) => {
                info.shape.full_attention_interval = Some(interval);
            }
            ("nextn_predict_layers", Value::Number(count)) => {
                info.shape.nextn_predict_layers = Some(count);
            }
            ("attention.shared_kv_layers", Value::Number(count)) => {
                info.shape.shared_kv_layers = Some(count);
            }
            ("feed_forward_length", value) => {
                info.shape.feed_forward_length = value.per_layer().and_then(|ff| ff.widest());
            }
            ("ssm.conv_kernel", Value::Number(width)) => info.shape.ssm_conv_kernel = Some(width),
            ("ssm.state_size", Value::Number(size)) => info.shape.ssm_state_size = Some(size),
            ("ssm.group_count", Value::Number(count)) => info.shape.ssm_group_count = Some(count),
            ("ssm.inner_size", Value::Number(size)) => info.shape.ssm_inner_size = Some(size),
            ("pooling_type", Value::Number(pooling)) => info.pooling_type = Some(pooling),
            _ => {}
        }
    }

    // A header the reader gave up on leaves it mid-value, short of the list.
    if pairs.is_empty() {
        info.cpu_weight_bytes = cpu_weight_bytes(&mut reader, tensor_count, file_len).unwrap_or(0);
    }

    // Prefer the key that belongs to this architecture; a file with exactly one
    // `.context_length` is unambiguous even when the architecture is missing.
    let trained_context_length = architecture
        .as_ref()
        .and_then(|arch| {
            let wanted = format!("{arch}.context_length");
            context_lengths
                .iter()
                .find(|(key, _)| *key == wanted)
                .map(|(_, length)| *length)
        })
        .or(match context_lengths.as_slice() {
            [(_, length)] => Some(*length),
            _ => None,
        });

    Some(GgufModelInfo {
        architecture,
        trained_context_length,
        ..info
    })
}

/// The bytes of the file llama.cpp keeps in RAM at any offload, from the
/// tensor list `reader` stands at: the input embedding, unless the model ties
/// its output to it, which sends a copy to the GPU and so the whole file. A
/// tensor's size is the distance to the next offset, which holds for every
/// quantization.
fn cpu_weight_bytes<R: Read + Seek>(
    reader: &mut BufReader<R>,
    tensor_count: u64,
    file_len: u64,
) -> Option<u64> {
    let mut offsets = Vec::new();
    let mut embedding = None;
    let mut untied = false;
    for _ in 0..tensor_count {
        let name = read_string(reader)?;
        for _ in 0..read_u32(reader)? {
            read_u64(reader)?;
        }
        read_u32(reader)?;
        let offset = read_u64(reader)?;
        offsets.push(offset);
        match name.as_str() {
            "token_embd.weight" => embedding = Some(offset),
            "output.weight" => untied = true,
            _ => {}
        }
    }
    if !untied {
        return Some(0);
    }
    let start = embedding?;
    let data_bytes = file_len.saturating_sub(reader.stream_position().ok()?);
    let end = offsets
        .into_iter()
        .filter(|&offset| offset > start)
        .min()
        .unwrap_or(data_bytes);
    Some(end.saturating_sub(start))
}

pub(super) fn read_exact<const N: usize>(reader: &mut impl Read) -> Option<[u8; N]> {
    let mut buffer = [0u8; N];
    reader.read_exact(&mut buffer).ok()?;
    Some(buffer)
}

pub(super) fn read_u32(reader: &mut impl Read) -> Option<u32> {
    read_exact::<4>(reader).map(u32::from_le_bytes)
}

pub(super) fn read_u64(reader: &mut impl Read) -> Option<u64> {
    read_exact::<8>(reader).map(u64::from_le_bytes)
}

pub(super) fn read_string(reader: &mut impl Read) -> Option<String> {
    let length = read_u64(reader)?;
    // A corrupt length must not turn into a multi-gigabyte allocation.
    if length > 1 << 20 {
        return None;
    }
    let mut bytes = vec![0u8; usize::try_from(length).ok()?];
    reader.read_exact(&mut bytes).ok()?;
    String::from_utf8(bytes).ok()
}

/// A header value, as far as sizing cares.
enum Value {
    Number(u32),
    /// A list of numbers short enough to be one per layer.
    Numbers(Vec<u32>),
    /// Anything else: text, a float, a number past `u32`, a long list. It has
    /// already been read past.
    Other,
}

impl Value {
    fn per_layer(self) -> Option<PerLayer> {
        match self {
            Self::Number(value) => Some(PerLayer::Uniform(value)),
            Self::Numbers(values) => Some(PerLayer::Layers(values)),
            Self::Other => None,
        }
    }
}

/// The longest list kept as per-layer values. llama.cpp allows 512 layers; a
/// tokenizer's token-type list runs to hundreds of thousands and is skipped.
const MAX_PER_LAYER_VALUES: u64 = 4096;

/// Read a value of the given type. `None` only when the header itself cannot
/// be read past, which ends the scan.
fn read_value(reader: &mut impl Read, kind: u32) -> Option<Value> {
    if kind == value_type::ARRAY {
        let element_type = read_u32(reader)?;
        let count = read_u64(reader)?;
        if !is_integer(element_type) || count > MAX_PER_LAYER_VALUES {
            skip_elements(reader, element_type, count)?;
            return Some(Value::Other);
        }
        let mut values = Vec::new();
        let mut all_fit = true;
        for _ in 0..count {
            match read_integer(reader, element_type)? {
                Some(value) => values.push(value),
                None => all_fit = false,
            }
        }
        return Some(if all_fit {
            Value::Numbers(values)
        } else {
            Value::Other
        });
    }
    if is_integer(kind) {
        return Some(read_integer(reader, kind)?.map_or(Value::Other, Value::Number));
    }
    skip_value(reader, kind)?;
    Some(Value::Other)
}

pub(super) fn is_integer(kind: u32) -> bool {
    matches!(
        kind,
        value_type::UINT8
            | value_type::INT8
            | value_type::UINT16
            | value_type::INT16
            | value_type::UINT32
            | value_type::INT32
            | value_type::UINT64
            | value_type::INT64
            | value_type::BOOL
    )
}

/// Read an integer of the given type, widened to `u32`. The outer `None` means
/// the header could not be read; the inner one a value no count or length
/// could be, negative or past `u32`, which has still been read past.
pub(super) fn read_integer(reader: &mut impl Read, kind: u32) -> Option<Option<u32>> {
    let value = match kind {
        value_type::UINT8 | value_type::BOOL => i128::from(read_exact::<1>(reader)?[0]),
        value_type::INT8 => i128::from(i8::from_le_bytes(read_exact::<1>(reader)?)),
        value_type::UINT16 => i128::from(u16::from_le_bytes(read_exact::<2>(reader)?)),
        value_type::INT16 => i128::from(i16::from_le_bytes(read_exact::<2>(reader)?)),
        value_type::UINT32 => i128::from(read_u32(reader)?),
        value_type::INT32 => i128::from(i32::from_le_bytes(read_exact::<4>(reader)?)),
        value_type::UINT64 => i128::from(read_u64(reader)?),
        value_type::INT64 => i128::from(i64::from_le_bytes(read_exact::<8>(reader)?)),
        _ => return None,
    };
    Some(u32::try_from(value).ok())
}

fn fixed_value_width(kind: u32) -> Option<u64> {
    match kind {
        value_type::UINT8 | value_type::INT8 | value_type::BOOL => Some(1),
        value_type::UINT16 | value_type::INT16 => Some(2),
        value_type::UINT32 | value_type::INT32 | value_type::FLOAT32 => Some(4),
        value_type::UINT64 | value_type::INT64 | value_type::FLOAT64 => Some(8),
        _ => None,
    }
}

/// Advance past a value the caller does not need.
pub(super) fn skip_value(reader: &mut impl Read, kind: u32) -> Option<()> {
    if let Some(width) = fixed_value_width(kind) {
        return skip_bytes(reader, width);
    }
    match kind {
        value_type::STRING => {
            let length = read_u64(reader)?;
            skip_bytes(reader, length)
        }
        value_type::ARRAY => {
            let element_type = read_u32(reader)?;
            let count = read_u64(reader)?;
            skip_elements(reader, element_type, count)
        }
        _ => None,
    }
}

/// Advance past the elements of an array whose type and count are read.
fn skip_elements(reader: &mut impl Read, element_type: u32, count: u64) -> Option<()> {
    // GGUF arrays are flat. Reject corrupt recursion/lengths before
    // inspecting an untrusted remote header or local model file.
    if element_type == value_type::ARRAY || count > 1_000_000 {
        return None;
    }
    if let Some(width) = fixed_value_width(element_type) {
        return skip_bytes(reader, count.checked_mul(width)?);
    }
    for _ in 0..count {
        skip_value(reader, element_type)?;
    }
    Some(())
}

/// Read past `length` bytes. A seek would be shorter to write, but seeking a
/// `BufReader` throws its buffer away: a vocabulary of 250,000 strings then
/// costs a million system calls, seconds for every header read. `None` when
/// the header ends first.
fn skip_bytes(reader: &mut impl Read, length: u64) -> Option<()> {
    let skipped = std::io::copy(&mut reader.by_ref().take(length), &mut std::io::sink()).ok()?;
    (skipped == length).then_some(())
}

/// [`ModelFileInspector`] that reads the GGUF key/value header.
#[derive(Debug, Default, Clone, Copy)]
pub struct GgufFileInspector;

impl lattice_core::application::ports::ModelFileInspector for GgufFileInspector {
    fn trained_context_length(&self, path: &Path) -> Option<u32> {
        read_model_info(path).and_then(|info| info.trained_context_length)
    }

    fn supports_tool_calling(&self, path: &Path) -> Option<bool> {
        let info = read_model_info(path);
        let supports = file_supports_tool_calling(path, info.as_ref());
        (supports || info.is_some()).then_some(supports)
    }
}

#[cfg(test)]
mod tests;
