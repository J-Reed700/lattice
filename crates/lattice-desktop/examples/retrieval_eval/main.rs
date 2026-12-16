//! Retrieval evaluation harness.
//!
//! Run:
//! ```text
//! LATTICE_EMBED_GGUF=/path/to/Qwen3-Embedding-0.6B-f16.gguf \
//! cargo run --example retrieval_eval -- \
//!     [--mode embedding|production] [--top-k N] \
//!     [--compression none|i8|mrl<DIMS>|mrl<DIMS>-i8] \
//!     [--rrf-k K] [--weights VECTOR,KEYWORD] \
//!     [--fts-header column|concat] [--fts-header-weight W] [--rerank-depth N] \
//!     DATASET_JSON [RERANKER]
//! ```
//!
//! The embedding model runs as the app runs it: a llama-server this process
//! starts for `LATTICE_EMBED_GGUF`, with the flags the app's sidecar gets.
//! Embedding mode needs only the GGUF; production mode's `SemanticChunker`
//! still reads the `tokenizer.json` beside it. `LATTICE_LLAMA_SERVER` names
//! the binary; without it, the bundled build in `binaries/` is used.
//!
//! `RERANKER` is a reranker GGUF, served the same way as the app serves it
//! (`llama-server --reranking`).
//!
//! `--mode embedding` (the default) keeps the historical behaviour: rank documents by the
//! maximum passage cosine of the raw embedding model, optionally reranking the top-48 pool.
//!
//! `--mode production` runs chat's library search instead: the indexer's contextual chunking, a
//! USearch HNSW index, an in-memory SQLite FTS5 table, and `HybridSearchUseCase` — the one
//! orchestrator chat, the tool executor and the search page run — with its reciprocal-rank
//! fusion (k = 10), chat's cross-encoder stage when a reranker is given, and the chat feature's
//! section-neighbour context. The prompt carries passages by budget, not by count, so the
//! harness derives a budget the way the app derives its hit count, inverted: `top_k` passages of
//! the fixture's mean length. The `top_k` hits keep their ranks, and each hit's unseen neighbours
//! follow them only as far as the room the hits leave. `chunk_ranked_ids` lists the hits, then
//! the carried context, so passage recall at `top_k` measures the hits and at twice `top_k` what
//! the prompt would see; each row also records `budget_chars` and `carried_neighbors`.
//!
//! `--fts-header` and `--fts-header-weight` choose where the chunk's context prefix sits in the
//! lexical index and how `bm25()` weighs it; `concat` reproduces the index before the header had
//! its own column. `--rerank-depth` sets how many fused candidates the cross-encoder scores and
//! widens the pool to at least that many.
//!
//! `--compression` selects the stored vector layout under measurement. It is
//! production-only, because it describes the index, which embedding mode does not build.
//! Every default reproduces the historical behaviour exactly.

mod production;

use lattice::features::embedding::llama_cpp::LlamaEmbeddingService;
use lattice::features::search::engine::llama_reranker::LlamaReranker;
use lattice::features::search::engine::reranker::{fuse_rerank_order, Reranker};
use lattice::infrastructure::vector_index::{VectorIndexCompression, VectorQuantization};
use lattice::interfaces::di::modules::standalone::{open_gguf, StandaloneServers};
use lattice_core::application::contracts::search::FusionStrategy;
use lattice_core::application::ports::EmbeddingPort;
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

#[derive(Deserialize)]
pub struct Document {
    pub id: String,
    /// Absent in the starter fixture; the synthetic library supplies one per document.
    #[serde(default)]
    pub title: Option<String>,
    pub text: String,
}

#[derive(Deserialize)]
pub struct Query {
    pub id: String,
    pub text: String,
}

#[derive(Deserialize)]
pub struct Dataset {
    pub documents: Vec<Document>,
    pub queries: Vec<Query>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Embedding,
    Production,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Embedding => "embedding",
            Mode::Production => "production",
        }
    }
}

/// How the index stores vectors, before the embedding dimension is known.
///
/// `--compression i8` means "full dimension, quantized", and the full dimension
/// is a property of the loaded checkpoint, so the CLI token cannot be turned
/// into a [`VectorIndexCompression`] until the model is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompressionSpec {
    /// Store the embedding as produced: full dimension, `f32`.
    None,
    /// `dims: None` keeps the model's full dimension and quantizes only.
    Truncated {
        dims: Option<usize>,
        quantization: VectorQuantization,
    },
}

