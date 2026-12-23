//! What a watched folder imports, when, and when it holds back.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use parking_lot::Mutex as SyncMutex;

use super::follow::{open_folder, Look, WatchedFolder};
use super::*;
use crate::features::indexing::dto::{IndexFileRequestDto, IndexFileResponseDto};
use crate::features::indexing::engine::progress::IndexStatus;
use crate::features::indexing::engine::IndexingState;
use crate::features::indexing::folder_files::FolderFiles;
use crate::features::indexing::note_index_sink::FileIndexPipeline;
use crate::infrastructure::fs_watch::Change;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;

/// Records the names it is given; those with an error queued fail with it once.
#[derive(Default)]
struct Pipeline {
    submitted: SyncMutex<Vec<String>>,
    failing: SyncMutex<HashMap<String, AppError>>,
    pause_on_submit: SyncMutex<Option<Arc<IndexingState>>>,
}

#[async_trait]
impl FileIndexPipeline for Pipeline {
    async fn submit(&self, request: IndexFileRequestDto) -> Result<IndexFileResponseDto> {
        let name = name_of(Path::new(&request.path));
        self.submitted.lock().push(name.clone());
        if let Some(state) = self.pause_on_submit.lock().take() {
            state.pause();
        }
        if let Some(error) = self.failing.lock().remove(&name) {
            return Err(error);
        }
        Ok(IndexFileResponseDto {
            document_id: format!("doc-{name}"),
            chunks_created: 1,
            status: "indexed".into(),
            error: None,
            file_path: request.path,
        })
    }
}

fn name_of(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

#[derive(Default)]
struct Model {
    missing: AtomicBool,
}

#[async_trait]
impl EmbeddingReadiness for Model {
    async fn ensure_ready(&self) -> Result<()> {
        if self.missing.load(Ordering::SeqCst) {
            return Err(AppError::ServiceNotAvailable("no model".into()));
        }
        Ok(())
    }
}

struct Settings(SyncMutex<SettingsDto>);

#[async_trait]
impl SettingsReaderPort for Settings {
    async fn current_settings(&self) -> Result<SettingsDto> {
        Ok(self.0.lock().clone())
    }
}

/// A folder on disk and what follows it, driven one look at a time.
struct Fixture {
    dir: tempfile::TempDir,
    pipeline: Arc<Pipeline>,
    model: Arc<Model>,
    state: Arc<IndexingState>,
    runs: Arc<IndexRuns>,
    files: WatchedFileRepository,
}

impl Fixture {
    async fn new() -> Self {
        let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
            .await
            .unwrap();
        let pipeline = Arc::new(Pipeline::default());
        let state = Arc::new(IndexingState::new());
        let runs = Arc::new(IndexRuns::new(
            Arc::clone(&pipeline) as Arc<dyn FileIndexPipeline>,
            Arc::clone(&state),
        ));
        Self {
            dir: tempfile::tempdir().unwrap(),
            pipeline,
            model: Arc::default(),
            state,
            runs,
            files: WatchedFileRepository::new(Database::new(pool)),
        }
    }

    fn settings(&self) -> SettingsDto {
        let mut settings = SettingsDto::default();
        settings.vault.enabled = false;
        settings.indexing.auto_index_new_files = true;
        settings.indexing.indexed_paths = vec![self.dir.path().to_string_lossy().into_owned()];
        settings
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.dir.path().join(name), text).unwrap();
    }

    fn folder(&self) -> (WatchedFolder, Arc<FolderFiles>) {
        let plan = WatchPlan::from_settings(self.settings(), &[]);
        let folder = open_folder(self.dir.path(), &plan).unwrap();
        let watched = WatchedFolder {
            root: self.dir.path().to_path_buf(),
            plan,
            runs: Arc::clone(&self.runs),
            files: self.files.clone(),
            embedding: Arc::clone(&self.model) as Arc<dyn EmbeddingReadiness>,
            cancel: CancellationToken::new(),
        };
        (watched, Arc::new(folder))
    }

    /// Look at the whole folder, as a start does, and say what was submitted.
    async fn look(&self) -> (Look, Vec<String>) {
        let (watched, folder) = self.folder();
        let look = watched.look(&folder, Change::Rescan).await.unwrap();
        (look, self.take_submitted())
    }

    fn take_submitted(&self) -> Vec<String> {
        let mut names = std::mem::take(&mut *self.pipeline.submitted.lock());
        names.sort();
        names
    }

    fn fail_once(&self, name: &str, error: AppError) {
        self.pipeline.failing.lock().insert(name.into(), error);
    }
}

#[tokio::test]
async fn a_file_is_imported_once_even_after_a_restart_or_an_edit() {
    let fixture = Fixture::new().await;
    fixture.write("a.md", "one");
    fixture.write("photo.png", "not a document");
    assert_eq!(fixture.look().await, (Look::Done, vec!["a.md".into()]));

    fixture.write("a.md", "one, edited");
    fixture.write("b.md", "two");
    assert_eq!(fixture.look().await, (Look::Done, vec!["b.md".into()]));
    assert_eq!(fixture.look().await, (Look::Done, Vec::new()));
}

