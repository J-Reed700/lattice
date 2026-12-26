//! Re-imports external `.md` edits into SQLite and dynamically reconfigures
//! when vault settings change.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use notify::{RecursiveMode, Watcher};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use lattice_core::application::contracts::notes::VaultNoteUpsert;
use lattice_core::application::ports::{SettingsReaderPort, WorkspaceNotesPort};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::background::BackgroundTasks;

mod rescan;

pub use rescan::{rescan_vault, RescanSummary};

const SUPPRESSION_TTL: Duration = Duration::from_secs(5);
const DEBOUNCE_WINDOW: Duration = Duration::from_millis(800);

pub type AppHandleCell = Arc<std::sync::RwLock<Option<tauri::AppHandle>>>;

/// Serialises full vault rescans. The watcher's overflow rescan and the focus
/// rescan share one, so two passes never mark and sweep the same notes at once.
#[derive(Clone, Default)]
pub struct RescanLock(Arc<Mutex<()>>);

/// Keyed by filename, not `PathBuf`: OS-level path normalization differs
/// between writer and watcher (Windows `\\?\` prefixes, macOS case-folding,
/// symlink resolution). All notes live flat in `<vault>/notes/`, so
/// filename uniqueness is sufficient.
#[derive(Clone, Default)]
pub struct WriteSuppressionRegistry {
    inner: Arc<Mutex<HashMap<String, Instant>>>,
}

impl WriteSuppressionRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn mark_written(&self, path: PathBuf) {
        let Some(name) = filename_key(&path) else {
            return;
        };
        let mut guard = self.inner.lock().await;
        let now = Instant::now();
        // Prune on write so the read path stays O(1).
        guard.retain(|_, ts| now.duration_since(*ts) < SUPPRESSION_TTL);
        guard.insert(name, now);
    }

    pub async fn was_just_written(&self, path: &Path) -> bool {
        let Some(name) = filename_key(path) else {
            return false;
        };
        let guard = self.inner.lock().await;
        match guard.get(&name) {
            Some(ts) => ts.elapsed() < SUPPRESSION_TTL,
            None => false,
        }
    }
}

fn filename_key(path: &Path) -> Option<String> {
    path.file_name().map(|n| n.to_string_lossy().to_string())
}

#[derive(Clone)]
pub struct VaultWatcherHandle {
    inner: Arc<VaultWatcherInner>,
}

struct ActiveWatcher {
    cancel: CancellationToken,
    handle: Option<tokio::task::JoinHandle<()>>,
}

struct VaultWatcherInner {
    settings_uc: Arc<dyn SettingsReaderPort>,
    database: Database,
    suppression: WriteSuppressionRegistry,
    background: Arc<BackgroundTasks>,
    rescan_lock: RescanLock,
    vault_writer: super::writeback::VaultWriterHandle,
    app_handle: AppHandleCell,
    active: Mutex<Option<ActiveWatcher>>,
}

impl VaultWatcherHandle {
    pub fn new(
        settings_uc: Arc<impl SettingsReaderPort + 'static>,
        database: Database,
        suppression: WriteSuppressionRegistry,
        background: Arc<BackgroundTasks>,
        rescan_lock: RescanLock,
        vault_writer: super::writeback::VaultWriterHandle,
    ) -> Self {
        Self {
            inner: Arc::new(VaultWatcherInner {
                settings_uc: settings_uc as Arc<dyn SettingsReaderPort>,
                database,
                suppression,
                background,
                rescan_lock,
                vault_writer,
                app_handle: Arc::new(std::sync::RwLock::new(None)),
                active: Mutex::new(None),
            }),
        }
    }

    pub fn set_app_handle(&self, handle: tauri::AppHandle) {
        match self.inner.app_handle.write() {
            Ok(mut guard) => *guard = Some(handle),
            Err(poisoned) => *poisoned.into_inner() = Some(handle),
        }
    }

    /// Spawn a background reconfigure from synchronous setup hooks such as
    /// `Container::with_app_handle`.
    pub fn trigger_reconfigure(&self) {
        let handle = self.clone();
        self.inner.background.spawn(async move {
            handle.reconfigure().await;
        });
    }

