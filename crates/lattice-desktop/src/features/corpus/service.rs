//! Composite corpus service aggregating segregated corpus provider ports.
//!
//! Aggregates `CorpusCatalogPort` implementations concurrently and dispatches
//! browsing, reading, search, and host-action requests strictly by
//! `source_id.provider()`.

use futures::future::join_all;
use lattice_core::application::contracts::corpus::{
    CorpusEntryContentDto, CorpusEntryPageDto, CorpusListRequestDto, CorpusProviderErrorDto,
    CorpusSearchPageDto, CorpusSearchRequestDto, CorpusSourceDto, CorpusSourceListDto,
};
use lattice_core::application::ports::corpus::{
    CorpusActionPort, CorpusBrowserPort, CorpusCatalogPort, CorpusSearchPort,
};
use lattice_core::domain::corpus::CorpusSourceId;
use lattice_core::shared::ipc::ApiError;
use lattice_core::shared::{AppError, Result};
use std::collections::HashMap;
use std::sync::Arc;

/// Aggregates registered corpus providers behind one immutable service.
#[derive(Default)]
pub struct CompositeCorpusService {
    catalogs: Vec<Arc<dyn CorpusCatalogPort>>,
    browsers: HashMap<&'static str, Arc<dyn CorpusBrowserPort>>,
    searchers: HashMap<&'static str, Arc<dyn CorpusSearchPort>>,
    actions: HashMap<&'static str, Arc<dyn CorpusActionPort>>,
}

impl CompositeCorpusService {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a full provider implementing all four corpus ports.
    pub fn register_provider<P>(&mut self, provider: Arc<P>)
    where
        P: CorpusCatalogPort + CorpusBrowserPort + CorpusSearchPort + CorpusActionPort + 'static,
    {
        let catalog: Arc<dyn CorpusCatalogPort> = provider.clone();
        let browser: Arc<dyn CorpusBrowserPort> = provider.clone();
        let searcher: Arc<dyn CorpusSearchPort> = provider.clone();
        let action: Arc<dyn CorpusActionPort> = provider;
        self.register_catalog(catalog);
        self.register_browser(browser);
        self.register_searcher(searcher);
        self.register_action(action);
    }

    pub fn register_catalog(&mut self, catalog: Arc<dyn CorpusCatalogPort>) {
        self.catalogs.push(catalog);
    }

    pub fn register_browser(&mut self, browser: Arc<dyn CorpusBrowserPort>) {
        self.browsers.insert(browser.provider_id(), browser);
    }

    pub fn register_searcher(&mut self, searcher: Arc<dyn CorpusSearchPort>) {
        self.searchers.insert(searcher.provider_id(), searcher);
    }

    pub fn register_action(&mut self, action: Arc<dyn CorpusActionPort>) {
        self.actions.insert(action.provider_id(), action);
    }

    /// Aggregates all registered catalogs concurrently, ordered by provider
    /// registration group, pinned sources first, then most recent activity.
    ///
    /// Failing catalog providers are logged and surfaced in `provider_errors`
    /// so one unhealthy provider never breaks healthy ones while callers still
    /// know which provider failed; an error is returned when every registered
    /// catalog provider fails.
    pub async fn list_sources(&self) -> Result<CorpusSourceListDto> {
        if self.catalogs.is_empty() {
            return Ok(CorpusSourceListDto::default());
        }
        let futures = self.catalogs.iter().enumerate().map(|(group, catalog)| {
            let catalog = Arc::clone(catalog);
            async move {
                let provider = catalog.provider_id();
                let mut sources = match catalog.list_sources().await {
                    Ok(sources) => sources,
                    Err(error) => {
                        tracing::warn!(
                            provider,
                            error = %error,
                            "Corpus catalog provider failed while listing sources; skipping provider"
                        );
                        return Err((provider, error));
                    }
                };
                sources.sort_by(|a, b| {
                    b.pinned
                        .cmp(&a.pinned)
                        .then_with(|| b.last_activity_at.cmp(&a.last_activity_at))
                        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                        .then_with(|| a.id.cmp(&b.id))
                });
                Ok::<(usize, Vec<CorpusSourceDto>), (&'static str, AppError)>((group, sources))
            }
        });
        let results = join_all(futures).await;
        let mut grouped = Vec::with_capacity(results.len());
        let mut provider_errors = Vec::new();
        let mut first_error: Option<AppError> = None;
        for result in results {
            match result {
                Ok(group_sources) => grouped.push(group_sources),
                Err((provider, error)) => {
                    let sanitized_message = ApiError::from(error.clone()).message;
                    provider_errors.push(CorpusProviderErrorDto {
                        provider: provider.to_string(),
                        message: sanitized_message,
                    });
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        if grouped.is_empty() {
            if let Some(error) = first_error {
                return Err(error);
            }
        }
        grouped.sort_by_key(|(group, _)| *group);
        provider_errors.sort_by(|a, b| {
            a.provider
                .cmp(&b.provider)
                .then_with(|| a.message.cmp(&b.message))
        });
        Ok(CorpusSourceListDto {
            sources: grouped
                .into_iter()
                .flat_map(|(_, sources)| sources)
                .collect(),
            provider_errors,
        })
    }

    pub async fn list_entries(&self, req: &CorpusListRequestDto) -> Result<CorpusEntryPageDto> {
        let browser = self.browser_for(&req.source_id)?;
        browser.list_entries(req).await
    }

    pub async fn read_entry(
        &self,
        source_id: &CorpusSourceId,
        entry_path: &str,
    ) -> Result<CorpusEntryContentDto> {
        let browser = self.browser_for(source_id)?;
        browser.read_entry(source_id, entry_path).await
    }

    pub async fn read_entry_bytes(
        &self,
        source_id: &CorpusSourceId,
        entry_path: &str,
    ) -> Result<Vec<u8>> {
        let browser = self.browser_for(source_id)?;
        browser.read_entry_bytes(source_id, entry_path).await
    }

    pub async fn search(&self, req: &CorpusSearchRequestDto) -> Result<CorpusSearchPageDto> {
        let searcher = self
            .searchers
            .get(req.source_id.provider())
            .ok_or_else(|| {
                AppError::NotFound(format!(
                    "Unknown corpus search provider '{}' for source '{}'",
                    req.source_id.provider(),
                    req.source_id
                ))
            })?;
        searcher.search(req).await
    }

    pub async fn reveal_entry(&self, source_id: &CorpusSourceId, entry_path: &str) -> Result<()> {
        let action = self.actions.get(source_id.provider()).ok_or_else(|| {
            AppError::NotFound(format!(
                "Unknown corpus action provider '{}' for source '{}'",
                source_id.provider(),
                source_id
            ))
        })?;
        action.reveal_entry(source_id, entry_path).await
    }

    fn browser_for(&self, source_id: &CorpusSourceId) -> Result<&Arc<dyn CorpusBrowserPort>> {
        self.browsers.get(source_id.provider()).ok_or_else(|| {
            AppError::NotFound(format!(
                "Unknown corpus provider '{}' for source '{}'",
                source_id.provider(),
                source_id
            ))
        })
    }
}
