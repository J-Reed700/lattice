//! The run recipe: one JSON file that says everything a run depends on, so
//! the same command reproduces the same configuration after other work lands.
//!
//! Settings start from `SettingsDto::default()` — what a fresh desktop install
//! ships — and the recipe's `settings` object is merged over them. Only the
//! wiring the harness owns (provider, server URL, model name) is set here; an
//! override for a field that does not exist is an error rather than a silent
//! no-op, so a renamed setting cannot quietly drop out of a recipe.

use crate::proxy::{ask_server, window_of};
use crate::Res;
use lattice::features::conversation::chat::ToolPreferences;
use lattice_core::application::contracts::settings::SettingsDto;
use lattice_core::application::ports::llm_port::RemoteHeader;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize)]
pub struct Recipe {
    pub name: String,
    /// Dataset whose `documents` become the vault.
    pub corpus: String,
    /// A desktop-path question set (`items`) or a dataset (`queries`).
    pub questions: String,
    /// The embedding model's GGUF.
    pub embedding_gguf: String,
    pub embedding_model_id: String,
    /// The reranker's GGUF, served the way the app serves it. Without one the
    /// run measures a desktop whose reranker is not downloaded yet, which
    /// keeps search in its first-stage order.
    #[serde(default)]
    pub reranker_gguf: Option<String>,
    /// A llama-server the run checks and records. Exactly one of `server`
    /// and `cloud` names the answering model.
    #[serde(default)]
    pub server: Option<Server>,
    /// A cloud provider's model, reached through the same recording proxy.
    #[serde(default)]
    pub cloud: Option<Cloud>,
    /// A model on the recipe's server to hold the utility role, as Settings →
    /// Models & AI → Models & Roles assigns it to a server-hosted model. The corpus planner and
    /// the corrective retry run only when a utility model is set
    /// (`chat/retrieval/kb_retrieval.rs`); without one, a run measures a
    /// desktop whose roles are at their install defaults.
    #[serde(default)]
    pub utility_role: Option<UtilityRole>,
    #[serde(default)]
    pub index: Index,
    /// What the composer sends with a turn; the desktop default when absent.
    #[serde(default)]
    pub tool_preferences: Option<Value>,
    /// Merged over the shipped defaults.
    #[serde(default)]
    pub settings: Value,
    #[serde(default)]
    pub wait: Wait,
}

#[derive(Debug, Deserialize)]
pub struct Server {
    pub url: String,
    /// The model name sent in each request.
    pub model: String,
    /// The weights file, hashed at start so a run names what it measured. A
    /// remote server's weights are named by its own report instead.
    #[serde(default)]
    pub gguf: Option<String>,
    #[serde(default)]
    pub gguf_sha256: Option<String>,
    /// The command the server was started with, kept with the run.
    #[serde(default)]
    pub launch: Option<String>,
    pub expected_ctx: u64,
    pub expected_slots: u64,
    /// The window the proxy reports to the desktop in `/props`, as a server
    /// started with that window would. The server's own when absent.
    #[serde(default)]
    pub reported_ctx: Option<u64>,
    /// `"off"`: add `chat_template_kwargs.enable_thinking: false` to every
    /// request that does not choose for itself. `"as-sent"`: forward
    /// requests untouched.
    pub thinking: String,
}

impl Server {
    /// The server must be the one the recipe describes: a different window or
    /// slot count changes the turn budget and the cache behaviour under test.
    pub async fn probe(&self, auth: Option<&RemoteHeader>) -> Res<Value> {
        let props = ask_server(&self.url, reqwest::Method::GET, "/props", auth, None).await?;
        let n_ctx = window_of(&props);
        let slots = props.get("total_slots").and_then(Value::as_u64);
        if n_ctx != Some(self.expected_ctx) || slots != Some(self.expected_slots) {
            return Err(format!(
                "server reports n_ctx {n_ctx:?} and {slots:?} slots; the recipe expects {} and {}",
                self.expected_ctx, self.expected_slots
            )
            .into());
        }
        Ok(json!({
            "n_ctx": n_ctx,
            "total_slots": slots,
            "model_path": props.get("model_path"),
            "build_info": props.get("build_info"),
            "modalities": props.get("modalities"),
        }))
    }
}

