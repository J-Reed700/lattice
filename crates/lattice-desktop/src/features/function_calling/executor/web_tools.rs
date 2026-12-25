//! Web-facing tool handlers: `web_search`, `fetch_url_content`, `wiki_search`
//! and `wiki_summary`.

use super::{FunctionExecutor, WIKIPEDIA_USER_AGENT};
use crate::infrastructure::extraction::html_text::html_to_text;
use lattice_core::application::contracts::tools::FunctionResult;
use lattice_core::application::contracts::tools::*;
use lattice_core::application::contracts::web::WebSearchInput;
use lattice_core::shared::error::WithCauses;
use lattice_core::shared::error::{AppError, Result};
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, USER_AGENT};
use tracing::{debug, info};

impl FunctionExecutor {
    /// Execute the web search function.
    ///
    /// Boxed to prevent stack overflow in execute() match dispatch.
    pub(super) fn handle_web_search<'a>(
        &'a self,
        args: &'a serde_json::Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<FunctionResult>> + Send + 'a>>
    {
        Box::pin(async move {
            let input: WebSearchInput = serde_json::from_value(args.clone())
                .map_err(|e| AppError::InvalidInput(format!("Invalid arguments: {}", e)))?;

            debug!(
                "Web search: query='{}', max_results={}, page={}, offset={}, providers={:?}, include_wikipedia={}, depth={}, branch_queries={}",
                input.query, input.max_results, input.page, input.offset, input.providers, input.include_wikipedia, input.depth, input.branch_queries
            );

            let output = self.web_service.search_web(&input).await?;
            let not_answered: Vec<String> = output
                .outcomes
                .iter()
                .filter(|outcome| outcome.result != "answered")
                .map(|outcome| match &outcome.cause {
                    Some(cause) => format!("{} {} ({cause})", outcome.finder, outcome.result),
                    None => format!("{} {}", outcome.finder, outcome.result),
                })
                .collect();
            info!(results = output.result_count, not_answered = ?not_answered, "Web search completed");

            Ok(FunctionResult::success(serde_json::to_value(output)?))
        }) // Box::pin handle_web_search
    }

    /// Execute the URL-content function.
    ///
    /// Boxed to prevent stack overflow in execute() match dispatch.
    pub(super) fn handle_fetch_url<'a>(
        &'a self,
        args: &'a serde_json::Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<FunctionResult>> + Send + 'a>>
    {
        Box::pin(async move {
            let input: FetchUrlContentInput = serde_json::from_value(args.clone())
                .map_err(|e| AppError::InvalidInput(format!("Invalid arguments: {}", e)))?;

            debug!("Fetch URL: url='{}', as_of={:?}", input.url, input.as_of);

            let output = match input
                .as_of
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => {
                    let day = chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d").map_err(|e| {
                        AppError::InvalidInput(format!("Invalid as_of date '{raw}': {e}"))
                    })?;
                    self.web_service
                        .fetch_url_content_as_of(&input.url, Some(day))
                        .await?
                }
                None => self.web_service.fetch_url_content(&input.url).await?,
            };

