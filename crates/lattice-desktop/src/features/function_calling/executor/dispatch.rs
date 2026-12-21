//! Tool-argument normalization shared by the executor dispatch path.
//!
//! Keeps the canonicalization of LLM-supplied date filters next to the
//! dispatch table in [`super`], so every handler receives already-normalized
//! arguments.

use super::FunctionExecutor;
use chrono::{DateTime, Utc};
use lattice_core::application::contracts::tools::{builtin, normalize_date_filters};
use lattice_core::shared::persistence::timestamps::parse_db_timestamp;

/// Providers `web_search` offered once and no longer does.
const RETIRED_SEARCH_PROVIDERS: [&str; 2] = ["bing", "bing_html"];

impl FunctionExecutor {
    pub(super) fn parse_datetime(value: &str) -> Option<DateTime<Utc>> {
        parse_db_timestamp(value).ok()
    }

    /// Normalize tool date filters to RFC3339 to satisfy JSON schema validation.
    ///
    /// LLMs sometimes emit date-only values (e.g. `2000-01-01`) or naive datetime
    /// strings. We canonicalize those into UTC RFC3339 before validation/deserialization.
    pub(super) fn normalize_tool_arguments(
        function_name: &str,
        arguments: &serde_json::Value,
    ) -> serde_json::Value {
        if function_name == builtin::WEB_SEARCH {
            return Self::without_retired_providers(arguments);
        }

        if !matches!(
            function_name,
            builtin::SEMANTIC_SEARCH | builtin::LIST_DOCUMENTS
        ) {
            return arguments.clone();
        }

        let mut normalized = arguments.clone();
        let Some(object) = normalized.as_object_mut() else {
            return normalized;
        };

        normalize_date_filters(object);

        normalized
    }

    /// A number outside the range its property declares is brought to the
    /// nearest end of it: a count the model asked too much of is a smaller
    /// count, not a refused call.
    pub(super) fn clamp_to_declared_ranges(
        schema: &serde_json::Value,
        arguments: serde_json::Value,
    ) -> serde_json::Value {
        let mut clamped = arguments;
        if let (Some(properties), Some(object)) = (
            schema
                .get("properties")
                .and_then(serde_json::Value::as_object),
            clamped.as_object_mut(),
        ) {
            for (name, spec) in properties {
                let Some(value) = object.get_mut(name) else {
                    continue;
                };
                let Some(number) = value.as_f64() else {
                    continue;
                };
                let mut limited = number;
                if let Some(lowest) = spec.get("minimum").and_then(serde_json::Value::as_f64) {
                    limited = limited.max(lowest);
                }
                if let Some(highest) = spec.get("maximum").and_then(serde_json::Value::as_f64) {
                    limited = limited.min(highest);
                }
                if (limited - number).abs() > 0.0 {
                    let integer =
                        spec.get("type").and_then(serde_json::Value::as_str) == Some("integer");
                    *value = if integer {
                        serde_json::json!(limited as i64)
                    } else {
                        serde_json::json!(limited)
                    };
                }
            }
        }
        clamped
    }

    /// The schema without the numeric ranges, for the shape check: a range is
    /// applied by [`Self::clamp_to_declared_ranges`], not enforced by refusal.
    pub(super) fn without_declared_ranges(schema: &serde_json::Value) -> serde_json::Value {
        let mut relaxed = schema.clone();
        if let Some(properties) = relaxed
            .get_mut("properties")
            .and_then(serde_json::Value::as_object_mut)
        {
            for spec in properties.values_mut() {
                if let Some(spec) = spec.as_object_mut() {
                    spec.remove("minimum");
                    spec.remove("maximum");
                }
            }
        }
        relaxed
    }

    /// A call from an older conversation may name a provider the tool no
    /// longer offers. Dropping the name leaves a search with the providers
    /// still named, or the router's own choice when none is.
    pub(super) fn without_retired_providers(arguments: &serde_json::Value) -> serde_json::Value {
        let mut cleaned = arguments.clone();
        if let Some(providers) = cleaned
            .get_mut("providers")
            .and_then(serde_json::Value::as_array_mut)
        {
            providers.retain(|provider| {
                !provider.as_str().is_some_and(|name| {
                    RETIRED_SEARCH_PROVIDERS.contains(&name.trim().to_ascii_lowercase().as_str())
                })
            });
        }
        cleaned
    }
}
