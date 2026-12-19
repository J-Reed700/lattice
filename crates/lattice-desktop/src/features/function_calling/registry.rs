//! Function registry service
//!
//! Central registry for LLM-callable functions with metadata management.
//!
//! # Architecture
//!
//! - **Thread-safe**: Uses RwLock for concurrent access
//! - **Validation**: Validates tool definitions on registration
//! - **Statistics**: Tracks usage metrics

use crate::features::function_calling::FunctionRegistryTrait;
use lattice_core::application::contracts::tools::{builtin, RegistryStats, ToolDefinition};
use lattice_core::application::services::tool_handles as handles;
use lattice_core::domain::sourcing::Ecosystem;
use lattice_core::shared::error::{AppError, Result};
use parking_lot::RwLock;
use std::collections::HashMap;
use std::sync::Arc;

/// Function registry implementation
///
/// Manages a collection of callable functions for LLMs.
/// Thread-safe with RwLock for concurrent read access.
pub struct FunctionRegistry {
    /// Registered tools by name
    tools: Arc<RwLock<HashMap<String, ToolDefinition>>>,

    /// Usage statistics
    stats: Arc<RwLock<RegistryStats>>,
}

impl FunctionRegistry {
    /// Create a new empty registry
    pub fn new() -> Self {
        Self {
            tools: Arc::new(RwLock::new(HashMap::new())),
            stats: Arc::new(RwLock::new(RegistryStats::default())),
        }
    }

    /// Create a registry pre-populated with tools
    ///
    /// # Errors
    /// Returns error if any tool fails to register (duplicate names, validation errors)
    pub fn with_tools(tools: Vec<ToolDefinition>) -> Result<Self> {
        let registry = Self::new();
        for tool in tools {
            registry.register(tool)?;
        }
        Ok(registry)
    }

    /// Record a function call for statistics
    pub fn record_call(&self, function_name: &str) {
        let mut stats = self.stats.write();
        stats.record_call(function_name);
    }
}

impl Default for FunctionRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl FunctionRegistryTrait for FunctionRegistry {
    fn register(&self, tool: ToolDefinition) -> Result<()> {
        let mut tools = self.tools.write();

        if tools.contains_key(&tool.name) {
            return Err(AppError::InvalidData(format!(
                "Function '{}' is already registered",
                tool.name
            )));
        }

        tools.insert(tool.name.clone(), tool);

        let mut stats = self.stats.write();
        stats.total_functions = tools.len();

        Ok(())
    }

    fn unregister(&self, name: &str) -> bool {
        let mut tools = self.tools.write();
        let removed = tools.remove(name).is_some();
        if removed {
            let mut stats = self.stats.write();
            stats.total_functions = tools.len();
        }
        removed
    }

    fn record_call(&self, function_name: &str) {
        FunctionRegistry::record_call(self, function_name);
    }

    fn get_tool(&self, name: &str) -> Option<ToolDefinition> {
        self.tools.read().get(name).cloned()
    }

    fn list_tools(&self) -> Vec<ToolDefinition> {
        self.tools.read().values().cloned().collect()
    }

    fn stats(&self) -> RegistryStats {
        self.stats.read().clone()
    }
}