    /// Cancel any active watcher loop, re-read settings, and start watching
    /// the configured vault root if `enabled && watch_external_changes`.
    /// Returns without waiting for the OS watch walk to finish so settings
    /// saves stay responsive on large vaults.
    pub async fn reconfigure(&self) {
        self.reconfigure_inner(false).await;
    }

    /// Like [`Self::reconfigure`], but waits until the OS watch handle is
    /// registered (used by integration tests to avoid timing sleeps).
    pub async fn reconfigure_and_wait(&self) {
        self.reconfigure_inner(true).await;
    }

    async fn reconfigure_inner(&self, wait_for_ready: bool) {
        let mut guard = self.inner.active.lock().await;
        if let Some(prev) = guard.take() {
            prev.cancel.cancel();
            if let Some(handle) = prev.handle {
                let _ = handle.await;
            }
            tracing::info!("vault watcher: stopped previous watcher for reconfigure");
        }

        let settings = match self.inner.settings_uc.current_settings().await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(error = %e, "vault watcher: settings read failed — stopped");
                return;
            }
        };
        if !settings.vault.enabled || !settings.vault.watch_external_changes {
            tracing::info!("vault watcher: disabled in settings — stopped");
            return;
        }
        let configured_root =
            match lattice_core::shared::fs::roots::resolve_vault_root(&settings.vault.vault_path) {
                Some(p) => p,
                None => {
                    tracing::warn!("vault watcher: vault root could not be resolved — stopped");
                    return;
                }
            };

        if let Err(e) = tokio::fs::create_dir_all(&configured_root).await {
            tracing::warn!(
                vault_root = %configured_root.display(),
                error = %e,
                "vault watcher: vault folder doesn't exist and couldn't be created"
            );
            super::events::emit_watcher_error(
                &self.inner.app_handle,
                &format!(
                    "Vault folder '{}' could not be created: {}",
                    configured_root.display(),
                    e
                ),
            );
            return;
        }

        // notify doesn't follow symlinks; canonicalize so a vault
        // pointed at e.g. `~/Dropbox/Lattice` watches the target.
        let vault_root = match tokio::fs::canonicalize(&configured_root).await {
            Ok(canonical) => canonical,
            Err(e) => {
                tracing::warn!(
                    configured_root = %configured_root.display(),
                    error = %e,
                    "vault watcher: failed to canonicalize vault root — using configured path verbatim"
                );
                configured_root
            }
        };

        let cancel = self.inner.background.token().child_token();

        let database = self.inner.database.clone();
        let app_handle = Arc::clone(&self.inner.app_handle);
        let suppression = self.inner.suppression.clone();
        let background = Arc::clone(&self.inner.background);
        let rescan_lock = self.inner.rescan_lock.clone();
        let vault_writer = self.inner.vault_writer.clone();

        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<()>();

        let task_cancel = cancel.clone();
        let handle = self.inner.background.spawn(async move {
            run_watcher(
                vault_root,
                database,
                app_handle,
                suppression,
                background,
                rescan_lock,
                vault_writer,
                task_cancel,
                ready_tx,
            )
            .await;
        });
        *guard = Some(ActiveWatcher { cancel, handle });

        drop(guard);
        if wait_for_ready {
            let _ = ready_rx.await;
        }
    }

    #[cfg(test)]
    async fn is_active(&self) -> bool {
        let guard = self.inner.active.lock().await;
        guard
            .as_ref()
            .is_some_and(|watcher| !watcher.cancel.is_cancelled())
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_watcher(
    vault_root: PathBuf,
    database: Database,
    app_handle: AppHandleCell,
    suppression: WriteSuppressionRegistry,
    background: Arc<BackgroundTasks>,
    rescan_lock: RescanLock,
    vault_writer: super::writeback::VaultWriterHandle,
    cancel: CancellationToken,
    ready: tokio::sync::oneshot::Sender<()>,
) {
    // Queue paths, never arbitrarily large callback batches. Overflow is a
    // request to reconcile the directory; it cannot silently lose an edit.
    const PATH_CAPACITY: usize = 256;
    let (tx, mut rx) = tokio::sync::mpsc::channel::<PathBuf>(PATH_CAPACITY);
    let overflow = Arc::new(AtomicBool::new(false));
    let wake = Arc::new(tokio::sync::Notify::new());
    let callback_overflow = overflow.clone();
    let callback_wake = wake.clone();
    let watch_root = vault_root.clone();
    let _debouncer = match tokio::task::spawn_blocking(move || {
        let mut watcher =
            notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
                match result {
                    Ok(event) => {
                        for path in event.paths {
                            if path.extension().and_then(|s| s.to_str()) != Some("md")
                                || is_set_aside_conflict_file(&path)
                            {
                                continue;
                            }
                            if tx.try_send(path).is_err() {
                                callback_overflow.store(true, Ordering::Release);
                            }
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "Vault watcher requires reconciliation");
                        callback_overflow.store(true, Ordering::Release);
                    }
                }
                callback_wake.notify_one();
            })
            .map_err(|error| format!("Vault watcher failed to start: {error}"))?;

        watcher
            .watch(&watch_root, RecursiveMode::Recursive)
            .map_err(|e| {
                tracing::warn!(
                    vault_root = %watch_root.display(),
                    error = %e,
                    "vault watcher: failed to watch vault root"
                );
                format!(
                    "Vault watcher couldn't watch '{}': {}",
                    watch_root.display(),
                    e
                )
            })?;

        Ok::<_, String>(watcher)
    })
    .await
    {
        Ok(Ok(watcher)) => watcher,
        Ok(Err(message)) => {
            super::events::emit_watcher_error(&app_handle, &message);
            return;
        }
        Err(error) => {
            super::events::emit_watcher_error(
                &app_handle,
                &format!("Vault watcher setup task failed: {error}"),
            );
            return;
        }
    };

    if cancel.is_cancelled() {
        tracing::info!("Vault watcher cancelled during startup");
        return;
    }

    let _ = ready.send(());

    tracing::info!(
        vault_root = %vault_root.display(),
        debounce_ms = DEBOUNCE_WINDOW.as_millis() as u64,
        "vault watcher started"
    );

    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            _ = wake.notified() => {}
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            _ = tokio::time::sleep(DEBOUNCE_WINDOW) => {}
        }
        let mut paths = std::collections::HashSet::with_capacity(PATH_CAPACITY);
        for _ in 0..PATH_CAPACITY {
            match rx.try_recv() {
                Ok(path) => {
                    paths.insert(path);
                }
                Err(_) => break,
            }
        }
        // A single worker serializes updates/deletes to the same note. There
        // are no detached path tasks and the pending set has a hard bound.
        if overflow.swap(false, Ordering::AcqRel) {
            if let Err(error) = rescan_vault(
                database.clone(),
                vault_root.clone(),
                suppression.clone(),
                &rescan_lock,
                app_handle.clone(),
                Arc::clone(&background),
                Some(&vault_writer),
            )
            .await
            {
                super::events::emit_watcher_error(&app_handle, &error.to_string());
            }
        }
        for path in paths {
            if cancel.is_cancelled() {
                break;
            }
            if !suppression.was_just_written(&path).await {
                import_one(&path, &database, &app_handle, Some(&vault_writer)).await;
            }
        }
    }
    tracing::info!("Vault watcher stopped");
}

