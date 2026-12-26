//! The file operations module: opening, reading and updating library files.

use super::CoreModule;
use crate::infrastructure::persistence::repositories::file_library::SqliteFileLibrary;
use crate::infrastructure::security::FileAccessConfig;
use lattice_core::shared::persistence::Database;
use std::sync::Arc;

// Application Use Cases - File Operations
use crate::features::file::use_cases::{
    GetFileMetadataUseCase, GetFilePathByIdUseCase, ListCitingConversationsUseCase,
    OpenFileByIdUseCase, OpenFileUseCase, ReadFileBytesUseCase, ReadFileContentUseCase,
    ShowInFolderUseCase, UpdateFileMetadataUseCase,
};

// Application Use Cases - Extraction
use crate::features::extraction::use_cases::{
    ExtractAndResolveLinksUseCase, ExtractDocumentTitleUseCase, ParseWikilinksUseCase,
    ResolveWikilinkUseCase,
};

// Application Ports
use lattice_core::application::ports::{
    DocumentRepository, DocumentRepositoryPort, FileStoragePort, FileSystemPort,
};

// Service Traits
use lattice_core::application::ports::TagServiceTrait;
use lattice_core::domain::ports::article_archive::ArticleArchive;

/// File operations module for opening files, metadata, wikilinks
///
/// **Fields**: ~10
/// - 9 use cases (file operations, extraction)
/// - File system adapter
/// - Document repository (read-only for paths)
#[derive(Clone)]
pub struct FileOpsModule {
    library: Arc<dyn lattice_core::application::ports::file_library::FileLibraryPort>,
    file: crate::features::file::di::FileDi,
    extraction: crate::features::extraction::di::ExtractionDi,
}

impl FileOpsModule {
    pub fn library(
        &self,
    ) -> &Arc<dyn lattice_core::application::ports::file_library::FileLibraryPort> {
        &self.library
    }
    /// Build FileOpsModule by composing the file + extraction feature builders.
    pub async fn new(
        database: Database,
        core: Arc<CoreModule>,
        extraction_workers: crate::features::indexing::engine::extraction::ExtractionWorkers,
        tag_service: Arc<dyn TagServiceTrait>,
        web_archive: Arc<dyn ArticleArchive>,
    ) -> lattice_core::shared::error::Result<Self> {
        use crate::features::indexing::content_extraction_adapter::ContentExtractionAdapter;
        use crate::features::indexing::engine::extraction::ContentExtractor;
        use crate::infrastructure::file_system::file_storage::SecureFileStorage;
        use crate::infrastructure::file_system::FileSystemAdapter;
        use crate::infrastructure::persistence::repositories::DocumentRepositoryImpl;

        let file_system = Arc::new(FileSystemAdapter::new()) as Arc<dyn FileSystemPort>;
        let file_storage = Arc::new(SecureFileStorage::new()) as Arc<dyn FileStoragePort>;
        let file_access_config = Arc::clone(core.file_access_config());
        // Settings and Learning Studio offer to show these files in the file
        // manager. A backup is the whole database, so they are not readable.
        // The folders may not exist yet, so the one that holds them is resolved.
        let data_dir = tokio::fs::canonicalize(core.data_dir())
            .await
            .unwrap_or_else(|_| core.data_dir().clone());
        let reveal_only = FileAccessConfig::new(vec![
            data_dir.join("backups"),
            data_dir.join("learning-packs"),
        ]);
        let vault_path = core
            .data_dir()
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| core.data_dir().clone());

        let document_repo =
            Arc::new(DocumentRepositoryImpl::new(database.clone())) as Arc<dyn DocumentRepository>;

        let library = Arc::new(SqliteFileLibrary::new(database.clone()));
        // Previews of PDFs and office files parse under the same worker bound
        // as indexing, which builds its extractor from the same workers.
        // ReadFileContentUseCase checks available-memory admission before calling it.
        let preview_extractor = Arc::new(
            ContentExtractionAdapter::new()
                .with_extractor(ContentExtractor::new().with_workers(extraction_workers)),
        );
        let file = crate::features::file::di::build(
            document_repo.clone(),
            file_system,
            file_storage,
            tag_service,
            file_access_config,
            reveal_only,
            vault_path,
            database,
            preview_extractor,
            web_archive,
        );
        let extraction = crate::features::extraction::di::build(
            document_repo as Arc<dyn DocumentRepositoryPort>,
        );

        Ok(Self {
            file,
            extraction,
            library,
        })
    }

    // File operation use case getters
    pub fn open_file_use_case(&self) -> &Arc<OpenFileUseCase> {
        &self.file.open_file_use_case
    }

    pub fn open_file_by_id_use_case(&self) -> &Arc<OpenFileByIdUseCase> {
        &self.file.open_file_by_id_use_case
    }

    pub fn get_file_path_by_id_use_case(&self) -> &Arc<GetFilePathByIdUseCase> {
        &self.file.get_file_path_by_id_use_case
    }

    pub fn show_in_folder_use_case(&self) -> &Arc<ShowInFolderUseCase> {
        &self.file.show_in_folder_use_case
    }

    pub fn get_file_metadata_use_case(&self) -> &Arc<GetFileMetadataUseCase> {
        &self.file.get_file_metadata_use_case
    }

    pub fn read_file_content_use_case(&self) -> &Arc<ReadFileContentUseCase> {
        &self.file.read_file_content_use_case
    }

    pub fn read_file_bytes_use_case(&self) -> &Arc<ReadFileBytesUseCase> {
        &self.file.read_file_bytes_use_case
    }

    pub fn update_file_metadata_use_case(&self) -> &Arc<UpdateFileMetadataUseCase> {
        &self.file.update_file_metadata_use_case
    }

    pub fn list_citing_conversations_use_case(&self) -> &Arc<ListCitingConversationsUseCase> {
        &self.file.list_citing_conversations_use_case
    }

    // Extraction use case getters
    pub fn parse_wikilinks_use_case(&self) -> &Arc<ParseWikilinksUseCase> {
        &self.extraction.parse_wikilinks_use_case
    }

    pub fn extract_document_title_use_case(&self) -> &Arc<ExtractDocumentTitleUseCase> {
        &self.extraction.extract_document_title_use_case
    }

    pub fn resolve_wikilink_use_case(&self) -> &Arc<ResolveWikilinkUseCase> {
        &self.extraction.resolve_wikilink_use_case
    }

    pub fn extract_and_resolve_links_use_case(&self) -> &Arc<ExtractAndResolveLinksUseCase> {
        &self.extraction.extract_and_resolve_links_use_case
    }
}