impl CompressionSpec {
    pub fn resolve(self, dimension: usize) -> VectorIndexCompression {
        match self {
            CompressionSpec::None => VectorIndexCompression::None,
            CompressionSpec::Truncated { dims, quantization } => {
                VectorIndexCompression::truncated(dims.unwrap_or(dimension), quantization)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FusionKind {
    ReciprocalRank,
    #[default]
    AdaptiveReciprocalRank,
    ConvexCombination,
    AdaptiveConvexCombination,
}

const FUSION_KINDS: &[(&str, FusionKind)] = &[
    ("rrf", FusionKind::ReciprocalRank),
    ("adaptive-rrf", FusionKind::AdaptiveReciprocalRank),
    ("cc", FusionKind::ConvexCombination),
    ("adaptive-cc", FusionKind::AdaptiveConvexCombination),
];

impl FusionKind {
    fn parse(value: &str) -> Result<Self, String> {
        FUSION_KINDS
            .iter()
            .find_map(|(name, kind)| (*name == value).then_some(*kind))
            .ok_or_else(|| {
                let choices = FUSION_KINDS
                    .iter()
                    .map(|(name, _)| format!("'{name}'"))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("unknown fusion '{value}'; expected one of {choices}")
            })
    }

    pub fn label(self) -> &'static str {
        FUSION_KINDS
            .iter()
            .find_map(|(name, kind)| (*kind == self).then_some(*name))
            .unwrap_or("unknown")
    }

    pub fn into_strategy(self, rrf_k: f32) -> FusionStrategy {
        match self {
            Self::ReciprocalRank => FusionStrategy::ReciprocalRank { k: rrf_k },
            Self::AdaptiveReciprocalRank => FusionStrategy::AdaptiveReciprocalRank { k: rrf_k },
            Self::ConvexCombination => FusionStrategy::ConvexCombination,
            Self::AdaptiveConvexCombination => FusionStrategy::AdaptiveConvexCombination,
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Args {
    pub mode: Mode,
    pub top_k: usize,
    pub compression: CompressionSpec,
    pub fusion: FusionSpec,
    pub fusion_kind: FusionKind,
    pub chunker: production::ChunkerMode,
    pub fts_header: production::FtsHeader,
    pub rerank_depth: Option<usize>,
    pub dataset: PathBuf,
    pub reranker: Option<PathBuf>,
}

const USAGE: &str = "usage: LATTICE_EMBED_GGUF=MODEL_GGUF retrieval_eval \
                     [--mode embedding|production] [--top-k N] \
                     [--compression none|i8|mrl<DIMS>|mrl<DIMS>-i8] \
                     [--fusion rrf|adaptive-rrf|cc|adaptive-cc] \
                     [--chunker structured|legacy] \
                     [--rrf-k K] [--weights VECTOR,KEYWORD] \
                     [--fts-header column|concat] [--fts-header-weight W] [--rerank-depth N] \
                     DATASET_JSON [RERANKER]";

/// How the production hybrid path fuses its vector and BM25 branches.
///
/// The defaults are the application's: RRF at `k = 10` with the 0.7 / 0.3
/// branch weights every hybrid request carries (`SearchRequestDto::hybrid`).
/// Weights of `1,1` reproduce plain unweighted RRF.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FusionSpec {
    pub rrf_k: f32,
    pub vector_weight: f32,
    pub keyword_weight: f32,
}

impl Default for FusionSpec {
    fn default() -> Self {
        Self {
            rrf_k: lattice_core::shared::constants::DEFAULT_RRF_K,
            vector_weight: 0.7,
            keyword_weight: 0.3,
        }
    }
}

fn parse_weights(value: &str) -> Result<(f32, f32), String> {
    let unknown =
        || format!("--weights expects VECTOR,KEYWORD as two non-negative numbers, got '{value}'");
    let (vector, keyword) = value.split_once(',').ok_or_else(unknown)?;
    let vector: f32 = vector.trim().parse().map_err(|_| unknown())?;
    let keyword: f32 = keyword.trim().parse().map_err(|_| unknown())?;
    if vector.is_nan() || keyword.is_nan() || vector < 0.0 || keyword < 0.0 {
        return Err(unknown());
    }
    if vector + keyword <= 0.0 {
        return Err(unknown());
    }
    Ok((vector, keyword))
}

/// Chunk candidates requested per query in production mode. Document-level metrics need
/// several distinct documents in the pool, so this is deliberately wider than the reported k.
const DEFAULT_TOP_K: usize = 50;

/// Parse a `--compression` token. `i8` alone quantizes at the model's own
/// dimension; `mrl<DIMS>` truncates and keeps `f32`; `mrl<DIMS>-i8` does both.
pub fn parse_compression(value: &str) -> Result<CompressionSpec, String> {
    let unknown = || {
        format!(
            "unknown compression '{value}'; expected 'none', 'i8', 'mrl<DIMS>', or 'mrl<DIMS>-i8'"
        )
    };
    if value == "none" {
        return Ok(CompressionSpec::None);
    }
    if value == "i8" {
        return Ok(CompressionSpec::Truncated {
            dims: None,
            quantization: VectorQuantization::I8,
        });
    }
    let (head, quantization) = match value.strip_suffix("-i8") {
        Some(head) => (head, VectorQuantization::I8),
        None => (value, VectorQuantization::F32),
    };
    let dims = head
        .strip_prefix("mrl")
        .ok_or_else(unknown)?
        .parse::<usize>()
        .map_err(|_| unknown())?;
    if dims == 0 {
        return Err("--compression dims must be greater than zero".to_owned());
    }
    Ok(CompressionSpec::Truncated {
        dims: Some(dims),
        quantization,
    })
}

pub fn parse_args<I: IntoIterator<Item = String>>(raw: I) -> Result<Args, String> {
    let mut mode = Mode::Embedding;
    let mut top_k = DEFAULT_TOP_K;
    // Left unset until the whole line is read: `--mode` may follow the flag it
    // constrains, so "production only" cannot be decided inside the loop.
    let mut compression: Option<CompressionSpec> = None;
    let mut fusion_kind: Option<FusionKind> = None;
    let mut chunker: Option<production::ChunkerMode> = None;
    let mut rrf_k: Option<f32> = None;
    let mut weights: Option<(f32, f32)> = None;
    let mut fts_concat: Option<bool> = None;
    let mut header_weight: Option<f64> = None;
    let mut rerank_depth: Option<usize> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut remaining = raw.into_iter();
    while let Some(argument) = remaining.next() {
        let (flag, inline) = match argument.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => {
                (flag.to_owned(), Some(value.to_owned()))
            }
            _ => (argument.clone(), None),
        };
        match flag.as_str() {
            "--mode" => {
                let value = inline
                    .or_else(|| remaining.next())
                    .ok_or_else(|| "--mode requires a value".to_owned())?;
                mode = match value.as_str() {
                    "embedding" => Mode::Embedding,
                    "production" => Mode::Production,
                    other => {
                        return Err(format!(
                            "unknown mode '{other}'; expected 'embedding' or 'production'"
                        ))
                    }
                };
            }
            "--top-k" => {
                let value = inline
                    .or_else(|| remaining.next())
                    .ok_or_else(|| "--top-k requires a value".to_owned())?;
                top_k = value
                    .parse()
                    .map_err(|_| format!("--top-k expects a positive integer, got '{value}'"))?;
                if top_k == 0 {
                    return Err("--top-k must be greater than zero".to_owned());
                }
            }
            "--compression" => {
                let value = inline
                    .or_else(|| remaining.next())
                    .ok_or_else(|| "--compression requires a value".to_owned())?;
                compression = Some(parse_compression(&value)?);
            }
            "--fusion" => {
                let value = inline
                    .or_else(|| remaining.next())
                    .ok_or_else(|| "--fusion requires a value".to_owned())?;
                fusion_kind = Some(FusionKind::parse(&value)?);
            }
            "--chunker" => {
                let value = inline
                    .or_else(|| remaining.next())
                    .ok_or_else(|| "--chunker requires a value".to_owned())?;
                chunker = Some(match value.as_str() {
                    "structured" => production::ChunkerMode::Structured,
                    "legacy" => production::ChunkerMode::Legacy,
                    other => {
                        return Err(format!(
                            "unknown chunker '{other}'; expected 'structured' or 'legacy'"
                        ))
                    }
                });
            }
            "--rrf-k" => {
                let value = inline
                    .or_else(|| remaining.next())
                    .ok_or_else(|| "--rrf-k requires a value".to_owned())?;
                let parsed: f32 = value
                    .parse()
                    .map_err(|_| format!("--rrf-k expects a positive number, got '{value}'"))?;
                if parsed.is_nan() || parsed <= 0.0 {
                    return Err("--rrf-k must be greater than zero".to_owned());
                }
                rrf_k = Some(parsed);
            }
            "--weights" => {
                let value = inline
                    .or_else(|| remaining.next())
                    .ok_or_else(|| "--weights requires a value".to_owned())?;
                weights = Some(parse_weights(&value)?);
            }
            "--fts-header" => {
                let value = inline
                    .or_else(|| remaining.next())
                    .ok_or_else(|| "--fts-header requires a value".to_owned())?;
                fts_concat = Some(match value.as_str() {
                    "column" => false,
                    "concat" => true,
                    other => {
                        return Err(format!(
                            "unknown fts header '{other}'; expected 'column' or 'concat'"
                        ))
                    }
                });
            }
            "--fts-header-weight" => {
                let value = inline
                    .or_else(|| remaining.next())
                    .ok_or_else(|| "--fts-header-weight requires a value".to_owned())?;
                let parsed: f64 = value.parse().map_err(|_| {
                    format!("--fts-header-weight expects a non-negative number, got '{value}'")
                })?;
                if !parsed.is_finite() || parsed < 0.0 {
                    return Err("--fts-header-weight must be a non-negative number".to_owned());
                }
                header_weight = Some(parsed);
            }
            "--rerank-depth" => {
                let value = inline
                    .or_else(|| remaining.next())
                    .ok_or_else(|| "--rerank-depth requires a value".to_owned())?;
                let parsed: usize = value.parse().map_err(|_| {
                    format!("--rerank-depth expects a positive integer, got '{value}'")
                })?;
                if parsed == 0 {
                    return Err("--rerank-depth must be greater than zero".to_owned());
                }
                rerank_depth = Some(parsed);
            }
            other if other.starts_with("--") => {
                return Err(format!("unknown flag '{other}'\n{USAGE}"))
            }
            _ => positional.push(argument),
        }
    }
    if !(1..=2).contains(&positional.len()) {
        return Err(USAGE.to_owned());
    }
    // These describe the index and the fusion, and embedding mode builds
    // neither. Silently ignoring them would report a run the flags did not ask
    // for under a row that claims they were set.
    if mode == Mode::Embedding {
        if compression.is_some() {
            return Err("--compression is only available in --mode production".to_owned());
        }
        if fusion_kind.is_some() || chunker.is_some() {
            return Err(
                "--fusion and --chunker are only available in --mode production".to_owned(),
            );
        }
        if rrf_k.is_some() || weights.is_some() {
            return Err("--rrf-k and --weights are only available in --mode production".to_owned());
        }
        if fts_concat.is_some() || header_weight.is_some() || rerank_depth.is_some() {
            return Err(
                "--fts-header, --fts-header-weight and --rerank-depth are only available in \
                 --mode production"
                    .to_owned(),
            );
        }
    }
    // A weight for a column the concatenated layout leaves empty would be recorded on every row
    // while changing nothing.
    if fts_concat == Some(true) && header_weight.is_some() {
        return Err("--fts-header-weight has no effect with --fts-header concat".to_owned());
    }
    if rerank_depth.is_some() && positional.len() < 2 {
        return Err("--rerank-depth needs a RERANKER".to_owned());
    }
    let fts_header = if fts_concat == Some(true) {
        production::FtsHeader::Concat
    } else {
        production::FtsHeader::Column {
            weight: header_weight
                .unwrap_or(lattice::features::search::engine::fts_query::HEADER_BM25_WEIGHT),
        }
    };
    let default_fusion = FusionSpec::default();
    let (vector_weight, keyword_weight) =
        weights.unwrap_or((default_fusion.vector_weight, default_fusion.keyword_weight));
    let dataset = positional.first().ok_or_else(|| USAGE.to_owned())?.clone();
    Ok(Args {
        mode,
        top_k,
        compression: compression.unwrap_or(CompressionSpec::None),
        fusion: FusionSpec {
            rrf_k: rrf_k.unwrap_or(default_fusion.rrf_k),
            vector_weight,
            keyword_weight,
        },
        fusion_kind: fusion_kind.unwrap_or_default(),
        chunker: chunker.unwrap_or_default(),
        fts_header,
        rerank_depth,
        dataset: PathBuf::from(dataset),
        reranker: positional.get(1).map(PathBuf::from),
    })
}

/// Retrieval-side abstention signal: the best score and how far it stands above rank five.
/// A confident answer has a high top score and a wide gap; a corpus miss has neither.
pub fn score_summary(scores: &[f32]) -> (f32, f32) {
    let top = scores.first().copied().unwrap_or(0.0);
    let fifth = scores
        .get(4)
        .or_else(|| scores.last())
        .copied()
        .unwrap_or(0.0);
    (top, top - fifth)
}

/// Collapse a chunk-level ranking to its document ranking, keeping the best-ranked chunk
/// per document. This is how every downstream metric attributes a chunk hit to a document.
pub fn documents_in_order<'a, I: IntoIterator<Item = (&'a str, f32)>>(
    chunks: I,
) -> (Vec<String>, Vec<f32>) {
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    let mut scores = Vec::new();
    for (document_id, score) in chunks {
        if seen.insert(document_id.to_owned()) {
            ids.push(document_id.to_owned());
            scores.push(score);
        }
    }
    (ids, scores)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = parse_args(std::env::args().skip(1))?;
    let dataset: Dataset = serde_json::from_slice(&std::fs::read(&args.dataset)?)?;
    let gguf = std::env::var_os("LATTICE_EMBED_GGUF")
        .ok_or_else(|| format!("set LATTICE_EMBED_GGUF to the embedding GGUF\n{USAGE}"))?;
    let gguf = Path::new(&gguf);
    let model = Arc::new(open_gguf(gguf).await?);
    let reranker: Option<Arc<dyn Reranker>> = match &args.reranker {
        Some(path)
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("gguf")) =>
        {
            Some(Arc::new(LlamaReranker::new(
                path,
                Arc::new(StandaloneServers::from_env()),
            )?))
        }
        Some(path) => {
            return Err(format!("the reranker must be a .gguf file, got {}", path.display()).into())
        }
        None => None,
    };
    match args.mode {
        Mode::Embedding => run_embedding(&model, &dataset, reranker.as_ref()).await,
        Mode::Production => {
            // The `SemanticChunker`'s tokenizer, which sits beside the GGUF.
            let tokenizer = gguf.with_file_name("tokenizer.json");
            run_production(model, &tokenizer, &dataset, &args, reranker).await
        }
    }
}

async fn run_embedding(
    model: &LlamaEmbeddingService,
    dataset: &Dataset,
    reranker: Option<&Arc<dyn Reranker>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut passages = Vec::new();
    for doc in &dataset.documents {
        let parts = model.split_text(&doc.text, "").await?;
        let inputs: Vec<String> = parts.iter().map(|part| part.text.clone()).collect();
        let embeddings = model.embed_batch(&inputs).await?;
        for (text, vector) in inputs.into_iter().zip(embeddings) {
            passages.push((doc.id.clone(), text, vector));
        }
    }
    for query in &dataset.queries {
        let start = Instant::now();
        let query_vector = model.embed_query(&query.text).await?;
        let mut scores = HashMap::<String, f32>::new();
        let mut passage_scores = Vec::with_capacity(passages.len());
        for (passage_index, (id, _, vector)) in passages.iter().enumerate() {
            let cosine = query_vector
                .iter()
                .zip(vector)
                .map(|(a, b)| a * b)
                .sum::<f32>();
            scores
                .entry(id.clone())
                .and_modify(|v| *v = v.max(cosine))
                .or_insert(cosine);
            passage_scores.push((passage_index, cosine));
        }
        let mut ranked: Vec<_> = scores.into_iter().collect();
        ranked.sort_by(|(a, av), (b, bv)| bv.total_cmp(av).then(a.cmp(b)));
        let first_stage_ids: Vec<String> = ranked.iter().map(|(id, _)| id.clone()).collect();
        let first_stage_scores: Vec<f32> = ranked.iter().map(|(_, score)| *score).collect();

        if let Some(reranker) = reranker {
            passage_scores.sort_by(|(a_idx, a_score), (b_idx, b_score)| {
                b_score.total_cmp(a_score).then(a_idx.cmp(b_idx))
            });
            passage_scores.truncate(48.min(passage_scores.len()));
            let mut candidate_texts = Vec::with_capacity(passage_scores.len());
            for (index, _) in &passage_scores {
                let passage = passages
                    .get(*index)
                    .ok_or("reranker candidate index was out of range")?;
                candidate_texts.push(passage.1.clone());
            }
            let reranked = reranker
                .rerank(&query.text, candidate_texts, passage_scores.len())
                .await?;
            let reranked_passages: Vec<(usize, f32)> =
                fuse_rerank_order(passage_scores.len(), &reranked)?
                    .into_iter()
                    .filter_map(|candidate| {
                        passage_scores
                            .get(candidate.index)
                            .map(|(passage_index, _)| (*passage_index, candidate.relevance))
                    })
                    .collect();

            let mut seen = HashSet::new();
            ranked.clear();
            for (passage_index, score) in reranked_passages {
                let passage = passages
                    .get(passage_index)
                    .ok_or("reranker result index was out of range")?;
                let id = &passage.0;
                if seen.insert(id.clone()) {
                    ranked.push((id.clone(), score));
                }
            }
            for (id, score) in first_stage_ids.iter().zip(&first_stage_scores) {
                if seen.insert(id.clone()) {
                    ranked.push((id.clone(), *score));
                }
            }
        }

        let scores: Vec<f32> = ranked.iter().map(|(_, score)| *score).collect();
        let (top_score, score_spread) = score_summary(&scores);
        let row = serde_json::json!({
            "query_id": query.id,
            "mode": Mode::Embedding.label(),
            "ranked_ids": ranked.iter().map(|(id,_)| id).collect::<Vec<_>>(),
            "scores": scores,
            "first_stage_ranked_ids": first_stage_ids,
            "top_score": top_score,
            "score_spread": score_spread,
            "latency_ms": start.elapsed().as_secs_f64()*1000.0,
            "model_identity": model.model_identity(),
            "reranked": reranker.is_some(),
        });
        println!("{}", serde_json::to_string(&row)?);
    }
    Ok(())
}

async fn run_production(
    model: Arc<LlamaEmbeddingService>,
    tokenizer: &Path,
    dataset: &Dataset,
    args: &Args,
    reranker: Option<Arc<dyn Reranker>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let compression = args.compression.resolve(EmbeddingPort::dimension(&*model));
    let index = production::ProductionIndex::build(
        Arc::clone(&model),
        tokenizer,
        &dataset.documents,
        reranker,
        args.top_k,
        production::IndexOptions {
            compression: compression.clone(),
            rrf_k: args.fusion.rrf_k,
            vector_weight: args.fusion.vector_weight,
            keyword_weight: args.fusion.keyword_weight,
            fusion_strategy: args.fusion_kind.into_strategy(args.fusion.rrf_k),
            chunker: args.chunker,
            fts_header: args.fts_header,
            rerank_depth: args.rerank_depth,
        },
    )
    .await?;
    let compression_token = compression
        .layout_token()
        .unwrap_or_else(|| "none".to_owned());
    let budget_chars = args.top_k * index.mean_chunk_chars().await?;
    for query in &dataset.queries {
        let start = Instant::now();
        let production::Ranking {
            mut chunks,
            sufficiency,
            reranked,
        } = index.rank(&query.text).await?;
        // Fused (and, when enabled, reranked) ordering before section neighbours are carried.
        // Neighbours are context after all the hits, inside the room they leave, never
        // first-stage ranking evidence.
        let (first_stage_ids, _) =
            documents_in_order(chunks.iter().map(|c| (c.document_id.as_str(), c.score)));
        let carried_neighbors = index.carry_context(&mut chunks, budget_chars).await?;
        let latency_ms = start.elapsed().as_secs_f64() * 1000.0;

        // Branch diagnostics run outside the timed region so latency stays comparable
        // with embedding mode: one query embedding plus one retrieval.
        let branches = index.branch_documents(&query.text).await;

        let (ranked_ids, scores) =
            documents_in_order(chunks.iter().map(|c| (c.document_id.as_str(), c.score)));
        let (top_score, score_spread) = score_summary(&scores);
        let row = serde_json::json!({
            "query_id": query.id,
            "mode": Mode::Production.label(),
            "ranked_ids": ranked_ids,
            "scores": scores,
            "first_stage_ranked_ids": first_stage_ids,
            "chunk_ranked_ids": chunks.iter().map(production::RankedChunk::locator).collect::<Vec<_>>(),
            "chunk_spans": index.spans_for(&chunks),
            "budget_chars": budget_chars,
            "carried_neighbors": carried_neighbors,
            "branch_ranked_ids": branches,
            "top_score": top_score,
            "score_spread": score_spread,
            "latency_ms": latency_ms,
            "model_identity": model.model_identity(),
            "reranked": reranked,
            "compression": compression_token,
            "rrf_k": args.fusion.rrf_k,
            "fusion_strategy": args.fusion_kind.label(),
            "chunker": args.chunker.label(),
            "fusion_weights": [args.fusion.vector_weight, args.fusion.keyword_weight],
            "fts_header": args.fts_header.label(),
            "fts_header_weight": args.fts_header.weight(),
            "rerank_depth": args.rerank_depth,
            "sufficient": sufficiency.sufficient,
            "sufficiency_reasons": sufficiency.reasons,
            "term_coverage": sufficiency.term_coverage,
        });
        println!("{}", serde_json::to_string(&row)?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(raw: &[&str]) -> Result<Args, String> {
        parse_args(raw.iter().map(|s| (*s).to_owned()))
    }

    #[test]
    fn existing_positional_invocations_keep_working() {
        let parsed = args(&["starter.json"]).expect("positional args parse");
        assert_eq!(parsed.mode, Mode::Embedding);
        assert_eq!(parsed.dataset, PathBuf::from("starter.json"));
        assert_eq!(parsed.reranker, None);
        assert_eq!(parsed.top_k, DEFAULT_TOP_K);
        // Every new knob defaults to the behaviour that existed before it.
        assert_eq!(parsed.compression, CompressionSpec::None);
        assert_eq!(parsed.fusion, FusionSpec::default());
        assert_eq!(
            parsed.fts_header,
            production::FtsHeader::Column {
                weight: lattice::features::search::engine::fts_query::HEADER_BM25_WEIGHT
            }
        );
        assert_eq!(parsed.rerank_depth, None);

        let with_reranker =
            args(&["starter.json", "/models/rr.gguf"]).expect("reranker arg parses");
        assert_eq!(
            with_reranker.reranker,
            Some(PathBuf::from("/models/rr.gguf"))
        );
    }

    #[test]
    fn mode_and_top_k_accept_both_spellings() {
        for raw in [
            vec!["--mode", "production", "--top-k", "12", "d.json"],
            vec!["--mode=production", "--top-k=12", "d.json"],
        ] {
            let parsed = args(&raw).expect("flag spelling parses");
            assert_eq!(parsed.mode, Mode::Production);
            assert_eq!(parsed.top_k, 12);
        }
    }

    #[test]
    fn bad_flags_and_arities_are_rejected() {
        for raw in [
            vec!["--mode", "hybrid", "d.json"],
            vec!["--top-k", "0", "d.json"],
            vec!["--top-k", "many", "d.json"],
            vec!["--unknown", "d.json"],
            vec![],
            vec!["d.json", "/rr", "extra"],
            vec!["--strategy", "late-chunking", "d.json"],
            vec!["--mode", "production", "--sparse", "off", "d.json"],
            vec!["--mode", "production", "--compression", "mrl", "d.json"],
            vec!["--mode", "production", "--compression", "mrl0", "d.json"],
            vec!["--mode", "production", "--compression", "int8", "d.json"],
            // The index and the fusion are production-only, so silently ignoring
            // these in embedding mode would report a run nobody asked for.
            vec!["--compression", "i8", "d.json"],
            vec!["--rrf-k", "10", "d.json"],
            vec!["--weights", "1,1", "d.json"],
            vec!["--mode", "production", "--rrf-k", "0", "d.json"],
            vec!["--mode", "production", "--weights", "0,0", "d.json"],
            vec!["--mode", "production", "--weights", "0.7", "d.json"],
            vec!["--fts-header", "concat", "d.json"],
            vec!["--rerank-depth", "48", "d.json", "/rr"],
            vec!["--mode", "production", "--fts-header", "both", "d.json"],
            vec![
                "--mode",
                "production",
                "--fts-header",
                "concat",
                "--fts-header-weight",
                "0.5",
                "d.json",
            ],
            vec![
                "--mode",
                "production",
                "--fts-header-weight",
                "-1",
                "d.json",
            ],
            vec![
                "--mode",
                "production",
                "--rerank-depth",
                "0",
                "d.json",
                "/rr",
            ],
            // A depth with nothing to rerank with would describe a run that did not happen.
            vec!["--mode", "production", "--rerank-depth", "48", "d.json"],
            // Order must not matter: `--mode` may follow the flag it constrains.
            vec!["--compression", "i8", "--mode", "embedding", "d.json"],
        ] {
            assert!(args(&raw).is_err(), "expected {raw:?} to be rejected");
        }
    }

    #[test]
    fn production_only_flags_parse() {
        let parsed = args(&[
            "--mode",
            "production",
            "--compression",
            "mrl256-i8",
            "d.json",
        ])
        .expect("production flags parse");
        assert_eq!(
            parsed.compression,
            CompressionSpec::Truncated {
                dims: Some(256),
                quantization: VectorQuantization::I8,
            }
        );
    }

    #[test]
    fn compression_tokens_name_the_stored_vector_space() {
        // `i8` alone quantizes at whatever dimension the loaded model reports.
        assert_eq!(
            parse_compression("i8").expect("i8").resolve(384),
            VectorIndexCompression::truncated(384, VectorQuantization::I8)
        );
        assert_eq!(
            parse_compression("mrl256").expect("mrl256").resolve(1024),
            VectorIndexCompression::truncated(256, VectorQuantization::F32)
        );
        assert_eq!(
            parse_compression("mrl256-i8")
                .expect("mrl256-i8")
                .resolve(1024),
            VectorIndexCompression::truncated(256, VectorQuantization::I8)
        );
        // `none` keeps the historical layout, which deliberately has no token.
        assert_eq!(
            parse_compression("none").expect("none").resolve(384),
            VectorIndexCompression::None
        );
        assert_eq!(VectorIndexCompression::None.layout_token(), None);
        assert_eq!(
            parse_compression("mrl256-i8")
                .expect("mrl256-i8")
                .resolve(1024)
                .layout_token()
                .as_deref(),
            Some("mrl256i8")
        );
    }

    #[test]
    fn fusion_flags_parse_in_production_mode() {
        let parsed = args(&[
            "--mode=production",
            "--rrf-k=10",
            "--weights=1, 1",
            "d.json",
        ])
        .expect("fusion flags parse");
        assert_eq!(
            parsed.fusion,
            FusionSpec {
                rrf_k: 10.0,
                vector_weight: 1.0,
                keyword_weight: 1.0
            }
        );
    }

    #[test]
    fn header_and_rerank_depth_flags_parse_in_production_mode() {
        let parsed = args(&[
            "--mode=production",
            "--fts-header-weight=0.5",
            "--rerank-depth=100",
            "d.json",
            "/rr",
        ])
        .expect("header and depth flags parse");
        assert_eq!(
            parsed.fts_header,
            production::FtsHeader::Column { weight: 0.5 }
        );
        assert_eq!(parsed.rerank_depth, Some(100));

        let concat =
            args(&["--mode=production", "--fts-header=concat", "d.json"]).expect("concat parses");
        assert_eq!(concat.fts_header, production::FtsHeader::Concat);
    }

    #[test]
    fn score_summary_reports_top_and_gap_to_rank_five() {
        assert_eq!(
            score_summary(&[0.9, 0.8, 0.7, 0.6, 0.5, 0.4]),
            (0.9, 0.9 - 0.5)
        );
        // Short rankings fall back to the last score rather than inventing a zero floor.
        assert_eq!(score_summary(&[0.9, 0.4]), (0.9, 0.9 - 0.4));
        assert_eq!(score_summary(&[]), (0.0, 0.0));
    }

    #[test]
    fn document_ranking_keeps_the_best_chunk_per_document() {
        let chunks = [("a", 0.9_f32), ("b", 0.7), ("a", 0.6), ("c", 0.5)];
        let (ids, scores) = documents_in_order(chunks.iter().map(|(id, s)| (*id, *s)));
        assert_eq!(ids, ["a", "b", "c"]);
        assert_eq!(scores, [0.9, 0.7, 0.5]);
    }
}
