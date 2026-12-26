//! What the activity view reads: every part of the app that runs long work
//! or holds a shared resource, each through its own read, and the signals
//! that move when one of them changes with no event of its own.

use super::Container;
use crate::infrastructure::passage_index::EmbedTurns;
use lattice_core::application::ports::ActivitySource;
use std::sync::Arc;
use tokio::sync::watch;

impl Container {
    /// Every source of the activity view. Each is a read of state its
    /// feature already holds; building them costs a few handles.
    pub fn activity_sources(&self) -> Vec<Arc<dyn ActivitySource>> {
        let database = self.database().clone();
        let engines = self.engines();
        let services = self.services();
        let runtime = self.runtime();
        let mut sources: Vec<Arc<dyn ActivitySource>> = vec![
            Arc::new(crate::features::learning::activity::LearningActivity::new(
                database.clone(),
                Arc::clone(&runtime.jobs),
                services.course_indexes.clone(),
                crate::features::learning::outline_progress::OutlineRunRegistry::clone(
                    &runtime.outline_run_registry,
                ),
            )),
            Arc::new(
                lattice_chat::conversation::activity::ConversationActivity::new(
                    database,
                    Arc::clone(&runtime.jobs),
                ),
            ),
            Arc::new(crate::features::batch::activity::ImportActivity::new(
                Arc::clone(&runtime.jobs),
            )),
            Arc::clone(&services.web_page_snapshots) as Arc<dyn ActivitySource>,
            // Review passes, while one runs.
            Arc::clone(&services.git_review) as Arc<dyn ActivitySource>,
            Arc::new(lattice_llm::llm::activity::ModelActivity::new(Arc::clone(
                &engines.llm_instances,
            ))),
            Arc::new(
                crate::features::embedding::activity::EmbeddingActivity::new(
                    Arc::clone(&engines.embedding_runtime),
                    Arc::clone(&engines.embedding_servers),
                ),
            ),
            Arc::new(lattice_llm::download::activity::DownloadActivity::new(
                Arc::clone(self.ai.download_manager()),
            )),
            Arc::new(lattice_indexing::activity::LibraryActivity::new(
                Arc::clone(self.indexing.indexing_state()),
            )),
        ];
        if let Some(folders) = &services.folder_index {
            sources.push(Arc::new(
                crate::features::explorer::index::activity::FolderActivity::new(Arc::clone(
                    folders,
                )),
            ));
        }
        sources
    }

    /// The turn order the indexes embed in; `None` in test fixtures.
    pub fn index_turns(&self) -> Option<&Arc<EmbedTurns>> {
        self.services().index_turns.as_ref()
    }

    /// Signals that move when something the activity view shows changes
    /// without a job status or an event of its own: model requests joining
    /// or leaving a queue, models and the embedding model loading, outline
    /// runs, the index turn order.
    pub fn activity_changes(&self) -> Vec<watch::Receiver<u64>> {
        let engines = self.engines();
        let mut changes = vec![
            engines.llm_runtime.schedulers.changes(),
            engines.llm_instances.changes(),
            engines.embedding_runtime.changes(),
            engines.embedding_servers.changes(),
            self.runtime().outline_run_registry.changes(),
        ];
        if let Some(turns) = &self.services().index_turns {
            changes.push(turns.changes());
        }
        changes
    }
}
