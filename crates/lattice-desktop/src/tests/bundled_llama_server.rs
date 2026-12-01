//! The bundled llama-server, started with the app's own flags, and two ignored
//! smoke tests of what the remote eval server got wrong.
//!
//! The live learning tests run against a remote eval server that sorts
//! JSON-schema properties alphabetically and refuses multi-token logprobs with
//! several slots. Users run the bundled build, which does neither; these tests
//! pin that on the pinned build (`scripts/llama-server.lock`):
//!
//! - a closed object whose required properties are declared out of alphabetical
//!   order (`reasoning`, `verdict`, `alpha`) comes back in the schema's order,
//!   with thinking off and on, sent as Lattice's llama.cpp client sends it
//!   (`response_format` json_schema plus `chat_template_kwargs.enable_thinking`);
//! - `logprobs` with `top_logprobs` over several tokens answers with the
//!   default slot configuration.
//!
//! Skipped (with a message) unless `LATTICE_BUNDLED_TEST_MODEL` names a GGUF.
//! `LATTICE_LLAMA_SERVER` names another binary than the one in `binaries/`.
//!
//! ```text
//! LATTICE_BUNDLED_TEST_MODEL=/path/to/Qwen3.5-4B-Q4_K_M.gguf \
//!   cargo test -p lattice-desktop --lib bundled_llama_server -- --ignored --nocapture
//! ```

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::features::llm::engine::generation_config::GenerationConfig;
use crate::features::llm::engine::sidecar_manager::SidecarConfig;
use crate::infrastructure::llama_server::RunningLlamaServer;
use crate::interfaces::di::modules::standalone::StandaloneServers;

/// The GGUF the bundled-server tests serve, when one is named.
pub(crate) fn model_from_env() -> Option<PathBuf> {
    std::env::var_os("LATTICE_BUNDLED_TEST_MODEL").map(PathBuf::from)
}

/// A bundled llama-server this test started with the chat flags the app builds
/// (`build_server_args`: default slots, `--jinja`, checkpoints). Its process is
/// killed when the guard drops, including while a test panics.
pub(crate) struct BundledServer {
    pub(crate) server: Arc<RunningLlamaServer>,
    // Kills every server it started on drop; held only for that.
    _servers: StandaloneServers,
}

impl BundledServer {
    /// Serve `gguf` at a window of `context_size` tokens, every layer offloaded.
    pub(crate) async fn start(gguf: PathBuf, context_size: u32) -> Self {
        let servers = StandaloneServers::from_env();
        let config = SidecarConfig {
            context_size,
            ..SidecarConfig::for_model(gguf)
        };
        let server = servers
            .start_chat(&config)
            .await
            .unwrap_or_else(|e| panic!("the bundled llama-server did not start: {e}"));
        Self {
            server,
            _servers: servers,
        }
    }

    /// POST `body` to `/v1/chat/completions` and return the reply's JSON.
    pub(crate) async fn complete(&self, body: &Value) -> Value {
        let http = lattice_core::shared::http::loopback_client_builder()
            .timeout(std::time::Duration::from_secs(600))
            .build()
            .expect("an HTTP client");
        let response = http
            .post(format!("{}/v1/chat/completions", self.server.endpoint()))
            .bearer_auth(self.server.api_token())
            .json(body)
            .send()
            .await
            .expect("the server answered");
        let status = response.status();
        let text = response.text().await.expect("a reply body");
        assert!(status.is_success(), "server replied {status}: {text}");
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("reply is not JSON ({e}): {text}"))
    }
}

/// A closed object, every property required, declared out of alphabetical order.
fn out_of_order_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["reasoning", "verdict", "alpha"],
        "properties": {
            "reasoning": {"type": "string"},
            "verdict": {"type": "string", "enum": ["yes", "no"]},
            "alpha": {"type": "string"},
        },
    })
}

