# `infrastructure::ml`

Shared model infrastructure lives here:

| File | What it is | Who uses it |
|------|------------|-------------|
| `tokenizer.rs` | Loads a Hugging Face `tokenizer.json`. | the retrieval eval's production mode |
| `compute_device` | Picks the Candle device: Metal first, then CPU. Lives in `lattice-audio` (`crates/lattice-audio/src/compute_device.rs`) and is re-exported here. | Whisper (`crates/lattice-audio/src/transcription/engine/whisper/load.rs`) |
| `embedding_generation.rs` | Resumable preparation of a new embedding model's vector space: embeds the library's chunks into `embedding_generation_vectors` before the model is activated. | activation (`features/model_management`) and the search runtime (`features/search`) |

The parts that loading a model needs are in `crates/lattice-llm/src/ml/`;
`mod.rs` here re-exports `artifact_identity` from there:

| File | What it is | Who uses it |
|------|------------|-------------|
| `instance_pool.rs` | Loaded LLM instances keyed by what they are, any number at once: one load per key at a time, leases for work that pins an instance, invalidation that leaves holders their instance, and least-recently-used eviction of idle ones. | `crates/lattice-llm/src/llm/instances.rs` |
| `model_cache.rs` | Single-flight loading and invalidation-safe publication; a dead value is a miss. | the embedding runtime (`crates/lattice-llm/src/embedding/runtime.rs`) |
| `artifact_identity.rs` | The SHA-256 of an embedding GGUF, which names its vector space. | activation, download, and the standalone embedding server |

Their unit tests live alongside them.

## Where embeddings come from

Embeddings run on a second bundled llama-server, started with `--embedding`
for the active GGUF (`crates/lattice-llm/src/embedding/llama_cpp/`, started through
`interfaces/di/modules/embedding.rs`). The model's dimension, pooling and
trained window come from its GGUF header; passages are split by that
server's own token counts (`POST /tokenize`). Tools that run without the app
(the evals and the ignored live tests) start their own server through
`interfaces/di/modules/standalone.rs`.

The reranker runs the same way, on a `llama-server --reranking`
(`features/search/engine/llama_reranker/`). Candle is a dependency of
`lattice-audio`, for Whisper and Kokoro; no embedding runs on it.

Fresh installs select their embedding model through `default_embedding_model`
in `crates/lattice-core/src/domain/models/embedding_defaults.rs`. Catalog
downloads are stored under `~/.cache/lattice/models/<model_id>/`.
