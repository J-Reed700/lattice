//! Validates tool-call arguments against their JSON Schema and dispatches them to handlers.

mod custom_tools;
mod dispatch;
mod document_tools;
mod search_tools;
mod web_tools;

use crate::function_calling::{FunctionExecutorTrait, FunctionRegistryTrait};
use async_trait::async_trait;
use jsonschema::JSONSchema;
use lattice_core::application::contracts::settings::CustomToolSettingsDto;
use lattice_core::application::contracts::tools::builtin;
use lattice_core::application::contracts::tools::{FunctionCall, FunctionResult};
use lattice_core::application::ports::hybrid_search::HybridSearchTrait;
use lattice_core::application::ports::{
    BM25SearchTrait, ChunkRepositoryPort, DocumentRepository, EmbeddingPort,
    FavoritesRepositoryPort, FileStoragePort, RecentDocumentsRepositoryPort, SearchServiceTrait,
    TagServiceTrait, WebServiceTrait,
};
use lattice_core::shared::error::{AppError, Result};
use reqwest::Client;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::RwLock;
use tracing::{error, info};

const WIKIPEDIA_USER_AGENT: &str = concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION"));

/// Function executor implementation
///
/// Routes function calls to appropriate handlers with security controls.
pub struct FunctionExecutor {
    /// Function registry for validation
    registry: Arc<dyn FunctionRegistryTrait>,

    /// Embedding service for semantic search
    embedding_service: Arc<dyn EmbeddingPort>,

    /// Search service for semantic/vector search
    search_service: Arc<dyn SearchServiceTrait>,

    /// BM25 search service for keyword search
    bm25_service: Arc<dyn BM25SearchTrait>,

    /// The library search orchestrator chat runs, for hybrid searches
    hybrid_search: Arc<dyn HybridSearchTrait>,

    /// Document repository for document operations (DDD ports)
    document_repository: Arc<dyn DocumentRepository>,

    /// Chunk repository for chunk counts
    chunk_repository: Arc<dyn ChunkRepositoryPort>,

    /// Tag service for document tags
    tag_service: Arc<dyn TagServiceTrait>,

    /// Favorites repository for favorite status
    favorites_repository: Arc<dyn FavoritesRepositoryPort>,

    /// Recent documents repository for recent filters
    recent_documents_repository: Arc<dyn RecentDocumentsRepositoryPort>,

    /// File storage for document content and metadata
    file_storage: Arc<dyn FileStoragePort>,

    /// Web service for search and URL fetching.
    web_service: Arc<dyn WebServiceTrait>,

    /// Custom tools loaded from user settings.
    custom_tools: RwLock<HashMap<String, CustomToolSettingsDto>>,

    /// The public-web client the Wikipedia tools read with.
    http_client: Client,

    /// The client a custom tool's endpoint is called with.
    custom_tool_client: Client,
}

/// The registry, services and repositories the built-in tools run against.
pub struct FunctionExecutorServices {
    pub registry: Arc<dyn FunctionRegistryTrait>,
    pub embedding_service: Arc<dyn EmbeddingPort>,
    pub search_service: Arc<dyn SearchServiceTrait>,
    pub bm25_service: Arc<dyn BM25SearchTrait>,
    pub hybrid_search: Arc<dyn HybridSearchTrait>,
    pub document_repository: Arc<dyn DocumentRepository>,
    pub chunk_repository: Arc<dyn ChunkRepositoryPort>,
    pub tag_service: Arc<dyn TagServiceTrait>,
    pub favorites_repository: Arc<dyn FavoritesRepositoryPort>,
    pub recent_documents_repository: Arc<dyn RecentDocumentsRepositoryPort>,
    pub file_storage: Arc<dyn FileStoragePort>,
    pub web_service: Arc<dyn WebServiceTrait>,
    /// The public-web client: its redirects and the names it resolves are held
    /// to the address guard. For the Wikipedia tools.
    pub http_client: Client,
    /// The client for an endpoint the user named: it follows no redirect. For
    /// custom tools.
    pub custom_tool_client: Client,
}

