//! Web feature dependency injection.

use std::path::Path;
use std::sync::Arc;

use crate::features::web::services::archive::WebArchiveService;
use crate::features::web::services::article_extractor::ArticleExtractorService;
use crate::features::web::services::library_pdf::LibraryPdf;
use crate::features::web::services::web::WebService;
use crate::features::web::traits::ArticleExtractorServiceTrait;
use crate::features::web::use_cases::{GetUrlPreviewUseCase, IngestWebUrlUseCase};
use crate::features::web::{
    WebArchiveServiceTrait, WebCaptureServiceTrait, WebIngestionServiceTrait,
};
use crate::interfaces::di::Container;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_web::services::capture::WebCaptureService;
use lattice_web::services::ingestion::WebIngestionService;

#[derive(Clone)]
pub struct WebDi {
    pub web_ingestion_service: Arc<dyn WebIngestionServiceTrait>,
    pub web_capture_service: Arc<dyn WebCaptureServiceTrait>,
    pub article_extractor_service: Arc<dyn ArticleExtractorServiceTrait>,
    pub web_archive: Arc<dyn WebArchiveServiceTrait>,
    pub ingest_web_url_use_case: Arc<IngestWebUrlUseCase>,
    pub get_url_preview_use_case: Arc<GetUrlPreviewUseCase>,
}

/// The one web archive the app has: saving, deleting, opening and naming
/// articles all ask this instance, so it is built once and handed to each.
pub fn build_archive() -> Result<Arc<dyn WebArchiveServiceTrait>> {
    Ok(Arc::new(
        WebArchiveService::new()
            .map_err(|e| AppError::Other(format!("Failed to create web archive service: {}", e)))?,
    ) as Arc<dyn WebArchiveServiceTrait>)
}

pub fn build(
    embedding: Arc<dyn lattice_core::application::ports::EmbeddingPort>,
    store: Arc<dyn lattice_core::application::ports::IngestedDocumentStorePort>,
    vector_search: Arc<dyn lattice_core::application::ports::VectorSearchPort>,
    query_cache: Arc<dyn lattice_core::application::ports::SearchResultCachePort>,
    web_archive: Arc<dyn WebArchiveServiceTrait>,
) -> Result<WebDi> {
    let web_capture_service =
        Arc::new(WebCaptureService::new()?) as Arc<dyn WebCaptureServiceTrait>;
    let article_extractor_service =
        Arc::new(ArticleExtractorService::new()?) as Arc<dyn ArticleExtractorServiceTrait>;
    let web_ingestion_service = Arc::new(
        WebIngestionService::builder()
            .article_extractor(article_extractor_service.clone())
            .web_archive(web_archive.clone())
            .embedding_service(embedding)
            .index_storage(store)
            .vector_search(vector_search)
            .query_cache(query_cache)
            .build()?,
    ) as Arc<dyn WebIngestionServiceTrait>;

    Ok(WebDi {
        ingest_web_url_use_case: Arc::new(IngestWebUrlUseCase::new(web_ingestion_service.clone())),
        get_url_preview_use_case: Arc::new(GetUrlPreviewUseCase::new(web_capture_service.clone())),
        web_ingestion_service,
        web_capture_service,
        article_extractor_service,
        web_archive,
    })
}

/// The web service with the library's PDF reader attached. Built here and not
/// with [`WebService::new`], which has no PDF reader and refuses every PDF.
pub fn build_web_service(data_dir: &Path) -> Result<WebService> {
    let service = WebService::new(data_dir)?;
    service.attach_pdf_extractor(Arc::new(LibraryPdf));
    Ok(service)
}

/// The frozen-copy feature: the capture engine behind its trait, the
/// snapshot directory, the one job runtime its captures run on, and the
/// window events the app attaches once it is running.
pub fn build_page_snapshots(
    database: Database,
    jobs: Arc<lattice_core::shared::runtime::jobs::JobRuntime>,
    events: Arc<crate::features::web::snapshots::AppEvents>,
    background: Arc<lattice_core::shared::runtime::background::BackgroundTasks>,
    sweep_gate: Arc<lattice_core::shared::fs::SweepGate>,
) -> Result<Arc<crate::features::web::snapshots::WebPageSnapshotService>> {
    use crate::features::web::snapshots::{store::SnapshotStore, WebPageSnapshotService};
    let capture = lattice_web::services::snapshot::build_page_capture()?;
    Ok(Arc::new(WebPageSnapshotService::new(
        database,
        SnapshotStore::default_root()?,
        capture,
        jobs,
        events,
        background,
        sweep_gate,
    )))
}

