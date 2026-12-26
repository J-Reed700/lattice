//! Application layer ports (interfaces).
//!
//! This module defines the port interfaces that infrastructure implementations
//! must satisfy. Ports follow the Hexagonal Architecture pattern, allowing
//! the application core to remain independent of infrastructure details.

pub mod active_models;
pub mod activity;
pub mod backup_port;
pub mod backup_scheduler_port;
pub mod chat_images;
pub mod chunk_repository_port;
pub mod claim_review;
pub mod content_addressed_storage_port;
pub mod content_extraction_port;
pub mod conversation_context;
pub mod conversation_copies;
pub mod conversation_history_port;
pub mod conversation_memory;
pub mod conversation_names;
pub mod conversation_repository;
pub mod corpus;
pub mod corpus_listeners;
pub mod credentials_port;
pub mod database_stats_port;
pub mod document_repository_port;
pub mod document_scope;
pub mod download_manager;
pub mod embedding_index_binding;
pub mod embedding_port;
pub mod embedding_readiness;
pub mod embedding_repository_port;
pub mod embedding_unavailable;
pub mod favorites_port;
pub mod file_library;
pub mod file_storage_port;
pub mod file_system_port;
pub mod forge;
pub mod git_repository;
pub mod hub_spoke_trigger_port;
pub mod hybrid_search;
pub mod ingested_document_store;
pub mod library_passages;
pub mod llm_port;
pub mod loaded_chat_model;
pub mod loaded_embedding_model;
pub mod mention_repository_port;
pub mod metrics_port;
#[cfg(any(test, feature = "test-support"))]
pub mod mock_web_service;
pub mod model_catalog;
pub mod model_file_inspector;
pub mod model_storage;
pub mod note_index_sink;
pub mod ocr_port;
pub mod query_interpreter;
pub mod recent_documents_port;
pub mod reference_snapshots;
pub mod repository_port;
pub mod review_document;
pub mod search_engines;
pub mod settings_port;
pub mod settings_reader;
pub mod settings_side_effects_port;
pub mod source_finder;
pub mod source_finding;
pub mod source_trust;
pub mod summary_search;
pub mod system_info;
pub mod tag_service;
pub mod text_diff;
pub mod text_search_port;
pub mod transcription_port;
pub mod turn_source;
pub mod update_checker_port;
pub mod vector_search_port;
pub mod web_service;
pub mod workspace_notes;