/// The custom tools the executor may run: the enabled ones whose name no
/// built-in tool has. Settings refuse a built-in's name; this also covers
/// settings saved before a built-in tool took it.
fn runnable(
    custom_tools: HashMap<String, CustomToolSettingsDto>,
) -> HashMap<String, CustomToolSettingsDto> {
    custom_tools
        .into_iter()
        .filter(|(name, tool)| {
            tool.enabled
                && !builtin::is_builtin(name.trim())
                && !builtin::is_builtin(tool.name.trim())
        })
        .collect()
}

impl FunctionExecutor {
    /// The client the Wikipedia tools read with, for tests of its address guard.
    #[cfg(any(test, feature = "test-support"))]
    pub fn http_client(&self) -> &Client {
        &self.http_client
    }

    /// The custom tools a call would reach, for tests of what may be one.
    #[cfg(any(test, feature = "test-support"))]
    pub fn custom_tool_names(&self) -> Vec<String> {
        self.custom_tools
            .read()
            .map(|tools| tools.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// Create a new function executor with no custom tools
    pub fn new(services: FunctionExecutorServices) -> Self {
        Self::new_with_custom_tools(services, HashMap::new())
    }

    /// Create a function executor that also runs the user's custom tools, by name.
    pub fn new_with_custom_tools(
        services: FunctionExecutorServices,
        custom_tools: HashMap<String, CustomToolSettingsDto>,
    ) -> Self {
        let FunctionExecutorServices {
            registry,
            embedding_service,
            search_service,
            bm25_service,
            hybrid_search,
            document_repository,
            chunk_repository,
            tag_service,
            favorites_repository,
            recent_documents_repository,
            file_storage,
            web_service,
            http_client,
            custom_tool_client,
        } = services;
        Self {
            registry,
            embedding_service,
            search_service,
            bm25_service,
            hybrid_search,
            document_repository,
            chunk_repository,
            tag_service,
            favorites_repository,
            recent_documents_repository,
            file_storage,
            web_service,
            custom_tools: RwLock::new(runnable(custom_tools)),
            http_client,
            custom_tool_client,
        }
    }
}

#[async_trait]
impl FunctionExecutorTrait for FunctionExecutor {
    async fn execute(&self, call: FunctionCall) -> Result<FunctionResult> {
        info!(
            "Executing function call: name='{}', id='{}'",
            call.name, call.id
        );

        let is_registered = self.registry.get_tool(&call.name).is_some();
        let has_custom_handler = self
            .custom_tools
            .read()
            .ok()
            .is_some_and(|tools| tools.contains_key(call.name.as_str()));

        if !is_registered && !has_custom_handler {
            error!("Function '{}' not found in registry", call.name);
            return Ok(FunctionResult::error(
                "FUNCTION_NOT_FOUND",
                format!("Function '{}' is not registered", call.name),
            ));
        }

        let normalized_arguments = Self::normalize_tool_arguments(&call.name, &call.arguments);
        let normalized_arguments = match self.registry.get_tool(&call.name) {
            Some(tool) => Self::clamp_to_declared_ranges(&tool.input_schema, normalized_arguments),
            None => normalized_arguments,
        };

        if let Err(e) = self.validate_arguments(&call.name, &normalized_arguments) {
            error!("Invalid arguments for '{}': {}", call.name, e);
            return Ok(FunctionResult::error("INVALID_ARGUMENTS", e.to_string()));
        }

        self.registry.record_call(&call.name);

        // Route to appropriate handler
        let result = match call.name.as_str() {
            builtin::SEMANTIC_SEARCH => self.handle_semantic_search(&normalized_arguments).await,
            builtin::GET_DOCUMENT => self.handle_get_document(&normalized_arguments).await,
            builtin::LIST_DOCUMENTS => self.handle_list_documents(&normalized_arguments).await,
            builtin::WEB_SEARCH => self.handle_web_search(&normalized_arguments).await,
            builtin::FETCH_URL_CONTENT => self.handle_fetch_url(&normalized_arguments).await,
            builtin::FIND_SOURCES => self.handle_find_sources(&normalized_arguments).await,
            builtin::FOLLOW_LINKS => self.handle_follow_links(&normalized_arguments).await,
            builtin::WIKI_SEARCH => self.handle_wiki_search(&normalized_arguments).await,
            builtin::WIKI_SUMMARY => self.handle_wiki_summary(&normalized_arguments).await,
            // Listed and validated here, but a chat turn answers these itself
            // (`tool_loop`): there is nothing to run outside one.
            builtin::FIND_IMAGE | builtin::LIST_ATTACHMENTS => Ok(FunctionResult::error(
                "chat_only",
                format!("{} runs inside a chat turn", call.name),
            )),
            _ => match self
                .custom_tools
                .read()
                .ok()
                .and_then(|tools| tools.get(call.name.as_str()).cloned())
            {
                Some(custom_tool) => {
                    self.handle_custom_query_tool(&custom_tool, &normalized_arguments)
                        .await
                }
                None => {
                    error!("No handler for function '{}'", call.name);
                    return Ok(FunctionResult::error(
                        "NO_HANDLER",
                        format!("No handler implemented for function '{}'", call.name),
                    ));
                }
            },
        };

        match result {
            Ok(function_result) => {
                info!("Function '{}' executed successfully", call.name);
                Ok(function_result)
            }
            Err(e) => {
                error!("Function '{}' failed: {}", call.name, e);
                Ok(FunctionResult::error("EXECUTION_ERROR", e.to_string()))
            }
        }
    }

    fn set_custom_tools(&self, custom_tools: HashMap<String, CustomToolSettingsDto>) {
        let custom_tools = runnable(custom_tools);
        if let Ok(mut guard) = self.custom_tools.write() {
            for old_name in guard.keys() {
                self.registry.unregister(old_name);
            }
            let enabled_tools: Vec<CustomToolSettingsDto> =
                custom_tools.values().cloned().collect();
            for tool in &enabled_tools {
                self.registry.unregister(&tool.name);
            }
            if let Err(e) = crate::function_calling::registry::register_custom_query_tools(
                self.registry.as_ref(),
                &enabled_tools,
            ) {
                error!("Failed to sync custom tools into function registry: {}", e);
            }
            *guard = custom_tools;
        }
    }

    fn validate_arguments(&self, function_name: &str, arguments: &serde_json::Value) -> Result<()> {
        if let Some(tool) = self.registry.get_tool(function_name) {
            // Basic validation: check that arguments is an object
            if !arguments.is_object() {
                return Err(AppError::InvalidInput(
                    "Arguments must be a JSON object".to_string(),
                ));
            }
            let retired_removed;
            let arguments = if function_name == builtin::WEB_SEARCH {
                retired_removed = Self::without_retired_providers(arguments);
                &retired_removed
            } else {
                arguments
            };

            let schema = JSONSchema::compile(&Self::without_declared_ranges(&tool.input_schema))
                .map_err(|e| {
                    AppError::InvalidInput(format!("Invalid schema for '{}': {}", function_name, e))
                })?;

            if let Err(errors) = schema.validate(arguments) {
                let message = errors
                    .into_iter()
                    .next()
                    .map(|error| error.to_string())
                    .unwrap_or_else(|| "Schema validation failed".to_string());
                return Err(AppError::InvalidInput(message));
            }

            return Ok(());
        }

        if self
            .custom_tools
            .read()
            .ok()
            .is_some_and(|tools| tools.contains_key(function_name))
        {
            return Self::validate_custom_query_arguments(arguments);
        }

        Err(AppError::InvalidData(format!(
            "Function '{}' not found",
            function_name
        )))
    }
}
