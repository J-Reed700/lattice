//! User-configured custom query tools: execution and argument validation.

use super::FunctionExecutor;
use lattice_core::application::contracts::settings::CustomToolSettingsDto;
use lattice_core::application::contracts::tools::FunctionResult;
use lattice_core::application::contracts::tools::*;
use lattice_core::shared::error::{AppError, Result};
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE};
use url::Url;

impl FunctionExecutor {
    /// Execute a configured custom query tool.
    pub(super) fn handle_custom_query_tool<'a>(
        &'a self,
        tool: &'a CustomToolSettingsDto,
        args: &'a serde_json::Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<FunctionResult>> + Send + 'a>>
    {
        Box::pin(async move {
            let input: CustomQueryToolInput = serde_json::from_value(args.clone())
                .map_err(|e| AppError::InvalidInput(format!("Invalid arguments: {}", e)))?;

            let mut parsed_url = Url::parse(tool.endpoint.trim()).map_err(|e| {
                AppError::InvalidInput(format!(
                    "Invalid endpoint for custom tool '{}': {}",
                    tool.name, e
                ))
            })?;
            if !matches!(parsed_url.scheme(), "http" | "https") {
                return Err(AppError::InvalidInput(format!(
                    "Custom tool '{}' endpoint must use http or https",
                    tool.name
                )));
            }

            let requested_max_results = args
                .get("max_results")
                .and_then(|v| v.as_u64())
                .unwrap_or(tool.default_max_results as u64)
                .max(1);

            {
                let mut query_pairs = parsed_url.query_pairs_mut();
                query_pairs.append_pair(tool.query_param.trim(), input.query.trim());
                if let Some(max_results_param) = &tool.max_results_param {
                    query_pairs
                        .append_pair(max_results_param.trim(), &requested_max_results.to_string());
                }
            }

            let request_url = parsed_url.to_string();
            let safe_url = sanitize_custom_tool_url(&parsed_url, tool);

            let response = self
                .custom_tool_client
                .get(&request_url)
                .header(ACCEPT, "application/json, text/plain;q=0.9, */*;q=0.8")
                .header(ACCEPT_LANGUAGE, "en-US,en;q=0.9")
                .send()
                .await
                .map_err(|e| {
                    let kind = if e.is_timeout() {
                        "timed out"
                    } else if e.is_connect() {
                        "could not connect"
                    } else {
                        "transport error"
                    };
                    AppError::Network(format!(
                        "Custom tool '{}' request to {} failed ({kind})",
                        tool.name, safe_url
                    ))
                })?;

            if !response.status().is_success() {
                return Err(AppError::HttpStatus {
                    status: response.status().as_u16(),
                    message: format!(
                        "Custom tool '{}' returned HTTP {}",
                        tool.name,
                        response.status()
                    ),
                });
            }

            let payload: serde_json::Value = lattice_core::shared::http::read_json_bounded(
                response,
                lattice_core::shared::http::MAX_UNTRUSTED_BODY_BYTES,
            )
            .await
            .map_err(|e| {
                AppError::Network(format!(
                    "Custom tool '{}' returned invalid or oversized JSON payload: {}",
                    tool.name, e
                ))
            })?;

            // Strip embedded userinfo and any non-tool query parameters (e.g. API keys)
            // before returning the URL into LLM context and conversation storage.
            let sanitized_url = sanitize_custom_tool_url(&parsed_url, tool);

            let output = CustomQueryToolOutput {
                tool_name: tool.name.clone(),
                request_url: sanitized_url,
                data: payload,
            };

            Ok(FunctionResult::success(serde_json::to_value(output)?))
        })
    }

    pub(super) fn validate_custom_query_arguments(arguments: &serde_json::Value) -> Result<()> {
        let object = arguments
            .as_object()
            .ok_or_else(|| AppError::InvalidInput("Arguments must be a JSON object".to_string()))?;

        let query = object
            .get("query")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|query| !query.is_empty())
            .ok_or_else(|| AppError::InvalidInput("Missing required field 'query'".to_string()))?;

        if query.is_empty() {
            return Err(AppError::InvalidInput(
                "Missing required field 'query'".to_string(),
            ));
        }

        if let Some(max_results) = object.get("max_results") {
            let as_u64 = max_results
                .as_u64()
                .or_else(|| {
                    max_results
                        .as_i64()
                        .and_then(|value| u64::try_from(value).ok())
                })
                .or_else(|| {
                    max_results.as_f64().and_then(|value| {
                        let integer = value.trunc();
                        if (value - integer).abs() <= f64::EPSILON && integer >= 0.0 {
                            Some(integer as u64)
                        } else {
                            None
                        }
                    })
                });

            if as_u64.is_none() {
                return Err(AppError::InvalidInput(
                    "Field 'max_results' must be a whole number".to_string(),
                ));
            }
        }

        Ok(())
    }
}

/// Strips userinfo and non-tool query parameters (e.g. embedded API keys)
/// before echoing the request URL back into LLM tool output.
fn sanitize_custom_tool_url(url: &Url, tool: &CustomToolSettingsDto) -> String {
    let mut sanitized = url.clone();
    let _ = sanitized.set_username("");
    let _ = sanitized.set_password(None);
    let allowed_query = tool.query_param.trim();
    let allowed_max = tool.max_results_param.as_deref().map(str::trim);
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| k.as_ref() == allowed_query || allowed_max == Some(k.as_ref()))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    sanitized.set_query(None);
    if !kept.is_empty() {
        let mut pairs = sanitized.query_pairs_mut();
        for (k, v) in kept {
            pairs.append_pair(&k, &v);
        }
    }
    sanitized.to_string()
}
