use super::*;
use crate::features::conversation::chat::ports::ChatRetrieval;
use lattice_core::application::contracts::tools::builtin;

pub(super) const CORE_TOOL_NAMES: [&str; 5] = [
    builtin::SEMANTIC_SEARCH,
    builtin::GET_DOCUMENT,
    builtin::LIST_DOCUMENTS,
    builtin::LIST_ATTACHMENTS,
    builtin::READ_MORE,
];
/// The core tools that search or list the library. An Explorer turn reads the
/// library only when the user turns it on, so only then is it offered these.
pub(super) const LIBRARY_TOOL_NAMES: [&str; 2] =
    [builtin::SEMANTIC_SEARCH, builtin::LIST_DOCUMENTS];
/// The tools that read or reach beyond a source's own content and the
/// conversation: documents and attachments of the library, the web, the wiki,
/// pictures from the web. The user's custom tools reach outside too. A source
/// whose content others wrote is offered none of them (`offers_outside_tools`).
pub(super) const OUTSIDE_TOOL_NAMES: [&str; 9] = [
    builtin::GET_DOCUMENT,
    builtin::LIST_ATTACHMENTS,
    builtin::WEB_SEARCH,
    builtin::FETCH_URL_CONTENT,
    builtin::FIND_SOURCES,
    builtin::FOLLOW_LINKS,
    builtin::FIND_IMAGE,
    builtin::WIKI_SEARCH,
    builtin::WIKI_SUMMARY,
];
pub(super) const OPTIONAL_BUILTIN_TOOL_NAMES: [&str; 7] = [
    builtin::WEB_SEARCH,
    builtin::FETCH_URL_CONTENT,
    builtin::FIND_SOURCES,
    builtin::FOLLOW_LINKS,
    builtin::FIND_IMAGE,
    builtin::WIKI_SEARCH,
    builtin::WIKI_SUMMARY,
];
pub(super) const WIKI_OPTIONAL_TOOL_NAMES: [&str; 2] =
    [builtin::WIKI_SEARCH, builtin::WIKI_SUMMARY];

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
        builtin::SEMANTIC_SEARCH
        | builtin::GET_DOCUMENT
        | builtin::LIST_ATTACHMENTS
        | builtin::FIND_IMAGE
        | builtin::READ_MORE => true,
        builtin::FETCH_URL_CONTENT | builtin::FOLLOW_LINKS => policy.can_open_pages,
        builtin::WEB_SEARCH | builtin::FIND_SOURCES => policy.allow_web_search,
        builtin::WIKI_SEARCH | builtin::WIKI_SUMMARY => policy.allow_wiki_search,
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
            builtin::WEB_SEARCH,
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
    if (tool_name == builtin::FETCH_URL_CONTENT || tool_name == builtin::FOLLOW_LINKS)
        && allow_url_fetch
    {
        return true;
    }
    let gate = if tool_name == builtin::FIND_IMAGE {
        builtin::WEB_SEARCH
    } else {
        tool_name
    };
    allowlist.is_some_and(|list| {
        list.contains(gate)
            || (matches!(gate, builtin::FIND_SOURCES | builtin::FOLLOW_LINKS)
                && list.contains(builtin::WEB_SEARCH))
    })
}

/// The saved custom tools a turn may offer: the enabled ones whose name no
/// shipped tool claims. Settings saved before those names were reserved can
/// still hold a custom tool called, say, `web_search` or
/// `search_conversation_history`. Validation, the registry and the executor
/// already refuse it; offering its schema would also hide the real tool's
/// schema while a call to that name still runs the real tool.
pub(super) fn offerable_custom_tools(
    custom_tools: &[CustomToolSettingsDto],
) -> impl Iterator<Item = &CustomToolSettingsDto> {
    custom_tools
        .iter()
        .filter(|tool| tool.enabled && !builtin::is_builtin(tool.name.trim()))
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

    let enabled_custom_tools: std::collections::BTreeMap<String, &CustomToolSettingsDto> =
        offerable_custom_tools(custom_tools)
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

    // Sort deterministically by name so HashMap / registry insertion order
    // does not introduce spurious tool-schema drift across turns offering the
    // same tool set.
    definitions.sort_by(|a, b| a.name.cmp(&b.name));
    definitions
}