/// Initialize registry with built-in functions
///
/// Registers built-ins:
/// - semantic_search
/// - get_document
/// - list_documents
/// - list_attachments
/// - web_search
/// - fetch_url_content
/// - find_sources
/// - follow_links
/// - find_image
/// - wiki_search
/// - wiki_summary
/// - read_more
pub fn init_function_registry() -> Result<FunctionRegistry> {
    use serde_json::json;

    let registry = FunctionRegistry::new();

    registry.register(ToolDefinition::new(
        builtin::SEMANTIC_SEARCH,
        "Search the user's document lattice using semantic, keyword, or hybrid ranking. Returns a ranked subset, not a complete inventory. Scores measure query relevance within the selected algorithm; they are not confidence probabilities or diagnostics of embedding quality. Verify claims from the returned text.",
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Search query describing what to find"
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum number of results to return (1-50)",
                    "default": 10,
                    "minimum": 1,
                    "maximum": 50
                },
                "threshold": {
                    "type": "number",
                    "description": "Minimum similarity score (0.0-1.0). Lower = more results",
                    "default": 0.3,
                    "minimum": 0.0,
                    "maximum": 1.0
                },
                "search_mode": {
                    "type": "string",
                    "enum": ["semantic", "keyword", "hybrid"],
                    "description": "Search algorithm: semantic (embeddings), keyword (BM25), or hybrid (both)",
                    "default": "hybrid"
                },
                "file_types": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Filter by file extensions (e.g., ['pdf', 'txt'])"
                },
                "date_from": {
                    "type": "string",
                    "format": "date-time",
                    "description": "Only return documents modified after this date (ISO 8601)"
                },
                "date_to": {
                    "type": "string",
                    "format": "date-time",
                    "description": "Only return documents modified before this date (ISO 8601)"
                }
            },
            "required": ["query"]
        })
    )?)?;

    registry.register(ToolDefinition::new(
        builtin::GET_DOCUMENT,
        "Retrieve content from a specific document. Use this after semantic_search to inspect document text. A long document is read in parts: each result says which characters it holds and, when the document goes on, names the point to read on from. Positions count characters of extracted text, not the original PDF's pages or printed page numbers.",
        json!({
            "type": "object",
            "properties": {
                "document": handles::document_property(),
                "max_content_length": {
                    "type": "integer",
                    "description": "Characters to return; the app fits this to the room the result has",
                    "minimum": 1
                }
            },
            "required": []
        })
    )?)?;

    registry.register(ToolDefinition::new(
        builtin::LIST_DOCUMENTS,
        "Browse and filter documents in the lattice. Use this to explore what documents exist, filter by type/date/tags, or get recent/favorite documents.",
        json!({
            "type": "object",
            "properties": {
                "filter_mode": {
                    "type": "string",
                    "enum": ["all", "recent", "favorites", "by_tag", "by_type"],
                    "description": "Filtering mode for documents",
                    "default": "all"
                },
                "file_types": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Filter by file extensions (for 'by_type' mode)"
                },
                "tags": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Filter by tags (for 'by_tag' mode)"
                },
                "date_from": {
                    "type": "string",
                    "format": "date-time",
                    "description": "Only return documents modified after this date"
                },
                "date_to": {
                    "type": "string",
                    "format": "date-time",
                    "description": "Only return documents modified before this date"
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum number of documents to return (1-500)",
                    "default": 50,
                    "minimum": 1,
                    "maximum": 500
                },
                "sort_by": {
                    "type": "string",
                    "enum": ["modified", "created", "name", "size"],
                    "description": "Sort field",
                    "default": "modified"
                },
                "sort_order": {
                    "type": "string",
                    "enum": ["asc", "desc"],
                    "description": "Sort direction",
                    "default": "desc"
                }
            },
            "required": []
        })
    )?)?;

    // A file the reader attached to *this* conversation is not in the library
    // and `list_documents` will not show it. It is carried whole into the turn
    // it arrives on and then only reachable by search, so without this the
    // model has no way to ask "what did they attach?" several turns later.
    registry.register(ToolDefinition::new(
        builtin::LIST_ATTACHMENTS,
        "List the files the reader attached to this conversation. These belong to this chat only — they are not in the library and list_documents will not show them. Use this when the reader refers to a file they attached earlier, then pass its name to get_document to read it.",
        json!({
            "type": "object",
            "properties": {},
            "required": []
        })
    )?)?;

    registry.register(ToolDefinition::new(
        builtin::WEB_SEARCH,
        "Search the web with pagination and provider enrichment when information isn't in the lattice. Supports DuckDuckGo and optional Wikipedia blending.",
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Web search query"
                },
                "site": {
                    "type": "string",
                    "description": "Optional host or host/path to search within, e.g. learn.microsoft.com or docs.python.org/3"
                },
                "after": {
                    "type": "string",
                    "description": "Optional ISO date (YYYY-MM-DD): only pages published after this date"
                },
                "alternatives": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Up to three rewordings tried only if the first query is thin"
                },
                "max_results": {
                    "type": "integer",
                    "description": "Maximum number of web results to return for this page (1-50)",
                    "default": 5,
                    "minimum": 1,
                    "maximum": 50
                },
                "providers": {
                    "type": "array",
                    "description": "Preferred provider order",
                    "items": {
                        "type": "string",
                        "enum": ["duckduckgo", "wikipedia"]
                    }
                },
                "include_wikipedia": {
                    "type": "boolean",
                    "description": "Include Wikipedia enrichment in web results",
                    "default": false
                },
                "depth": {
                    "type": "integer",
                    "description": "Recursive deep-research depth",
                    "default": 1,
                    "minimum": 1
                },
                "branch_queries": {
                    "type": "integer",
                    "description": "Maximum follow-up branches per depth step",
                    "default": 2,
                    "minimum": 1
                },
                "followup_queries": {
                    "type": "array",
                    "description": "Further searches to run when depth > 1, each a different angle on the same subject (3-8 words each)",
                    "items": { "type": "string" }
                }
            },
            "required": ["query"]
        })
    )?)?;

    registry.register(ToolDefinition::new(
        builtin::FETCH_URL_CONTENT,
        "Fetch and extract readable text from a web URL. Use this after web_search to get full content from interesting results, or when the user provides a URL to read/analyze.",
        json!({
            "type": "object",
            "properties": {
                "url": {
                    "type": "string",
                    "description": "URL to fetch and extract content from"
                },
                "as_of": {
                    "type": "string",
                    "description": "Read the archived copy nearest this ISO date (YYYY-MM-DD) instead of the live page"
                }
            },
            "required": ["url"]
        })
    )?)?;

    registry.register(ToolDefinition::new(
        builtin::FIND_SOURCES,
        "Find primary sources for a subject: the owner's official docs, a package's registry record and repo, a paper by title or DOI, a standard (RFC, W3C, ECMA), a law, or a Q&A thread. Routes to the right registries and bodies, then the web. Returns leads with the owner's domain marked.",
        json!({
            "type": "object",
            "properties": {
                "kind": {
                    "type": "string",
                    "enum": ["official_docs", "package", "paper", "standard", "law", "community", "encyclopedia"]
                },
                "query": {
                    "type": "string",
                    "description": "What to find, e.g. 'AsyncLocal<T> flow', 'tokio', 'Attention is all you need', 'RFC 9110 Retry-After'"
                },
                "subject": {
                    "type": "string",
                    "description": "The entity that owns the answer when known: a product, organisation, package or standards body"
                },
                "identifier": {
                    "type": "string",
                    "description": "Optional exact id: DOI, arXiv id, 'npm:react', 'crates:tokio', 'pypi:requests', 'rfc:9110', 'celex:32016R0679'"
                },
                "ecosystem": {
                    "type": "string",
                    "enum": Ecosystem::ALL.map(Ecosystem::as_str),
                    "description": "For a package: the registry it is published in, from the language you are working in. Without it the name is looked up in every registry, and a name several registries hold is nobody's"
                },
                "site": {
                    "type": "string",
                    "description": "Optional host or host/path to search within"
                },
                "max_results": {
                    "type": "integer",
                    "default": 5,
                    "minimum": 1,
                    "maximum": 50
                }
            },
            "required": ["kind", "query"]
        })
    )?)?;

    registry.register(ToolDefinition::new(
        builtin::FOLLOW_LINKS,
        "List the links a page you have read makes, with the sentence each sits in, so you can open the page it cites instead of trusting the page that cites it.",
        json!({
            "type": "object",
            "properties": {
                "url": {
                    "type": "string",
                    "description": "URL of the page whose outbound links to list"
                }
            },
            "required": ["url"]
        })
    )?)?;

    registry.register(ToolDefinition::new(
        builtin::FIND_IMAGE,
        "Find a real photograph or illustration of a concrete subject (an object, place, organism, person, artwork, machine, event) when seeing it would genuinely help the reader. Searches Wikimedia Commons, or takes the main picture of a page you read this turn when from_page_url is given. Each result is already stored; place one by writing its name, like [i2], alone on its own line. Never write an image address yourself: only a name from this result displays.",
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "What the picture should show, 2-6 words, e.g. 'Saturn V rocket launch'"
                },
                "from_page_url": {
                    "type": "string",
                    "description": "A page read this turn whose main picture you want instead of a search"
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 6,
                    "description": "How many candidates to return (default 3)"
                }
            },
            "required": ["query"]
        })
    )?)?;

    registry.register(ToolDefinition::new(
        builtin::WIKI_SEARCH,
        "Search Wikipedia titles and snippets. Use this for factual background when broad web search is noisy or blocked.",
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Wikipedia search query"
                },
                "max_results": {
                    "type": "integer",
                    "description": "Maximum number of results to return (1-10)",
                    "default": 5,
                    "minimum": 1,
                    "maximum": 10
                }
            },
            "required": ["query"]
        })
    )?)?;

    registry.register(ToolDefinition::new(
        builtin::WIKI_SUMMARY,
        "Fetch the lead summary for a specific Wikipedia page title. Use this after wiki_search when you need concise, sourced overview text.",
        json!({
            "type": "object",
            "properties": {
                "title": {
                    "type": "string",
                    "description": "Exact or near-exact Wikipedia article title"
                }
            },
            "required": ["title"]
        })
    )?)?;

    registry.register(handles::read_more_definition()?)?;

    Ok(registry)
}

