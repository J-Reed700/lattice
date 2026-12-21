//! Parallel batch partitioning for read-only tool calls in a single round.

use super::super::call_labels::canonical_tool_name;
use super::super::RequestedCall;
use crate::features::conversation::chat::fetch_memory;
use crate::features::conversation::chat::ports::TurnSource;
use lattice_core::application::services::tool_handles::{ToolHandles, READ_MORE};
use lattice_core::shared::http::url_identity::identity;
use std::collections::HashSet;

/// Whether `tool` may run alongside the other calls of its round: a built-in
/// that only reads, or one of the turn source's tools that only reads.
fn runs_alongside(tool: &str, source: Option<&TurnSource>) -> bool {
    runs_alongside_others(tool)
        || source.is_some_and(|source| source.owns_tool(tool) && source.reads_only(tool))
}

/// Whether a tool only reads, so it may run alongside the other calls of its
/// round. Named one by one so a new tool runs alone until decided otherwise.
/// History tools share one per-turn memo, a custom query tool could do
/// anything, `find_image` numbers `img-N` refs, and `read_more` carries on
/// any of them, so those stay sequential unless resolved via [`ToolHandles`].
pub(super) fn runs_alongside_others(tool: &str) -> bool {
    matches!(
        tool,
        "web_search"
            | "find_sources"
            | "fetch_url_content"
            | "follow_links"
            | "wiki_search"
            | "wiki_summary"
            | "semantic_search"
            | "get_document"
            | "list_documents"
            | "list_attachments"
    )
}

/// The page a call reads, when the call is a `fetch_url_content`. `follow_links`
/// names a page too, but asks for its links, which page memory cannot answer.
pub(super) fn page_read_target<'v>(
    tool: &str,
    arguments: &'v serde_json::Value,
) -> Option<&'v str> {
    if tool == "fetch_url_content" {
        fetch_memory::fetch_target(arguments)
    } else {
        None
    }
}

/// Where the batch of calls that starts at `start` ends. A call that may not run
/// alongside others is a batch of its own; a second read of the same page waits
/// for the first, so memory answers it as it would one call at a time.
#[cfg(test)]
pub(super) fn batch_end(
    calls: &[RequestedCall],
    start: usize,
    source: Option<&TurnSource>,
) -> usize {
    batch_end_with_handles(calls, start, source, None)
}

/// Batch boundary resolver that also permits independent `read_more`
/// continuations targeting read-only tools to execute concurrently.
pub(super) fn batch_end_with_handles(
    calls: &[RequestedCall],
    start: usize,
    source: Option<&TurnSource>,
    handles: Option<&ToolHandles>,
) -> usize {
    let can_parallelize = |call: &RequestedCall| -> Option<(String, Option<String>)> {
        let canonical = canonical_tool_name(&call.name);
        if runs_alongside(canonical, source) {
            let page = page_read_target(canonical, &call.arguments).map(identity);
            return Some((canonical.to_owned(), page));
        }
        if canonical == READ_MORE {
            let called = handles?.read_call(READ_MORE, &call.arguments).ok()?;
            let underlying = canonical_tool_name(&called.tool);
            if runs_alongside(underlying, source) {
                let page = page_read_target(underlying, &called.arguments).map(identity);
                return Some((underlying.to_owned(), page));
            }
        }
        None
    };

    match calls.get(start) {
        Some(first) if can_parallelize(first).is_some() => {}
        _ => return start + 1,
    }
    let mut pages = HashSet::new();
    let mut read_more_handles = HashSet::new();
    let mut end = start;
    while let Some(call) = calls.get(end) {
        let Some((_, page)) = can_parallelize(call) else {
            break;
        };
        if let Some(url) = page {
            if !pages.insert(url) {
                break;
            }
        }
        if canonical_tool_name(&call.name) == READ_MORE {
            if let Some(handle) = call
                .arguments
                .get("handle")
                .and_then(serde_json::Value::as_str)
            {
                if !read_more_handles.insert(handle.trim().to_owned()) {
                    break;
                }
            }
        }
        end += 1;
    }
    end
}
