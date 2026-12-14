//! Composition-root wiring for the unified `CompositeCorpusService`.
//!
//! This is the only place that names concrete corpus adapters (`library` and
//! `explorer`) together and binds them into `features::corpus`'s
//! `CompositeCorpusService` behind `lattice-core` ports.

use super::{CoreModule, FileOpsModule, SearchModule};
use crate::features::corpus::service::CompositeCorpusService;
use crate::features::explorer::corpus_adapter::ExplorerCorpusAdapter;
use crate::features::explorer::index::manager::FolderIndexManager;
use crate::features::file::corpus_adapter::LibraryCorpusAdapter;
use crate::infrastructure::file_system::FileSystemAdapter;
use lattice_core::application::ports::hybrid_search::HybridSearchTrait;
use lattice_core::application::ports::FileSystemPort;
use lattice_core::domain::ports::article_archive::ArticleArchive;
use std::sync::Arc;

/// Build an immutable `CompositeCorpusService` with `LibraryCorpusAdapter` and,
/// when `folder_index` is attached, `ExplorerCorpusAdapter`.
pub(crate) fn corpus_service(
    core: &CoreModule,
    file_ops: &FileOpsModule,
    search: &SearchModule,
    web_archive: Arc<dyn ArticleArchive>,
    folder_index: Option<Arc<FolderIndexManager>>,
) -> Arc<CompositeCorpusService> {
    let mut service = CompositeCorpusService::new();

    let hybrid_search: Arc<dyn HybridSearchTrait> =
        Arc::clone(search.hybrid_search_use_case()) as Arc<dyn HybridSearchTrait>;
    let library_adapter = Arc::new(LibraryCorpusAdapter::new(
        Arc::clone(file_ops.library()),
        Arc::clone(search.document_repo()),
        web_archive,
        Arc::clone(file_ops.read_file_content_use_case()),
        Arc::clone(file_ops.read_file_bytes_use_case()),
        Arc::clone(file_ops.show_in_folder_use_case()),
        Arc::clone(core.file_access_config()),
        hybrid_search,
    ));
    service.register_provider(library_adapter);

    if let Some(manager) = folder_index {
        let file_system: Arc<dyn FileSystemPort> = Arc::new(FileSystemAdapter::new());
        let explorer_adapter = Arc::new(ExplorerCorpusAdapter::new(
            core.database().clone(),
            manager,
            file_system,
        ));
        service.register_provider(explorer_adapter);
    }

    Arc::new(service)
}
