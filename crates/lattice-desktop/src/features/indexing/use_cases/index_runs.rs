//! One run over a list of files at a time: its progress, Pause and Stop, and
//! whose turn it is.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use tokio::sync::{Mutex, MutexGuard};

use crate::features::indexing::dto::{
    ChunkingStrategyDto, IndexFileRequestDto, IndexFileResponseDto,
};
use crate::features::indexing::engine::IndexingState;
use crate::features::indexing::note_index_sink::FileIndexPipeline;
use lattice_core::shared::error::{AppError, Result};

/// The runs that import many files. They share one progress state and one pair
/// of Pause and Stop buttons, so they take turns.
pub struct IndexRuns {
    pipeline: Arc<dyn FileIndexPipeline>,
    state: Arc<IndexingState>,
    turn: Mutex<()>,
    /// Imports the user asked for that are waiting for their turn.
    imports_waiting: AtomicUsize,
}

impl IndexRuns {
    pub fn new(pipeline: Arc<dyn FileIndexPipeline>, state: Arc<IndexingState>) -> Self {
        Self {
            pipeline,
            state,
            turn: Mutex::new(()),
            imports_waiting: AtomicUsize::new(0),
        }
    }

    /// Begin an import the user asked for, once the run before it is done. A
    /// watched folder's run gives way after the file it is on.
    pub async fn begin_import(&self) -> IndexRun<'_> {
        let waiting = WaitingImport::new(&self.imports_waiting);
        // A paused run would keep this one waiting with nothing to show for it.
        self.state.resume();
        let turn = self.turn.lock().await;
        drop(waiting);
        self.state.reset();
        self.begin(turn)
    }

    /// Begin a run over a watched folder's files. The failures of the last
    /// import stay listed: the user may not have dealt with them yet.
    pub async fn begin_watched(&self) -> IndexRun<'_> {
        let turn = self.turn.lock().await;
        self.state.start_run();
        self.begin(turn)
    }

    fn begin<'a>(&'a self, turn: MutexGuard<'a, ()>) -> IndexRun<'a> {
        self.state.start_scanning();
        IndexRun {
            runs: self,
            _turn: turn,
        }
    }
}

/// Counts an import as waiting until dropped, so one abandoned by its caller
/// stops counting.
struct WaitingImport<'a>(&'a AtomicUsize);

impl<'a> WaitingImport<'a> {
    fn new(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}

impl Drop for WaitingImport<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A run in progress. Dropping it ends it and lets the next one begin.
pub struct IndexRun<'a> {
    runs: &'a IndexRuns,
    _turn: MutexGuard<'a, ()>,
}

impl IndexRun<'_> {
    pub fn set_total(&self, files: usize) {
        self.runs.state.set_total_files(files);
    }

    /// Waits while the user has the run paused; false once they stopped it.
    pub async fn may_continue(&self) -> bool {
        self.runs.state.wait_while_paused().await;
        !self.runs.state.is_cancelled()
    }

    /// Whether an import the user asked for is waiting for this run to end.
    pub fn import_waiting(&self) -> bool {
        self.runs.imports_waiting.load(Ordering::SeqCst) > 0
    }

    /// Index one file. A failure is counted and listed for the user, and
    /// leaves the run going.
    pub async fn index(
        &self,
        path: &Path,
        chunking_strategy: &ChunkingStrategyDto,
    ) -> Result<IndexFileResponseDto> {
        let state = &self.runs.state;
        let path_text = path.to_string_lossy().to_string();
        state.set_current_file(path_text.clone());
        // Whatever this attempt comes to replaces what the last one did.
        state.clear_failure(&path_text);
        let result = self
            .runs
            .pipeline
            .submit(IndexFileRequestDto {
                path: path_text,
                chunking_strategy: chunking_strategy.clone(),
                tags: None,
                metadata: None,
                space_id: None,
            })
            .await;
        match &result {
            Ok(_) => state.file_processed(),
            Err(error) => {
                // Keep the path and the reason, not just the count: the
                // failure list in the UI is built from these.
                state.record_failure(path, error.to_string());
                state.file_failed();
            }
        }
        result
    }

    /// End the run on an error that kept it from its files.
    pub fn fail(self, error: &AppError) {
        self.runs.state.error(error.to_string());
    }
}

impl Drop for IndexRun<'_> {
    fn drop(&mut self) {
        let state = &self.runs.state;
        // `complete()` reports 100%, which a run stopped partway must not.
        if state.is_cancelled() {
            state.cancel();
        } else if state.get_snapshot().is_active() {
            state.complete();
        }
    }
}