/// A model on a cloud provider's public API. The key is the one the desktop
/// reads (the provider's `*_API_KEY` variable, else the saved key); it goes
/// to the provider and is never written to a result.
#[derive(Debug, Deserialize)]
pub struct Cloud {
    /// `anthropic`, `openai` or `google`, as Settings names them.
    pub provider: String,
    /// The model id requested, e.g. `claude-opus-5-5`.
    pub model: String,
}

impl Cloud {
    /// The provider's public host, which the proxy forwards to, and the
    /// variable that points the desktop's client at the proxy instead.
    pub fn upstream(&self) -> Res<(&'static str, &'static str)> {
        match self.provider.as_str() {
            "anthropic" => Ok(("https://api.anthropic.com", "LATTICE_ANTHROPIC_BASE_URL")),
            "openai" => Ok(("https://api.openai.com", "LATTICE_OPENAI_BASE_URL")),
            "google" => Ok((
                "https://generativelanguage.googleapis.com",
                "LATTICE_GOOGLE_BASE_URL",
            )),
            other => {
                Err(format!("cloud.provider {other:?} is not anthropic, openai or google").into())
            }
        }
    }
}

/// Which model a run answers with.
pub enum Answerer<'a> {
    Server(&'a Server),
    Cloud(&'a Cloud),
}

#[derive(Debug, Deserialize)]
pub struct UtilityRole {
    /// The catalog id the role is recorded under.
    pub model_id: String,
    /// The name the server answers to, sent with each utility request.
    pub served_as: String,
}

#[derive(Debug, Deserialize)]
pub struct Index {
    pub chunk_tokens: usize,
}

impl Default for Index {
    /// The batch importer's chunking, which is what a desktop import runs.
    fn default() -> Self {
        Self { chunk_tokens: 800 }
    }
}

#[derive(Debug, Deserialize)]
pub struct Wait {
    /// How long to wait for the grounding check after an answer returns.
    pub verification_secs: u64,
    /// Silence on the wire that counts as the turn's background work done.
    pub quiet_ms: u64,
    pub quiet_cap_secs: u64,
}

impl Default for Wait {
    fn default() -> Self {
        Self {
            verification_secs: 300,
            quiet_ms: 3_000,
            quiet_cap_secs: 600,
        }
    }
}

impl Recipe {
    pub fn load(path: &Path) -> Res<Self> {
        Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
    }

    /// The answering model: exactly one of `server` and `cloud`.
    pub fn answerer(&self) -> Res<Answerer<'_>> {
        match (&self.server, &self.cloud) {
            (Some(server), None) => Ok(Answerer::Server(server)),
            (None, Some(cloud)) => Ok(Answerer::Cloud(cloud)),
            _ => Err("a recipe names exactly one of `server` and `cloud`".into()),
        }
    }

    /// The model name a run's rows and results are filed under.
    pub fn model_name(&self) -> Res<&str> {
        Ok(match self.answerer()? {
            Answerer::Server(server) => server.model.as_str(),
            Answerer::Cloud(cloud) => cloud.model.as_str(),
        })
    }

    pub fn reported_ctx(&self) -> Res<Option<u64>> {
        let Answerer::Server(server) = self.answerer()? else {
            return Ok(None);
        };
        match server.reported_ctx {
            Some(window) if window == 0 || window > server.expected_ctx => Err(format!(
                "server.reported_ctx {window} must be between 1 and expected_ctx {}",
                server.expected_ctx
            )
            .into()),
            window => Ok(window),
        }
    }

    pub fn thinking_off(&self) -> Res<bool> {
        let Answerer::Server(server) = self.answerer()? else {
            // A cloud request carries its own thinking setting, as sent.
            return Ok(false);
        };
        match server.thinking.as_str() {
            "off" => Ok(true),
            "as-sent" => Ok(false),
            other => {
                Err(format!("server.thinking must be \"off\" or \"as-sent\", not {other:?}").into())
            }
        }
    }

    /// The desktop composer's defaults (`useComposer.ts`) with strict source
    /// grounding enabled so shipped-path RAG evals continue measuring strict
    /// document faithfulness and abstention unless a recipe opts into hybrid.
    pub fn tool_preferences(&self) -> Res<ToolPreferences> {
        let value = self.tool_preferences.clone().unwrap_or_else(|| {
            serde_json::json!({
                "knowledgeBase": false,
                "strictSources": true,
                "webSearch": false,
                "deepResearchMode": false,
                "followupMode": false,
                "turnMode": "auto",
                "enabledTools": []
            })
        });
        Ok(serde_json::from_value(value)?)
    }

    /// The shipped defaults, the recipe's overrides, and the harness wiring.
    /// `llama_url` is the proxy in front of the recipe's server; a cloud run
    /// reaches its proxy through the provider's base-URL variable instead.
    pub fn settings(&self, llama_url: &str) -> Res<SettingsDto> {
        let mut merged = serde_json::to_value(SettingsDto::default())?;
        merge(&mut merged, &self.settings);
        // A server-hosted utility model is reached by the name in
        // `ollamaUtilityModel`, whichever remote provider is selected.
        let utility = self
            .utility_role
            .as_ref()
            .map_or(String::new(), |role| role.served_as.clone());
        let wiring = match self.answerer()? {
            Answerer::Server(server) => serde_json::json!({
                "llm": {
                    "provider": "llamacpp",
                    "llamaCpp": {"url": llama_url, "model": server.model},
                    "ollamaUtilityModel": utility
                }
            }),
            Answerer::Cloud(cloud) => serde_json::json!({
                "llm": {
                    "provider": cloud.provider,
                    "model": cloud.model,
                    "ollamaUtilityModel": utility
                }
            }),
        };
        merge(&mut merged, &wiring);
        let settings: SettingsDto = serde_json::from_value(merged)?;
        let round_trip = serde_json::to_value(&settings)?;
        let mut missing = Vec::new();
        unknown_paths(&self.settings, &round_trip, String::new(), &mut missing);
        if !missing.is_empty() {
            return Err(
                format!("recipe settings name fields that do not exist: {missing:?}").into(),
            );
        }
        Ok(settings)
    }
}

