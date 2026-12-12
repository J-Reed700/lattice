use super::*;
use crate::features::conversation::chat::ports::ChatRetrieval;

pub(super) const CORE_TOOL_NAMES: [&str; 5] = [
    "semantic_search",
    "get_document",
    "list_documents",
    "list_attachments",
    "read_more",
];
/// The core tools that search or list the library. An Explorer turn reads the
/// library only when the user turns it on, so only then is it offered these.
pub(super) const LIBRARY_TOOL_NAMES: [&str; 2] = ["semantic_search", "list_documents"];
/// The tools that read or reach beyond a source's own content and the
/// conversation: documents and attachments of the library, the web, the wiki,
/// pictures from the web. The user's custom tools reach outside too. A source
/// whose content others wrote is offered none of them (`offers_outside_tools`).
pub(super) const OUTSIDE_TOOL_NAMES: [&str; 9] = [
    "get_document",
    "list_attachments",
    "web_search",
    "fetch_url_content",
    "find_sources",
    "follow_links",
    "find_image",
    "wiki_search",
    "wiki_summary",
];
pub(super) const OPTIONAL_BUILTIN_TOOL_NAMES: [&str; 7] = [
    "web_search",
    "fetch_url_content",
    "find_sources",
    "follow_links",
    "find_image",
    "wiki_search",
    "wiki_summary",
];
pub(super) const WIKI_OPTIONAL_TOOL_NAMES: [&str; 2] = ["wiki_search", "wiki_summary"];

pub(super) fn build_optional_tool_allowlist(
    tool_preferences: Option<&ToolPreferences>,
) -> Option<HashSet<String>> {
    tool_preferences
        .and_then(|preferences| preferences.enabled_tools.as_ref())
        .map(|enabled_tools| {
            enabled_tools
                .iter()
                .map(|name| name.trim())
                .filter(|name| !name.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
}

/// Policy controlling which non-core tools survive grounded context pruning.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct GroundedToolPolicy {
    pub(super) can_open_pages: bool,
    pub(super) allow_web_search: bool,
    pub(super) allow_wiki_search: bool,
}

/// Whether a tool stays offered once retrieval has grounded the turn. Initial
/// retrieval is a candidate set, not proof, so scoped document reads,
/// attachment listing, searches and (when the turn carries web pages) opening
/// a page stay for recovery. `find_image` stays because it illustrates rather
/// than searches; explicitly enabled web/wiki searches and enabled custom
/// tools stay available as well.
pub(super) fn kept_with_grounded_context(
    tool_name: &str,
    policy: GroundedToolPolicy,
    is_custom_tool: bool,
) -> bool {
    match tool_name {
        "semantic_search" | "get_document" | "list_attachments" | "find_image" | "read_more" => {
            true
        }
        "fetch_url_content" | "follow_links" => policy.can_open_pages,
        "web_search" | "find_sources" => policy.allow_web_search,
        "wiki_search" | "wiki_summary" => policy.allow_wiki_search,
        _ => is_custom_tool,
    }
}

/// Whether a deep-research turn may search the web again after its first
/// round: the model can call tools and the turn allows web search. Only then
/// does the prompt ask it to.
pub(super) fn deep_research_searches_again(
    search_flags: SearchFlags,
    tool_preferences: Option<&ToolPreferences>,
    supports_tools: bool,
) -> bool {
    search_flags.deep_research_mode
        && supports_tools
        && optional_builtin_tool_allowed(
            "web_search",
            build_optional_tool_allowlist(tool_preferences).as_ref(),
            false,
        )
}

/// Whether an optional built-in tool may be offered this turn.
/// `fetch_url_content` is allowed without the web-search toggle when the turn
/// already knows the page (cited earlier, or returned by its own search): the
/// prompt names it as the way to re-read one. `find_image` follows the
/// web-search toggle, which keeps the tool list stable turn to turn.
pub(super) fn optional_builtin_tool_allowed(
    tool_name: &str,
    allowlist: Option<&HashSet<String>>,
    allow_url_fetch: bool,
) -> bool {
    if (tool_name == "fetch_url_content" || tool_name == "follow_links") && allow_url_fetch {
        return true;
    }
    let gate = if tool_name == "find_image" {
        "web_search"
    } else {
        tool_name
    };
    allowlist.is_some_and(|list| {
        list.contains(gate)
            || (matches!(gate, "find_sources" | "follow_links") && list.contains("web_search"))
    })
}

pub(super) fn build_llm_tool_definitions(
    container: &dyn ChatRetrieval,
    llm: &Arc<dyn lattice_core::application::ports::LLMPort>,
    tool_preferences: Option<&ToolPreferences>,
    custom_tools: &[CustomToolSettingsDto],
    allow_url_fetch: bool,
) -> Vec<lattice_core::application::ports::ToolDefinition> {
    if !llm.supports_tool_calling() {
        return Vec::new();
    }

    let enabled_custom_tools: std::collections::HashMap<String, &CustomToolSettingsDto> =
        custom_tools
            .iter()
            .filter(|tool| tool.enabled)
            .map(|tool| (tool.name.clone(), tool))
            .collect();

    let optional_allowlist = build_optional_tool_allowlist(tool_preferences);

    let registry = container.tools();
    let domain_tools = registry.list_tools();
    let mut definitions: Vec<lattice_core::application::ports::ToolDefinition> = domain_tools
        .into_iter()
        .filter(|tool| {
            let tool_name = tool.name.as_str();
            if CORE_TOOL_NAMES.contains(&tool_name) {
                return true;
            }

            if OPTIONAL_BUILTIN_TOOL_NAMES.contains(&tool_name) {
                return optional_builtin_tool_allowed(
                    tool_name,
                    optional_allowlist.as_ref(),
                    allow_url_fetch,
                );
            }

            if !enabled_custom_tools.contains_key(tool_name) {
                // Skip stale custom tool definitions that are no longer configured.
                return false;
            }

            optional_allowlist
                .as_ref()
                .is_none_or(|allowlist| allowlist.contains(tool_name))
        })
        .map(Into::into)
        .collect();

    let existing_names: HashSet<String> =
        definitions.iter().map(|tool| tool.name.clone()).collect();

    definitions.extend(
        enabled_custom_tools
            .values()
            .filter(|tool| !existing_names.contains(&tool.name))
            .filter(|tool| {
                optional_allowlist
                    .as_ref()
                    .is_none_or(|allowlist| allowlist.contains(&tool.name))
            })
            .map(|tool| lattice_core::application::ports::ToolDefinition {
                name: tool.name.clone(),
                description: tool.description.clone(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "query": {
                            "type": "string",
                            "description": "Query text passed to this custom endpoint"
                        },
                        "max_results": {
                            "type": "integer",
                            "description": "Requested max result count",
                            "default": tool.default_max_results,
                            "minimum": 1
                        }
                    },
                    "required": ["query"]
                }),
            }),
    );

    definitions
}