async fn read_note_with_sha256(path: &Path) -> std::io::Result<(String, String)> {
    // repository-barrier-allow: watcher reads a local markdown note in the user's watched vault.
    let bytes = tokio::fs::read(path).await?;
    let sha256 = lattice_core::shared::hash::sha256_hex(&bytes);
    let contents = String::from_utf8(bytes)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok((contents, sha256))
}

#[cfg(test)]
async fn read_note(path: &Path) -> std::io::Result<String> {
    read_note_with_sha256(path)
        .await
        .map(|(contents, _)| contents)
}

pub(crate) fn is_set_aside_conflict_file(path: &Path) -> bool {
    if path.extension().and_then(|s| s.to_str()) != Some("md") {
        return false;
    }
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let Some((_, suffix)) = stem.rsplit_once(".replaced-") else {
        return false;
    };
    let mut parts = suffix.split('-');
    let Some(date) = parts.next() else {
        return false;
    };
    let Some(time) = parts.next() else {
        return false;
    };
    if date.len() != 8 || !date.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if time.len() != 6 || !time.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(n) => !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && parts.next().is_none(),
    }
}

pub(super) enum ImportOutcome {
    Imported(String),
    UnchangedOrSkipped(String),
    Ignored,
}

/// Pub(crate) so focus-rescan reuses the same parse/UPSERT/emit path.
///
/// Returns the id of the note it imported, which is the front-matter id and
/// not necessarily the file stem: a note renamed in Finder keeps its id.
pub(crate) async fn import_one(
    path: &Path,
    database: &Database,
    app_handle: &AppHandleCell,
    vault_writer: Option<&super::writeback::VaultWriterHandle>,
) -> Option<String> {
    match import_one_outcome(path, database, app_handle, vault_writer).await {
        ImportOutcome::Imported(id) => Some(id),
        ImportOutcome::UnchangedOrSkipped(_) | ImportOutcome::Ignored => None,
    }
}