/// Objects merge key by key; anything else replaces.
pub fn merge(base: &mut Value, patch: &Value) {
    match (base, patch) {
        (Value::Object(base), Value::Object(patch)) => {
            for (key, value) in patch {
                match base.get_mut(key) {
                    Some(slot) => merge(slot, value),
                    None => {
                        base.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (base, patch) => *base = patch.clone(),
    }
}

fn unknown_paths(patch: &Value, settled: &Value, prefix: String, out: &mut Vec<String>) {
    let Value::Object(patch) = patch else {
        return;
    };
    for (key, value) in patch {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        match settled.get(key) {
            Some(next) => unknown_paths(value, next, path, out),
            None => out.push(path),
        }
    }
}

/// A recipe path: `~/` is the invoking user's home (read before the run
/// isolates its own), anything else is relative to the repository root.
pub fn resolve(raw: &str, repo_root: &Path, home: &Path) -> PathBuf {
    match raw.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => {
            let path = PathBuf::from(raw);
            if path.is_absolute() {
                path
            } else {
                repo_root.join(path)
            }
        }
    }
}

/// One question to put to the app: one or more turns of one conversation.
#[derive(Debug, Clone)]
pub struct Item {
    pub id: String,
    pub tags: Vec<String>,
    pub turns: Vec<String>,
}

/// Reads a desktop-path question set, or a dataset's queries as one-turn
/// items so an existing labelled set runs through the same path.
pub fn load_items(path: &Path) -> Res<Vec<Item>> {
    let value: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let strings = |v: Option<&Value>| -> Vec<String> {
        v.and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    };
    let mut items = Vec::new();
    if let Some(list) = value.get("items").and_then(Value::as_array) {
        for item in list {
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .ok_or("item without id")?;
            let turns: Vec<String> = item
                .get("turns")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|turn| turn.get("ask").and_then(Value::as_str))
                .map(str::to_owned)
                .collect();
            if turns.is_empty() {
                return Err(format!("item {id} has no turns").into());
            }
            items.push(Item {
                id: id.to_owned(),
                tags: strings(item.get("tags")),
                turns,
            });
        }
    } else if let Some(list) = value.get("queries").and_then(Value::as_array) {
        for query in list {
            let id = query
                .get("id")
                .and_then(Value::as_str)
                .ok_or("query without id")?;
            let text = query
                .get("text")
                .and_then(Value::as_str)
                .ok_or("query without text")?;
            items.push(Item {
                id: id.to_owned(),
                tags: strings(query.get("dimensions")),
                turns: vec![text.to_owned()],
            });
        }
    } else {
        return Err("questions file has neither `items` nor `queries`".into());
    }
    Ok(items)
}