/// Register user-defined custom query tools from settings.
///
/// Custom tools are exposed as regular LLM functions and routed at runtime by
/// the function executor.
pub fn register_custom_query_tools(
    registry: &dyn FunctionRegistryTrait,
    custom_tools: &[lattice_core::application::contracts::settings::CustomToolSettingsDto],
) -> Result<()> {
    use serde_json::json;

    for tool in custom_tools {
        if !tool.enabled {
            continue;
        }
        // Registering it would fail, since the built-in holds the name, and
        // stop every custom tool after it from registering.
        if builtin::is_builtin(tool.name.trim()) {
            tracing::warn!(
                tool = %tool.name,
                "A custom tool has a built-in tool's name; it is not registered"
            );
            continue;
        }

        let definition = ToolDefinition::new(
            tool.name.clone(),
            tool.description.clone(),
            json!({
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
        )?;

        registry.register(definition)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_registry_creation() {
        let registry = FunctionRegistry::new();
        assert_eq!(registry.list_tools().len(), 0);
    }

    #[test]
    fn test_register_tool() {
        let registry = FunctionRegistry::new();
        let tool = ToolDefinition::new(
            "test_function",
            "A test function",
            json!({"type": "object", "properties": {}}),
        )
        .unwrap();

        let result = registry.register(tool.clone());
        assert!(result.is_ok());

        assert_eq!(registry.list_tools().len(), 1);
        assert!(registry.get_tool("test_function").is_some());
    }

    #[test]
    fn test_duplicate_registration() {
        let registry = FunctionRegistry::new();
        let tool = ToolDefinition::new(
            "test_function",
            "A test function",
            json!({"type": "object", "properties": {}}),
        )
        .unwrap();

        registry.register(tool.clone()).unwrap();
        let result = registry.register(tool);

        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("already registered"));
    }

    #[test]
    fn test_init_function_registry() {
        let registry = init_function_registry().unwrap();
        let tools = registry.list_tools();

        assert_eq!(tools.len(), 12);

        assert!(registry.get_tool("semantic_search").is_some());
        assert!(registry.get_tool("get_document").is_some());
        assert!(registry.get_tool("list_documents").is_some());
        assert!(registry.get_tool("list_attachments").is_some());
        assert!(registry.get_tool("web_search").is_some());
        assert!(registry.get_tool("fetch_url_content").is_some());
        assert!(registry.get_tool("find_sources").is_some());
        assert!(registry.get_tool("follow_links").is_some());
        assert!(registry.get_tool("find_image").is_some());
        assert!(registry.get_tool("wiki_search").is_some());
        assert!(registry.get_tool("wiki_summary").is_some());
        assert!(registry.get_tool("read_more").is_some());
    }

    #[test]
    fn no_tool_schema_asks_the_model_for_an_id_an_offset_or_a_page() {
        let registry = init_function_registry().unwrap();
        for tool in registry.list_tools() {
            let properties = tool.input_schema["properties"].as_object().unwrap();
            for name in ["document_id", "offset", "page", "start_line", "near_text"] {
                assert!(
                    !properties.contains_key(name),
                    "{} still takes {name}",
                    tool.name
                );
            }
        }
    }

    #[test]
    fn test_stats() {
        let registry = FunctionRegistry::new();
        let tool = ToolDefinition::new("test", "test", json!({"type": "object", "properties": {}}))
            .unwrap();
        registry.register(tool).unwrap();

        registry.record_call("test");
        registry.record_call("test");

        let stats = registry.stats();
        assert_eq!(stats.total_functions, 1);
        assert_eq!(stats.call_counts.get("test"), Some(&2));
    }

    #[test]
    fn test_register_custom_query_tools() {
        let registry = FunctionRegistry::new();
        let tools = vec![
            lattice_core::application::contracts::settings::CustomToolSettingsDto {
                enabled: true,
                name: "pubmed_search".to_string(),
                description: "Search PubMed".to_string(),
                endpoint: "https://example.org/search".to_string(),
                query_param: "q".to_string(),
                max_results_param: Some("limit".to_string()),
                default_max_results: 5,
            },
            lattice_core::application::contracts::settings::CustomToolSettingsDto {
                enabled: false,
                name: "disabled_tool".to_string(),
                description: "Disabled".to_string(),
                endpoint: "https://example.org/disabled".to_string(),
                query_param: "q".to_string(),
                max_results_param: Some("limit".to_string()),
                default_max_results: 5,
            },
        ];

        register_custom_query_tools(&registry, &tools).expect("custom tool registration");

        assert!(registry.get_tool("pubmed_search").is_some());
        assert!(registry.get_tool("disabled_tool").is_none());
    }
}