async fn keys_come_back_in_schema_order(thinking: bool) {
    let Some(model) = model_from_env() else {
        eprintln!("skipped: set LATTICE_BUNDLED_TEST_MODEL to a GGUF to run this test");
        return;
    };
    let bundled = BundledServer::start(model, 8192).await;
    // The app's own sampling for the mode: a long thinking trace loops without
    // the presence penalty and never reaches the grammar.
    let sampling = GenerationConfig::default().profile(thinking);
    // The body Lattice's llama.cpp client sends (`llama_cpp/request.rs`): the
    // schema as `response_format`, thinking always stated in the template kwargs.
    let reply = bundled
        .complete(&json!({
            "messages": [{
                "role": "user",
                "content": "Is 7 a prime number? Give one sentence of reasoning, a yes or no \
                            verdict, and the word \"seven\" in alpha.",
            }],
            "max_tokens": 8192,
            "temperature": sampling.temperature,
            "top_p": sampling.top_p,
            "top_k": sampling.top_k,
            "presence_penalty": sampling.presence_penalty,
            "repeat_penalty": sampling.repeat_penalty,
            "chat_template_kwargs": {"enable_thinking": thinking},
            "response_format": {
                "type": "json_schema",
                "json_schema": {"name": "response", "schema": out_of_order_schema()},
            },
        }))
        .await;
    assert_ne!(
        reply["choices"][0]["finish_reason"], "length",
        "thinking={thinking}: the reply was cut off before the JSON; raise max_tokens"
    );
    let content = reply["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or_else(|| panic!("no content in {reply}"));
    eprintln!(
        "thinking={thinking}: finish_reason={} completion_tokens={} reasoning_chars={}",
        reply["choices"][0]["finish_reason"],
        reply["usage"]["completion_tokens"],
        reply["choices"][0]["message"]["reasoning_content"]
            .as_str()
            .map_or(0, str::len),
    );
    eprintln!("thinking={thinking}: {content}");
    let parsed: Value = serde_json::from_str(content)
        .unwrap_or_else(|e| panic!("content is not JSON ({e}): {content}"));
    // serde_json keeps object order (`preserve_order`), so this is the order written.
    let keys: Vec<&str> = parsed
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        ["reasoning", "verdict", "alpha"],
        "thinking={thinking}: keys must follow the schema's order: {content}"
    );
}

#[tokio::test]
#[ignore = "starts the bundled llama-server on LATTICE_BUNDLED_TEST_MODEL"]
async fn bundled_server_keeps_schema_key_order_with_thinking_off() {
    keys_come_back_in_schema_order(false).await;
}

#[tokio::test]
#[ignore = "starts the bundled llama-server on LATTICE_BUNDLED_TEST_MODEL"]
async fn bundled_server_keeps_schema_key_order_with_thinking_on() {
    keys_come_back_in_schema_order(true).await;
}

#[tokio::test]
#[ignore = "starts the bundled llama-server on LATTICE_BUNDLED_TEST_MODEL"]
async fn bundled_server_serves_multi_token_logprobs_with_default_slots() {
    let Some(model) = model_from_env() else {
        eprintln!("skipped: set LATTICE_BUNDLED_TEST_MODEL to a GGUF to run this test");
        return;
    };
    let bundled = BundledServer::start(model, 8192).await;
    let reply = bundled
        .complete(&json!({
            "messages": [{"role": "user", "content": "Write one short sentence about the sea."}],
            "max_tokens": 16,
            "temperature": 0.0,
            "chat_template_kwargs": {"enable_thinking": false},
            "logprobs": true,
            "top_logprobs": 5,
        }))
        .await;
    let tokens = reply["choices"][0]["logprobs"]["content"]
        .as_array()
        .unwrap_or_else(|| panic!("no logprobs in {reply}"));
    eprintln!("logprobs for {} tokens", tokens.len());
    assert!(
        tokens.len() > 1,
        "expected logprobs for more than one token: {reply}"
    );
    assert!(
        tokens.iter().all(|t| t["top_logprobs"].is_array()),
        "every token carries its top_logprobs: {reply}"
    );
}