            info!(
                "Fetch URL completed: {} words in {:.2}ms",
                output.word_count, output.fetch_time_ms
            );
            Ok(FunctionResult::success(serde_json::to_value(output)?))
        }) // Box::pin handle_fetch_url
    }

    /// Execute the find_sources function.
    pub(super) fn handle_find_sources<'a>(
        &'a self,
        args: &'a serde_json::Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<FunctionResult>> + Send + 'a>>
    {
        Box::pin(async move {
            let input: FindSourcesInput = serde_json::from_value(args.clone())
                .map_err(|e| AppError::InvalidInput(format!("Invalid arguments: {e}")))?;

            let web_input = WebSearchInput {
                query: input.query,
                kind: Some(input.kind),
                subject: input.subject,
                identifier: input.identifier,
                ecosystem: input.ecosystem,
                site: input.site,
                after: None,
                as_of: None,
                max_results: input.max_results,
                page: input.page,
                offset: 0,
                providers: Vec::new(),
                include_wikipedia: false,
                depth: 1,
                branch_queries: 2,
                followup_queries: Vec::new(),
                alternatives: Vec::new(),
            };

            let output = self.web_service.search_web(&web_input).await?;
            Ok(FunctionResult::success(serde_json::to_value(output)?))
        })
    }

    /// Execute the follow_links function.
    pub(super) fn handle_follow_links<'a>(
        &'a self,
        args: &'a serde_json::Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<FunctionResult>> + Send + 'a>>
    {
        Box::pin(async move {
            let input: FollowLinksInput = serde_json::from_value(args.clone())
                .map_err(|e| AppError::InvalidInput(format!("Invalid arguments: {e}")))?;

            let leads = self
                .web_service
                .follow_links(&input.url, input.near_text.as_deref())
                .await?;
            let links = leads
                .into_iter()
                .map(|lead| {
                    let (kind, anchor, context, offset) = match lead.kind {
                        lattice_core::domain::sourcing::LeadKind::ReferenceOf { place, .. } => {
                            let (a, c, o) = match place {
                                Some(p) => (Some(p.anchor), Some(p.context), Some(p.offset)),
                                None => (None, None, None),
                            };
                            ("reference", a, c, o)
                        }
                        lattice_core::domain::sourcing::LeadKind::Document(_) => {
                            ("document", None, None, None)
                        }
                        lattice_core::domain::sourcing::LeadKind::OfficialSite => {
                            ("official_site", None, None, None)
                        }
                        lattice_core::domain::sourcing::LeadKind::Repository => {
                            ("repository", None, None, None)
                        }
                        lattice_core::domain::sourcing::LeadKind::Page => {
                            ("page", None, None, None)
                        }
                        lattice_core::domain::sourcing::LeadKind::ArchivedCopy { .. } => {
                            ("archived_copy", None, None, None)
                        }
                    };
                    FollowedLinkDto {
                        url: lead.url.to_string(),
                        anchor,
                        context,
                        offset,
                        kind: kind.to_string(),
                        owner: lead.owner.as_ref().map(|o| o.to_string()),
                    }
                })
                .collect();

            let output = FollowLinksOutput {
                url: input.url,
                links,
                outcomes: Vec::new(),
            };
            Ok(FunctionResult::success(serde_json::to_value(output)?))
        })
    }

    /// A search hit's snippet as one line of plain text.
    fn wiki_snippet_text(raw: &str) -> String {
        html_to_text(raw)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Execute wiki_search function.
    pub(super) fn handle_wiki_search<'a>(
        &'a self,
        args: &'a serde_json::Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<FunctionResult>> + Send + 'a>>
    {
        Box::pin(async move {
            let input: WikiSearchInput = serde_json::from_value(args.clone())
                .map_err(|e| AppError::InvalidInput(format!("Invalid arguments: {}", e)))?;

            debug!(
                "Wikipedia search: query='{}', max_results={}",
                input.query, input.max_results
            );

            let limit = input.max_results.clamp(1, 10);
            let api_url = format!(
                "https://en.wikipedia.org/w/api.php?action=query&format=json&utf8=1&list=search&srsearch={}&srlimit={}&srprop=snippet",
                urlencoding::encode(input.query.trim()),
                limit
            );

            self.web_service.validate_url(&api_url)?;

            let response = self
                .http_client
                .get(&api_url)
                .header(ACCEPT, "application/json")
                .header(ACCEPT_LANGUAGE, "en-US,en;q=0.9")
                .header(USER_AGENT, WIKIPEDIA_USER_AGENT)
                .send()
                .await
                .map_err(|e| {
                    AppError::Network(format!("Failed to call Wikipedia API: {}", WithCauses(&e)))
                })?;

            if !response.status().is_success() {
                return Err(AppError::HttpStatus {
                    status: response.status().as_u16(),
                    message: format!("Wikipedia API returned HTTP {}", response.status()),
                });
            }

            let payload: serde_json::Value = lattice_core::shared::http::read_json_bounded(
                response,
                lattice_core::shared::http::MAX_UNTRUSTED_BODY_BYTES,
            )
            .await
            .map_err(|e| AppError::Network(format!("Invalid Wikipedia API response: {e}")))?;

            let mut results = Vec::new();
            if let Some(items) = payload
                .get("query")
                .and_then(|v| v.get("search"))
                .and_then(|v| v.as_array())
            {
                for item in items.iter().take(limit) {
                    let title = item
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if title.is_empty() {
                        continue;
                    }
                    let snippet_raw = item
                        .get("snippet")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    let snippet = Self::wiki_snippet_text(snippet_raw);
                    let url = format!("https://en.wikipedia.org/wiki/{}", title.replace(' ', "_"));
                    results.push(WikiSearchResult {
                        title,
                        url,
                        snippet,
                    });
                }
            }

            let output = WikiSearchOutput {
                query: input.query,
                result_count: results.len(),
                results,
            };

            Ok(FunctionResult::success(serde_json::to_value(output)?))
        })
    }

    /// Execute wiki_summary function.
    pub(super) fn handle_wiki_summary<'a>(
        &'a self,
        args: &'a serde_json::Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<FunctionResult>> + Send + 'a>>
    {
        Box::pin(async move {
            let input: WikiSummaryInput = serde_json::from_value(args.clone())
                .map_err(|e| AppError::InvalidInput(format!("Invalid arguments: {}", e)))?;

            let title = input.title.trim();
            if title.is_empty() {
                return Err(AppError::InvalidInput(
                    "Wikipedia title cannot be empty".to_string(),
                ));
            }

            debug!("Wikipedia summary: title='{}'", title);

            let encoded_title = title.replace(' ', "_");
            let api_url = format!(
                "https://en.wikipedia.org/api/rest_v1/page/summary/{}",
                urlencoding::encode(&encoded_title)
            );

            self.web_service.validate_url(&api_url)?;

            let response = self
                .http_client
                .get(&api_url)
                .header(ACCEPT, "application/json")
                .header(ACCEPT_LANGUAGE, "en-US,en;q=0.9")
                .header(USER_AGENT, WIKIPEDIA_USER_AGENT)
                .send()
                .await
                .map_err(|e| {
                    AppError::Network(format!("Failed to call Wikipedia API: {}", WithCauses(&e)))
                })?;

            if !response.status().is_success() {
                return Err(AppError::HttpStatus {
                    status: response.status().as_u16(),
                    message: format!("Wikipedia summary returned HTTP {}", response.status()),
                });
            }

            let payload: serde_json::Value = lattice_core::shared::http::read_json_bounded(
                response,
                lattice_core::shared::http::MAX_UNTRUSTED_BODY_BYTES,
            )
            .await
            .map_err(|e| AppError::Network(format!("Invalid Wikipedia API response: {e}")))?;

            let page_title = payload
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or(title)
                .to_string();
            let page_url = payload
                .get("content_urls")
                .and_then(|v| v.get("desktop"))
                .and_then(|v| v.get("page"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let extract = payload
                .get("extract")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let language = payload
                .get("lang")
                .and_then(|v| v.as_str())
                .unwrap_or("en")
                .to_string();

            let canonical_url = if page_url.is_empty() {
                format!("https://en.wikipedia.org/wiki/{}", encoded_title)
            } else {
                page_url
            };

            let output = WikiSummaryOutput {
                title: page_title,
                url: canonical_url,
                extract,
                language,
            };

            Ok(FunctionResult::success(serde_json::to_value(output)?))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_match_stays_inside_its_sentence() {
        assert_eq!(
            FunctionExecutor::wiki_snippet_text(
                "<span class=\"searchmatch\">Rust</span> is a general-purpose <span class=\"searchmatch\">programming</span> language"
            ),
            "Rust is a general-purpose programming language"
        );
    }

    #[test]
    fn a_snippet_is_decoded_once() {
        assert_eq!(
            FunctionExecutor::wiki_snippet_text("AT&amp;amp;T &amp;lt;b&amp;gt;"),
            "AT&amp;T &lt;b&gt;"
        );
    }
}