#[tokio::test]
async fn a_change_is_looked_at_without_the_rest_of_the_folder() {
    let fixture = Fixture::new().await;
    fixture.write("a.md", "one");
    fixture.write("b.md", "two");
    let (watched, folder) = fixture.folder();

    let changed = folder.root().join("b.md");
    let change = Change::Paths(vec![changed.clone(), changed]);
    watched.look(&folder, change).await.unwrap();

    assert_eq!(fixture.take_submitted(), ["b.md"]);
}

#[tokio::test]
async fn a_folder_that_goes_away_ends_its_watch() {
    let fixture = Fixture::new().await;
    let (watched, folder) = fixture.folder();
    std::fs::remove_dir(folder.root()).unwrap();

    let change = Change::Paths(vec![folder.root().to_path_buf()]);

    assert!(watched.look(&folder, change).await.is_err());
}

#[tokio::test]
async fn a_bad_file_waits_for_a_change_and_any_other_failure_is_tried_again() {
    let fixture = Fixture::new().await;
    fixture.write("empty.md", " ");
    fixture.write("large.md", "text");
    fixture.fail_once("empty.md", AppError::InvalidInput("no text".into()));
    fixture.fail_once("large.md", AppError::InsufficientMemory("busy".into()));

    assert_eq!(fixture.look().await.1, ["empty.md", "large.md"]);
    assert_eq!(fixture.state.failures().len(), 2);
    assert_eq!(fixture.state.get_snapshot().failed, 2);
    assert_eq!(fixture.look().await.1, ["large.md"]);
    // Only the failure that has since been put right is gone from the list, and
    // the progress snapshot keeps the remaining failure count visible.
    assert_eq!(fixture.state.failures().len(), 1);
    assert_eq!(fixture.state.get_snapshot().failed, 1);

    // Another healthy file arriving in a later watched pass must not zero out
    // the snapshot's failure count while the prior failure is still listed.
    fixture.write("good.md", "healthy");
    assert_eq!(fixture.look().await.1, ["good.md"]);
    assert_eq!(fixture.state.failures().len(), 1);
    assert_eq!(fixture.state.get_snapshot().failed, 1);

    fixture.write("empty.md", "words at last");
    assert_eq!(fixture.look().await.1, ["empty.md"]);
    assert!(fixture.state.failures().is_empty());
    assert_eq!(fixture.state.get_snapshot().failed, 0);
}

#[tokio::test]
async fn default_settings_import_all_supported_document_and_audio_types() {
    let fixture = Fixture::new().await;
    fixture.write("note.md", "markdown");
    fixture.write("page.html", "<p>hello</p>");
    fixture.write("deck.pptx", "slides");
    fixture.write("code.rs", "fn main() {}");
    fixture.write("voice.mp3", "audio");
    fixture.write("photo.png", "ignored image");

    let (look, submitted) = fixture.look().await;
    assert_eq!(look, Look::Done);
    assert_eq!(
        submitted,
        vec!["code.rs", "deck.pptx", "note.md", "page.html", "voice.mp3"]
    );
}

#[tokio::test]
async fn cancelling_a_paused_watched_run_leaves_it_cancelled_and_unpaused() {
    let fixture = Fixture::new().await;
    fixture.write("a.md", "one");
    fixture.write("b.md", "two");
    *fixture.pipeline.pause_on_submit.lock() = Some(Arc::clone(&fixture.state));
    let (mut watched, folder) = fixture.folder();
    let cancel = CancellationToken::new();
    watched.cancel = cancel.clone();

    let task = tokio::spawn(async move { watched.look(&folder, Change::Rescan).await });
    while !fixture.state.is_paused() {
        tokio::task::yield_now().await;
    }

    cancel.cancel();
    assert_eq!(task.await.unwrap().unwrap(), Look::Done);
    assert_eq!(fixture.state.get_snapshot().status, IndexStatus::Cancelled);
    assert!(!fixture.state.is_paused());
    assert_eq!(fixture.take_submitted().len(), 1);
}

#[test]
fn duplicate_and_nested_watched_folders_are_deduplicated() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let sub = root.join("sub");
    std::fs::create_dir(&sub).unwrap();
    let mut settings = SettingsDto::default();
    settings.indexing.auto_index_new_files = true;
    settings.indexing.indexed_paths = vec![
        sub.to_string_lossy().into_owned(),
        format!("{}/", root.display()),
        root.to_string_lossy().into_owned(),
    ];

    let plan = WatchPlan::from_settings(settings, &[]);
    assert_eq!(plan.folders.len(), 1);
    assert_eq!(plan.folders[0], super::follow::resolved_or_ancestor(root));
}