pub(super) async fn import_one_outcome(
    path: &Path,
    database: &Database,
    app_handle: &AppHandleCell,
    vault_writer: Option<&super::writeback::VaultWriterHandle>,
) -> ImportOutcome {
    if is_set_aside_conflict_file(path) {
        return ImportOutcome::Ignored;
    }

    let (contents, sha256) = match read_note_with_sha256(path).await {
        Ok(pair) => pair,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Atomic-save gap: editor renamed old file away and hasn't
            // written the replacement yet. Sleep briefly and re-check
            // to avoid hard-deleting metadata in the gap.
            tokio::time::sleep(Duration::from_millis(200)).await;
            // repository-barrier-allow: watcher resolves an atomic-save event for the watched file resource.
            if tokio::fs::metadata(path).await.is_ok() {
                tracing::debug!(
                    path = %path.display(),
                    "vault watcher: file reappeared after atomic-save gap — skipping delete"
                );
                return ImportOutcome::Ignored;
            }
            // A rename in Finder arrives as a Remove for the old name. The
            // note is still on disk under the new one, carrying its id in
            // the front matter; import that file instead of deleting.
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                if let Some(renamed) = find_renamed_note(path, stem).await {
                    tracing::info!(
                        from = %path.display(),
                        to = %renamed.display(),
                        "vault watcher: note renamed on disk — keeping it"
                    );
                    return Box::pin(import_one_outcome(
                        &renamed,
                        database,
                        app_handle,
                        vault_writer,
                    ))
                    .await;
                }
            }
            handle_external_delete(path, database, app_handle, vault_writer).await;
            return ImportOutcome::Ignored;
        }
        Err(e) => {
            tracing::debug!(
                path = %path.display(),
                error = %e,
                "vault watcher: read failed — skipping"
            );
            return ImportOutcome::Ignored;
        }
    };

    let parsed = match super::parse::parse_note(&contents) {
        Ok(p) => p,
        Err(super::parse::ParseError::NotOurs) => {
            tracing::debug!(path = %path.display(), "vault watcher: untracked .md file — skipping");
            return ImportOutcome::Ignored;
        }
        Err(e) => {
            tracing::warn!(
                path = %path.display(),
                error = %e,
                "vault watcher: parse failed — skipping"
            );
            return ImportOutcome::Ignored;
        }
    };

    // A committed application edit/delete takes precedence until its mirror
    // has reached disk. Otherwise a focus scan can re-import the stale file
    // and resurrect a deleted note while its durable writeback is pending.
    if super::repository::has_pending(database, &parsed.id)
        .await
        .unwrap_or(true)
    {
        return ImportOutcome::UnchangedOrSkipped(parsed.id);
    }

    // A front-matter id that differs from the file stem is either a copy
    // (`abc.md` duplicated to `duplicate.md`, both carrying `id: abc`) or a
    // rename. A copy would overwrite the original on every rescan, so it is
    // skipped; a rename leaves no `abc.md` behind and is the same note.
    if !is_importable_name(path, &parsed.id).await {
        tracing::warn!(
            path = %path.display(),
            frontmatter_id = %parsed.id,
            "vault watcher: id mismatch while the note's own file exists — skipping copy"
        );
        return ImportOutcome::Ignored;
    }

    // ON CONFLICT: only the fields that round-trip through markdown.
    // Lattice-only JSON columns (linked_document_ids, highlights_json,
    // etc.) are preserved, and the trigger-created outbox row is cleared
    // to `mirror_complete = 1` in the same transaction so subsequent external
    // edits are not blocked and the writer indexes without echoing to disk.
    let result = super::repository::upsert_from_vault_if_unqueued(
        database,
        VaultNoteUpsert {
            id: &parsed.id,
            title: &parsed.title,
            content: &parsed.body,
            created_at: &parsed.created_at,
            updated_at: &parsed.updated_at,
        },
        &sha256,
    )
    .await;

    match result {
        Ok(true) => {
            tracing::info!(
                id = %parsed.id,
                path = %path.display(),
                "vault watcher: imported external edit"
            );
            super::events::emit_note_imported(app_handle, &parsed.id);
            if let Some(writer) = vault_writer {
                super::writeback::spawn_sync_workspace_note(writer);
            }
            ImportOutcome::Imported(parsed.id)
        }
        Ok(false) => ImportOutcome::UnchangedOrSkipped(parsed.id),
        Err(e) => {
            tracing::warn!(
                path = %path.display(),
                error = %e,
                "vault watcher: SQL upsert failed"
            );
            ImportOutcome::Ignored
        }
    }
}