/// Chat pictures: rows, files under `~/.lattice/chat-images`, and fetches
/// through the one web service so they share its guard, client and pacer.
pub fn build_chat_images(
    database: Database,
    web_service: Arc<crate::features::web::services::web::WebService>,
    background: Arc<lattice_core::shared::runtime::background::BackgroundTasks>,
    sweep_gate: Arc<lattice_core::shared::fs::SweepGate>,
) -> Result<Arc<crate::features::web::images::ChatImageService>> {
    use crate::features::web::images::{store::ImageStore, ChatImageService};
    Ok(Arc::new(ChatImageService::new(
        database,
        ImageStore::default_root()?,
        web_service,
        background,
        sweep_gate,
    )))
}

/// Web's registrar surface on `Container`.
impl Container {
    pub fn ingest_web_url_use_case(&self) -> Arc<IngestWebUrlUseCase> {
        Arc::clone(self.indexing.ingest_web_url_use_case())
    }

    pub fn get_url_preview_use_case(&self) -> Arc<GetUrlPreviewUseCase> {
        Arc::clone(self.indexing.get_url_preview_use_case())
    }

    /// Get web archive service (from IndexingModule)
    pub fn web_archive(&self) -> Arc<dyn WebArchiveServiceTrait> {
        Arc::clone(self.indexing.web_archive())
    }

    pub fn article_extractor_service(&self) -> Arc<dyn ArticleExtractorServiceTrait> {
        Arc::clone(self.indexing.article_extractor_service())
    }

    /// The web service the model's tools use, so the reader reads a cited page
    /// through exactly the same path — and out of the same cache — as the turn
    /// that cited it.
    pub fn web_service(&self) -> Arc<crate::features::web::services::web::WebService> {
        Arc::clone(&self.services().web_service)
    }

    /// Routed, fused source finding (design 2026-10-18 §3.3): the service
    /// `search_web` delegates to, with the same finders, breakers and
    /// provider-page cache, for callers that state a need and a budget.
    pub fn source_finding(&self) -> Arc<dyn lattice_core::application::ports::SourceFinding> {
        self.services().web_service.source_finding()
    }

    /// Re-registers the finders from the saved sourcing settings and the
    /// keys in the keyring (Settings → Search & Indexing → Web Sources, design §3.14).
    pub async fn reload_source_finders(&self) {
        crate::features::web::sources::reload(
            &self.services().web_service,
            self.system.settings_repo().as_ref(),
            self.core.credentials().as_ref(),
        )
        .await;
    }

    /// The settings and the keyring the Settings → Search & Indexing → Web Sources commands save to.
    pub(crate) fn sourcing_stores(
        &self,
    ) -> (
        Arc<dyn lattice_core::application::ports::SettingsRepositoryPort>,
        Arc<dyn lattice_core::application::ports::CredentialsPort>,
    ) {
        (
            Arc::clone(self.system.settings_repo()),
            Arc::clone(self.core.credentials()),
        )
    }

    /// Frozen copies of cited pages: rows, files, capture jobs, the scheme.
    pub fn web_page_snapshots(
        &self,
    ) -> Arc<crate::features::web::snapshots::WebPageSnapshotService> {
        Arc::clone(&self.services().web_page_snapshots)
    }

    /// Frozen copies of pages saved as learning references, as the port the
    /// learning feature asks for them through.
    pub fn reference_snapshots(
        &self,
    ) -> Arc<dyn lattice_core::application::ports::ReferenceSnapshotPort> {
        Arc::clone(&self.services().web_page_snapshots)
            as Arc<dyn lattice_core::application::ports::ReferenceSnapshotPort>
    }

    /// Pictures in chat answers, as the port the conversation feature
    /// finds, attaches and releases them through.
    pub fn chat_images(&self) -> Arc<dyn lattice_core::application::ports::ChatImagesPort> {
        Arc::clone(&self.services().chat_images)
            as Arc<dyn lattice_core::application::ports::ChatImagesPort>
    }

    /// The same service as itself: the `lattice-image` scheme and the
    /// startup sweep need more than the port.
    pub fn chat_images_service(&self) -> Arc<crate::features::web::images::ChatImageService> {
        Arc::clone(&self.services().chat_images)
    }
}