#[cfg(unix)]
#[tokio::test]
async fn not_yet_created_left_out_folder_is_excluded_under_a_symlink() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new().await;
    let real_vault = fixture.dir.path().join("real-vault");
    std::fs::create_dir(&real_vault).unwrap();
    let link_vault = fixture.dir.path().join("link-vault");
    symlink(&real_vault, &link_vault).unwrap();

    // `notes` does not exist yet when the watcher opens the folder.
    let mut settings = fixture.settings();
    settings.vault.enabled = true;
    settings.vault.vault_path = link_vault.to_string_lossy().into_owned();
    let plan = WatchPlan::from_settings(settings, &[]);
    let folder = open_folder(&link_vault, &plan).unwrap();

    std::fs::create_dir(real_vault.join("notes")).unwrap();
    std::fs::write(real_vault.join("notes/mirrored.md"), "a note").unwrap();
    std::fs::write(real_vault.join("mine.md"), "a file").unwrap();

    let found = folder.all().unwrap();
    assert_eq!(
        found.iter().map(|path| name_of(path)).collect::<Vec<_>>(),
        ["mine.md"]
    );
}

#[tokio::test]
async fn files_wait_for_an_embedding_model() {
    let fixture = Fixture::new().await;
    fixture.model.missing.store(true, Ordering::SeqCst);
    assert_eq!(fixture.look().await, (Look::Done, Vec::new()));

    fixture.write("a.md", "one");
    assert_eq!(fixture.look().await, (Look::NoModel, Vec::new()));
    assert_eq!(fixture.state.get_snapshot().status, IndexStatus::Idle);

    fixture.model.missing.store(false, Ordering::SeqCst);
    assert_eq!(fixture.look().await.1, ["a.md"]);
}

#[tokio::test]
async fn a_watched_run_ends_for_an_import_the_user_asked_for() {
    let fixture = Fixture::new().await;
    let watched = fixture.runs.begin_watched().await;
    assert!(!watched.import_waiting());

    let runs = Arc::clone(&fixture.runs);
    let import = tokio::spawn(async move {
        let run = runs.begin_import().await;
        run.import_waiting()
    });
    while !watched.import_waiting() {
        tokio::task::yield_now().await;
    }
    assert!(!import.is_finished());
    drop(watched);

    assert!(!import.await.unwrap(), "an import does not wait on itself");
}

#[tokio::test]
async fn stopping_a_run_leaves_its_files_for_the_next_look() {
    let fixture = Fixture::new().await;
    let run = fixture.runs.begin_watched().await;
    fixture.state.cancel();
    assert!(!run.may_continue().await);
    drop(run);
    assert_eq!(fixture.state.get_snapshot().status, IndexStatus::Cancelled);

    fixture.write("a.md", "one");
    assert_eq!(fixture.look().await.1, ["a.md"]);
    assert_eq!(fixture.state.get_snapshot().status, IndexStatus::Complete);
}

#[tokio::test]
async fn lattices_own_folders_are_not_imported_from() {
    let fixture = Fixture::new().await;
    let library = fixture.dir.path().join("library");
    std::fs::create_dir(&library).unwrap();
    let mut settings = fixture.settings();
    settings.vault.enabled = true;
    settings.vault.vault_path = fixture.dir.path().to_string_lossy().into_owned();
    let plan = WatchPlan::from_settings(settings, std::slice::from_ref(&library));

    assert!(open_folder(&library, &plan).is_err());

    std::fs::create_dir(fixture.dir.path().join("notes")).unwrap();
    fixture.write("notes/mirrored.md", "a note");
    fixture.write("library/blob.md", "a blob");
    fixture.write("mine.md", "a file");
    let found = open_folder(fixture.dir.path(), &plan)
        .unwrap()
        .all()
        .unwrap();
    assert_eq!(
        found.iter().map(|path| name_of(path)).collect::<Vec<_>>(),
        ["mine.md"]
    );
}

#[tokio::test]
async fn auto_index_starts_and_stops_the_watching() {
    let fixture = Fixture::new().await;
    let settings = Arc::new(Settings(SyncMutex::new(fixture.settings())));
    let background = Arc::new(BackgroundTasks::default());
    let watched = Arc::new(WatchedFolders::new(
        Arc::clone(&settings) as Arc<dyn SettingsReaderPort>,
        Arc::clone(&fixture.runs),
        fixture.files.clone(),
        Arc::clone(&background),
        Vec::new(),
    ));
    let submitted = |name: &'static str| {
        let pipeline = Arc::clone(&fixture.pipeline);
        async move {
            while !pipeline.submitted.lock().iter().any(|seen| seen == name) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    };
    let wait = Duration::from_secs(60);

    fixture.write("before.md", "already here");
    watched.start(Arc::clone(&fixture.model) as Arc<dyn EmbeddingReadiness>);
    tokio::time::timeout(wait, submitted("before.md"))
        .await
        .unwrap();
    fixture.write("after.md", "added while watching");
    tokio::time::timeout(wait, submitted("after.md"))
        .await
        .unwrap();

    let following = |now: &Option<Watching>| now.as_ref().unwrap().cancel.clone();
    let before = following(&*watched.watching.lock().await);
    watched.reconfigure().await;
    assert!(
        !before.is_cancelled(),
        "nothing changed, so nothing restarts"
    );

    settings.0.lock().indexing.auto_index_new_files = false;
    watched.reconfigure().await;
    assert!(before.is_cancelled());
    let now = watched.watching.lock().await;
    assert!(now.as_ref().unwrap().plan.folders.is_empty());
}