pub use activity::{
    ActivityItem, ActivityProgress, ActivityResource, ActivitySource, ActivityState, ActivityTarget,
};
pub use backup_port::{BackupInfoData, BackupPort};
pub use backup_scheduler_port::BackupSchedulerPort;
pub use chat_images::{ChatImagesPort, CopiedMessage, ImageTurnScope};
pub use chunk_repository_port::ChunkRepositoryPort;
pub use claim_review::ClaimReviewStore;
pub use content_addressed_storage_port::{
    is_blob_hash, BlobLease, BlobLeases, BlobReferenceCheck, BlobRemoval,
    ContentAddressedStoragePort, ImportedBlob, RetainReason,
};
pub use content_extraction_port::{ContentExtractionPort, ExtractedContentData};
pub use conversation_copies::ConversationCopies;
pub use conversation_history_port::ConversationHistoryPort;
pub use conversation_memory::{
    CommittedMemorySnapshot, ConversationMemoryPort, ConversationMemoryReadPort,
    MemoryCommitCandidate, MemoryCommitError, MemoryCommitPreconditions, RecallCandidate,
    RecallCandidates, ResolvedSpan, SourcePage, SourceReadLimits, SourceSpanRef, SummaryUpdate,
};
pub use corpus::{CorpusActionPort, CorpusBrowserPort, CorpusCatalogPort, CorpusSearchPort};
pub use corpus_listeners::{DocumentIndexObserver, SearchResultCachePort};
pub use credentials_port::CredentialsPort;
pub use database_stats_port::DatabaseStatsPort;
pub use document_repository_port::{
    DocumentMetadataMutationPort, DocumentMetadataRepository, DocumentRepositoryPort,
};
pub use embedding_index_binding::EmbeddingIndexBinding;
pub use embedding_port::EmbeddingPort;
pub use embedding_readiness::{require_loaded_ready, require_ready};
pub use embedding_repository_port::EmbeddingRepositoryPort;
pub use embedding_unavailable::{EmbeddingUnavailable, UnavailableEmbedding};
pub use favorites_port::FavoritesRepositoryPort;
pub use file_storage_port::{FileMetadata, FileStoragePort};
pub use file_system_port::FileSystemPort;
pub use hub_spoke_trigger_port::{
    HubSpokeTriggerPort, MemoryRevisionForwardKind, NoopHubSpokeTrigger,
};
pub use ingested_document_store::IngestedDocumentStorePort;
pub use library_passages::{
    LibraryChunk, LibraryDocumentText, LibraryPassageHit, LibraryPassagesPort,
};
pub use llm_port::{
    BackendTelemetry, CacheLease, CompletionPort, LLMPort, ModelCapabilities, PromptCacheControl,
    TokenCounting, ToolDefinition,
};
pub use loaded_chat_model::LoadedChatModelPort;
pub use loaded_embedding_model::LoadedEmbeddingModelPort;
pub use mention_repository_port::{MentionData, MentionRepositoryPort, MentionWithContextData};
pub use metrics_port::{MetricsPort, MetricsSnapshotData};
#[cfg(any(test, feature = "test-support"))]
pub use mock_web_service::MockWebService;
#[cfg(any(test, feature = "test-support"))]
pub use model_catalog::MockModelCatalogPort;
pub use model_catalog::{ExternalModelMetadata, ModelCatalogPort};
pub use model_file_inspector::ModelFileInspector;
pub use model_storage::{DownloadedModel, ModelStoragePort};
pub use note_index_sink::NoteIndexSink;
pub use ocr_port::{NoopOcr, OcrError, OcrPort};
pub use recent_documents_port::RecentDocumentsRepositoryPort;
pub use reference_snapshots::{ReferenceSnapshot, ReferenceSnapshotPort};
pub use repository_port::RepositoryPort;
pub use review_document::{ReviewDocumentContent, ReviewDocumentPort};
pub use search_engines::{BM25SearchTrait, SearchServiceTrait};
pub use settings_port::merge_json_update;
#[cfg(any(test, feature = "test-support"))]
pub use settings_port::MockSettingsRepository;
pub use settings_port::SettingsRepositoryPort;
pub use settings_reader::SettingsReaderPort;
pub use settings_side_effects_port::{NoopSettingsSideEffects, SettingsSideEffectsPort};
pub use source_finder::{Budget, SourceFinder};
pub use source_finding::SourceFinding;
pub use source_trust::{SourceTrustStore, StoredJudgement};
pub use system_info::{
    AcceleratorProbe, ComputeType, GpuInfo, NoAcceleratorProbe, SystemInfo, SystemInfoPort,
};
pub use tag_service::{DocumentLockGuard, TagServiceTrait};
pub use text_search_port::TextSearchPort;
pub use transcription_port::{
    ActiveTranscriptionModel, Transcript, TranscriptSegment, TranscriptionPort,
};
pub use update_checker_port::{UpdateCheckerPort, UpdateInfoData};
pub use vector_search_port::VectorSearchPort;
pub use web_service::WebServiceTrait;
pub use workspace_notes::WorkspaceNotesPort;

// Unified trait for document repository (combines generic + specific)
use crate::domain::entities::Document;

/// Unified document repository trait combining generic and specific interfaces.
///
/// This trait combines `RepositoryPort<Document>` (generic CRUD) with
/// `DocumentRepositoryPort` (document-specific operations) to enable
/// trait object usage without E0225 errors.
///
/// This is a marker trait - implementers must satisfy both parent traits.
pub trait DocumentRepository: RepositoryPort<Document> + DocumentRepositoryPort {
    // This is a marker trait - no additional methods needed.
    // Implementers must satisfy both parent traits.
}