/// Whether the file at `path` may be imported as note `id`. Its own name is
/// always fine; another name is a rename only while `<id>.md` is absent from
/// the same folder, and otherwise a copy.
async fn is_importable_name(path: &Path, id: &str) -> bool {
    if path.file_stem().and_then(|s| s.to_str()) == Some(id) {
        return true;
    }
    let own_file = path.with_file_name(format!("{id}.md"));
    // repository-barrier-allow: watcher checks the watched vault folder for the note's own file.
    !matches!(tokio::fs::try_exists(&own_file).await, Ok(true) | Err(_))
}

/// Another `.md` file in the removed note's folder whose front-matter id is
/// `id`: where a note renamed in Finder now lives.
async fn find_renamed_note(removed: &Path, id: &str) -> Option<PathBuf> {
    let dir = removed.parent()?;
    // repository-barrier-allow: watcher searches the watched vault folder for a renamed note.
    let mut entries = match tokio::fs::read_dir(dir).await {
        Ok(entries) => entries,
        Err(error) => {
            tracing::warn!(dir = %dir.display(), %error, "vault watcher: could not list notes to look for a rename");
            return None;
        }
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let candidate = entry.path();
        if candidate == removed
            || candidate.extension().and_then(|s| s.to_str()) != Some("md")
            || is_set_aside_conflict_file(&candidate)
        {
            continue;
        }
        // repository-barrier-allow: watcher reads a candidate note in the watched vault folder.
        let Ok((contents, _)) = read_note_with_sha256(&candidate).await else {
            continue;
        };
        if super::parse::parse_note(&contents).is_ok_and(|note| note.id == id) {
            return Some(candidate);
        }
    }
    None
}

/// Trusts the writer's `<id>.md` naming invariant — id is the file stem.
async fn handle_external_delete(
    path: &Path,
    database: &Database,
    app_handle: &AppHandleCell,
    vault_writer: Option<&super::writeback::VaultWriterHandle>,
) {
    let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
        tracing::debug!(
            path = %path.display(),
            "vault watcher: delete event has no file stem — skipping"
        );
        return;
    };

    if super::repository::has_pending(database, id)
        .await
        .unwrap_or(true)
    {
        return;
    }

    let repository = super::repository::workspace_notes(database);
    let result = repository.delete_from_vault_if_unqueued(id).await;

    match result {
        Ok(true) => {
            tracing::info!(
                id = %id,
                path = %path.display(),
                "vault watcher: deleted note (external rm)"
            );
            super::events::emit_note_imported(app_handle, id);
            if let Some(writer) = vault_writer {
                super::writeback::spawn_delete_workspace_note(writer);
            }
        }
        Ok(false) => {
            tracing::debug!(
                id = %id,
                path = %path.display(),
                "vault watcher: delete event for unknown id — no-op"
            );
        }
        Err(e) => tracing::warn!(
            id = %id,
            error = %e,
            "vault watcher: SQL delete failed"
        ),
    }
}

#[cfg(test)]
mod tests;
