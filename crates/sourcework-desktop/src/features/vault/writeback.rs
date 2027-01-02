//! Mirrors notes to markdown files on disk, and puts the mirrored file into
//! the corpus so a journal page is retrievable like any other document.

use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(test)]
use tokio::sync::mpsc;
use tokio::sync::Notify;

use sourcework_core::application::ports::NoteIndexSink;
use sourcework_core::application::ports::SettingsReaderPort;
use sourcework_core::application::ports::WorkspaceNotesPort;
use sourcework_core::shared::path_safety::single_file_name;
use sourcework_runtime::persistence::Database;
use sourcework_store::restored_notes::RESTORED_BASELINE;

/// The note transaction already persisted its outbox entry. A notification
/// merely avoids waiting for the periodic recovery tick.
pub fn spawn_sync_workspace_note(writer: &VaultWriterHandle) {
    writer.wake.notify_one();
}

pub fn spawn_delete_workspace_note(writer: &VaultWriterHandle) {
    writer.wake.notify_one();
}

/// What the corpus should do about a note whose markdown file just changed.
///
/// Journal pages are written through to the vault but were historically never
/// indexed, so "retrieval over your journal" never happened. This is the one
/// decision that closes that gap; it is pure so it can be tested without a
/// container, a database, or a disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteIndexAction {
    /// Submit the file to the indexing pipeline.
    Index,
    /// Nothing to retrieve — an empty page is not worth a document row.
    Skip,
    /// The file is gone (or cleared to whitespace); drop it from the index.
    Remove,
}

/// The note-sync event the action is decided from.
#[derive(Debug, Clone, Copy)]
pub enum NoteSyncOutcome<'a> {
    /// The markdown file was written successfully, with this note body.
    Written { body: &'a str },
    /// The markdown file was removed.
    Deleted,
}

pub fn note_index_action(outcome: NoteSyncOutcome<'_>) -> NoteIndexAction {
    match outcome {
        NoteSyncOutcome::Written { body } if body.trim().is_empty() => NoteIndexAction::Remove,
        NoteSyncOutcome::Written { .. } => NoteIndexAction::Index,
        NoteSyncOutcome::Deleted => NoteIndexAction::Remove,
    }
}

struct WriterLifetime(tokio_util::sync::CancellationToken);

impl Drop for WriterLifetime {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[derive(Clone)]
pub struct VaultWriterHandle {
    wake: Arc<Notify>,
    // Only handles own this guard; the worker holds a token clone. Dropping
    // standalone containers therefore stops their worker without closing the
    // background scope.
    _lifetime: Arc<WriterLifetime>,
    /// Shared cell the worker reads on every error to decide whether
    /// to emit a `vault:write-error` Tauri event. Populated post-
    /// construction via `set_app_handle` because the AppHandle isn't
    /// available until after the container builder runs.
    app_handle: Arc<std::sync::RwLock<Option<tauri::AppHandle>>>,
    /// Corpus sink the worker uses to put a mirrored note into (or out
    /// of) the index. Populated post-construction via
    /// `set_note_index_sink` because the indexing pipeline only exists
    /// once the container is built — the same reason the AppHandle is
    /// installed after the fact.
    note_index_sink: Arc<std::sync::RwLock<Option<Arc<dyn NoteIndexSink>>>>,
}

impl VaultWriterHandle {
    pub async fn enqueue_backfill(
        &self,
        database: &Database,
    ) -> sourcework_core::shared::error::Result<()> {
        super::repository::enqueue_all(database).await?;
        self.wake.notify_one();
        Ok(())
    }

    /// Install the Tauri AppHandle so the worker can emit
    /// `vault:write-error` events when an atomic_write fails. Called
    /// from `Container::with_app_handle` once the handle is available.
    /// Safe to call multiple times; later calls overwrite earlier
    /// (non-test code only ever calls it once).
    pub fn set_app_handle(&self, handle: tauri::AppHandle) {
        match self.app_handle.write() {
            Ok(mut guard) => *guard = Some(handle),
            Err(poisoned) => *poisoned.into_inner() = Some(handle),
        }
    }

    /// Install the corpus sink so the worker can index or remove a
    /// mirrored note. Called from `Container::with_app_handle` once the
    /// indexing pipeline exists. Safe to call multiple times; later calls
    /// overwrite earlier (non-test code only ever calls it once).
    pub fn set_note_index_sink(&self, sink: Arc<dyn NoteIndexSink>) {
        match self.note_index_sink.write() {
            Ok(mut guard) => *guard = Some(sink),
            Err(poisoned) => *poisoned.into_inner() = Some(sink),
        }
    }
}

pub fn start_vault_writer(
    settings_uc: Arc<impl SettingsReaderPort + 'static>,
    suppression: super::watcher::WriteSuppressionRegistry,
    database: Database,
    background: &sourcework_core::shared::runtime::background::BackgroundTasks,
) -> VaultWriterHandle {
    let wake = Arc::new(Notify::new());
    let app_handle = Arc::new(std::sync::RwLock::new(None));
    let note_index_sink = Arc::new(std::sync::RwLock::new(None));
    let cancel = background.token().child_token();
    let lifetime = Arc::new(WriterLifetime(cancel.clone()));
    let index_wake = Arc::new(Notify::new());
    let settings = settings_uc as Arc<dyn SettingsReaderPort>;
    let outbox = || Outbox {
        settings: settings.clone(),
        database: database.clone(),
        cancel: cancel.clone(),
    };
    background.spawn(run_file_worker(
        wake.clone(),
        index_wake.clone(),
        app_handle.clone(),
        suppression,
        outbox(),
    ));
    background.spawn(run_index_worker(
        index_wake,
        note_index_sink.clone(),
        outbox(),
    ));
    VaultWriterHandle {
        wake,
        app_handle,
        note_index_sink,
        _lifetime: lifetime,
    }
}

/// What both workers need to read the outbox of the folder notes mirror to.
struct Outbox {
    settings: Arc<dyn SettingsReaderPort>,
    database: Database,
    cancel: tokio_util::sync::CancellationToken,
}

impl Outbox {
    /// The folder notes are mirrored to, or `None` while mirroring is off.
    async fn root(&self) -> Option<PathBuf> {
        match self.settings.current_settings().await {
            Ok(settings) if settings.vault.enabled => {
                resolve_vault_root(&settings.vault.vault_path)
            }
            Ok(_) => None,
            Err(error) => {
                tracing::warn!(%error, "Vault writer could not load settings");
                None
            }
        }
    }

    /// Waits for a signal or the periodic recovery tick; false once cancelled.
    async fn wait(&self, wake: &Notify) -> bool {
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => false,
            _ = wake.notified() => true,
            _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => true,
        }
    }
}

/// Writes and removes note files. Search indexing has a worker of its own,
/// since it can take far longer than a file and the next note's file must not
/// wait for it.
async fn run_file_worker(
    wake: Arc<Notify>,
    index_wake: Arc<Notify>,
    app_handle: Arc<std::sync::RwLock<Option<tauri::AppHandle>>>,
    suppression: super::watcher::WriteSuppressionRegistry,
    outbox: Outbox,
) {
    let database = &outbox.database;
    if let Err(error) = super::repository::backfill_missing_text_hashes(database).await {
        tracing::warn!(%error, "Vault writer could not backfill missing mirrored text digests");
    }
    // Intents survive process shutdown. Finish the current atomic write;
    // leave the rest in SQLite for startup replay.
    while !outbox.cancel.is_cancelled() {
        if let Some(root) = outbox.root().await {
            let pending =
                match super::repository::mirrored_folder::follow_folder(database, &root).await {
                    Ok(()) => super::repository::pending_files(database).await,
                    Err(error) => Err(error),
                };
            match pending {
                Ok(writes) => {
                    let more = writes.len() == 64;
                    let mut failed = false;
                    for write in writes {
                        if outbox.cancel.is_cancelled() {
                            break;
                        }
                        match settle_file(database, &suppression, &app_handle, &write, &root).await
                        {
                            Ok(()) => index_wake.notify_one(),
                            Err((target, error)) => {
                                failed = true;
                                super::events::emit_write_error(
                                    &app_handle,
                                    Some(&write.note_id),
                                    &target,
                                    &error,
                                );
                                tracing::warn!(%error, "Vault write remains in the outbox for retry");
                                if let Err(error) = super::repository::defer(database, &write).await
                                {
                                    tracing::warn!(%error, "Vault write could not be deferred");
                                }
                            }
                        }
                    }
                    if more && !failed {
                        continue;
                    }
                }
                Err(error) => tracing::warn!(%error, "Vault outbox read failed; retrying"),
            }
        }
        if !outbox.wait(&wake).await {
            break;
        }
    }
}

/// Brings one note's file in line with the note. The outbox entry stays, for
/// the index worker to settle. An error names the path it is about.
async fn settle_file(
    database: &Database,
    suppression: &super::watcher::WriteSuppressionRegistry,
    app_handle: &Arc<std::sync::RwLock<Option<tauri::AppHandle>>>,
    write: &super::repository::PendingWrite,
    root: &Path,
) -> std::result::Result<(), (PathBuf, String)> {
    // Imported front matter is untrusted: note ids must never escape the flat
    // notes directory.
    if !safe_note_id(&write.note_id) {
        return Err((root.to_path_buf(), "Invalid note file identity".into()));
    }
    let target = note_file(root, &write.note_id);
    let notes = super::repository::workspace_notes(database);
    let result = match notes.get(&write.note_id).await {
        Ok(note) => mirror_note_to_disk(database, suppression, app_handle, write, &note, &target)
            .await
            .map(drop),
        Err(sourcework_core::shared::error::AppError::NotFound(_)) => {
            remove_note_file(database, write, &target).await
        }
        Err(error) => Err(error.to_string()),
    };
    result.map_err(|error| (target, error))
}

fn note_file(root: &Path, note_id: &str) -> PathBuf {
    root.join("notes").join(format!("{note_id}.md"))
}

async fn remove_note_file(
    database: &Database,
    write: &super::repository::PendingWrite,
    target: &Path,
) -> std::result::Result<(), String> {
    match tokio::fs::remove_file(target).await {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    super::repository::mark_mirrored(database, write, None)
        .await
        .map_err(|error| error.to_string())
}

/// Brings the search index in line with the note files, one note at a time so
/// a note is never indexed twice at once. A note that changes meanwhile gets a
/// new revision, which this one's acknowledgement leaves in the outbox.
async fn run_index_worker(
    wake: Arc<Notify>,
    note_index_sink: Arc<std::sync::RwLock<Option<Arc<dyn NoteIndexSink>>>>,
    outbox: Outbox,
) {
    let database = &outbox.database;
    let notes = super::repository::workspace_notes(database);
    while !outbox.cancel.is_cancelled() {
        if let Some(root) = outbox.root().await {
            // After the folder changes, no note is in the new one until the
            // file worker has queued them all again.
            let pending =
                match super::repository::mirrored_folder::mirrors_into(database, &root).await {
                    Ok(true) => super::repository::pending_index(database).await,
                    Ok(false) => Ok(Vec::new()),
                    Err(error) => Err(error),
                };
            match pending {
                Ok(writes) => {
                    let more = writes.len() == 64;
                    let mut failed = false;
                    for write in writes {
                        if outbox.cancel.is_cancelled() {
                            break;
                        }
                        let action = match notes.get(&write.note_id).await {
                            Ok(note) => Ok(note_index_action(NoteSyncOutcome::Written {
                                body: &note.content,
                            })),
                            Err(sourcework_core::shared::error::AppError::NotFound(_)) => {
                                Ok(note_index_action(NoteSyncOutcome::Deleted))
                            }
                            Err(error) => Err(error.to_string()),
                        };
                        let result = match action {
                            Ok(action) => {
                                let target = note_file(&root, &write.note_id);
                                apply_note_index_action(&note_index_sink, &target, action).await
                            }
                            Err(error) => Err(error),
                        };
                        if let Err(error) = settle_write(database, &write, result).await {
                            tracing::warn!(%error, "Note index update remains in the outbox for retry");
                            failed = true;
                        }
                    }
                    if more && !failed {
                        continue;
                    }
                }
                Err(error) => tracing::warn!(%error, "Vault outbox read failed; retrying"),
            }
        }
        if !outbox.wait(&wake).await {
            break;
        }
    }
}

pub(super) fn safe_note_id(id: &str) -> bool {
    single_file_name(id).is_ok()
}

async fn settle_write(
    database: &Database,
    write: &super::repository::PendingWrite,
    apply_result: std::result::Result<(), String>,
) -> sourcework_core::shared::error::Result<()> {
    match apply_result {
        Ok(()) => super::repository::acknowledge(database, write).await,
        Err(error) => {
            super::repository::defer(database, write).await?;
            Err(sourcework_core::shared::error::AppError::InternalError(
                error,
            ))
        }
    }
}

/// Puts a mirrored journal page into (or takes it out of) the corpus, so the
/// vault's own notes are retrievable alongside imported documents.
///
/// The writer queue is constructed before the DI container exists, so it cannot
/// hold one. It reaches the indexing pipeline through a `NoteIndexSink` the
/// composition root installs once the container is built. A missing sink (boot
/// order, test fixtures) retains the durable index intent for retry.
///
/// Runs inline in the one index worker so the same note is never indexed twice
/// concurrently. Failed index work is deferred without rewriting its mirror.
async fn apply_note_index_action(
    note_index_sink: &Arc<std::sync::RwLock<Option<Arc<dyn NoteIndexSink>>>>,
    target: &Path,
    action: NoteIndexAction,
) -> std::result::Result<(), String> {
    if matches!(action, NoteIndexAction::Skip) {
        tracing::debug!(target = %target.display(), "vault worker: empty note — not indexed");
        return Ok(());
    }

    let sink = {
        let guard = match note_index_sink.read() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        match guard.as_ref() {
            Some(s) => Arc::clone(s),
            None => {
                return Err("Note index sink is unavailable; vault index action deferred".into())
            }
        }
    };

    let path = target.to_string_lossy().to_string();
    let outcome = match action {
        NoteIndexAction::Index => sink.index(&path).await,
        // `Skip` returned above; `Remove` is the only case left.
        _ => sink.remove(&path).await,
    };

    outcome.map_err(|e| {
        tracing::warn!(
            target = %path,
            error = %e,
            ?action,
            "vault worker: note index update failed"
        );
        e.to_string()
    })?;
    tracing::debug!(target = %path, ?action, "vault worker: note index updated");
    Ok(())
}

/// Resolve vault path; empty string falls back to `<home>/Sourcework`.
///
/// Delegates to [`sourcework_core::shared::fs::roots::resolve_vault_root`]. Kept
/// at this path for the settings side effects, which name it here.
pub fn resolve_vault_root(configured: &str) -> Option<PathBuf> {
    sourcework_core::shared::fs::roots::resolve_vault_root(configured)
}

#[cfg_attr(not(test), allow(dead_code))]
fn build_frontmatter(
    id: &str,
    title: &str,
    created_at: &str,
    updated_at: &str,
    tags: &[String],
) -> String {
    build_frontmatter_with_extra(id, title, created_at, updated_at, tags, &[])
}

fn build_frontmatter_with_extra(
    id: &str,
    title: &str,
    created_at: &str,
    updated_at: &str,
    tags: &[String],
    extra_frontmatter: &[String],
) -> String {
    let escaped_title = escape_yaml_double_quoted(title);
    let tags_block = if tags.is_empty() {
        "tags: []".to_string()
    } else {
        let escaped: Vec<String> = tags
            .iter()
            .map(|t| format!("\"{}\"", escape_yaml_double_quoted(t)))
            .collect();
        format!("tags: [{}]", escaped.join(", "))
    };
    let extra_block = if extra_frontmatter.is_empty() {
        String::new()
    } else {
        format!("\n{}", extra_frontmatter.join("\n"))
    };
    format!(
        "---\nid: {id}\ntitle: \"{escaped_title}\"\ncreated_at: {created_at}\nupdated_at: {updated_at}\n{tags_block}{extra_block}\n---"
    )
}

fn escape_yaml_double_quoted(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "")
}

struct ExistingMarkdown {
    sha256: String,
    parsed: Option<super::parse::ParsedNote>,
}

async fn inspect_existing_markdown(
    target: &Path,
) -> std::result::Result<Option<ExistingMarkdown>, String> {
    let bytes = match tokio::fs::read(target).await {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let sha256 = sourcework_core::shared::hash::sha256_hex(&bytes);
    let parsed = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| super::parse::parse_note(text).ok());
    Ok(Some(ExistingMarkdown { sha256, parsed }))
}

fn changed_outside_sourcework(write: &super::repository::PendingWrite, disk_sha256: &str) -> bool {
    write
        .last_mirrored_sha256
        .as_deref()
        .is_some_and(|baseline| baseline != disk_sha256)
        && write.writing_sha256.as_deref() != Some(disk_sha256)
}

/// Mirror `note` to `target` unless the on-disk file was externally modified
/// since `write.last_mirrored_sha256`. When an external modification is detected,
/// SQLite `daily_notes_workspace` is reconciled to match the preserved disk file
/// so disk and database converge without a split-brain. A note from a restored
/// backup is the exception: its text is written and a differing file set aside.
async fn mirror_note_to_disk(
    database: &Database,
    suppression: &super::watcher::WriteSuppressionRegistry,
    app_handle: &Arc<std::sync::RwLock<Option<tauri::AppHandle>>>,
    write: &super::repository::PendingWrite,
    note: &sourcework_core::application::contracts::notes::WorkspaceNoteRecord,
    target: &Path,
) -> std::result::Result<Option<String>, String> {
    let mut existing = inspect_existing_markdown(target).await?;
    let mut replaced = false;
    // A restore means the note's text to win: a file that says something else
    // is kept beside the note rather than taken in.
    let restored = write.last_mirrored_sha256.as_deref() == Some(RESTORED_BASELINE);
    if let Some(md) = existing
        .as_ref()
        .filter(|md| changed_outside_sourcework(write, &md.sha256))
    {
        match md
            .parsed
            .as_ref()
            .filter(|parsed| parsed.id == write.note_id)
        {
            Some(parsed) => {
                let file_text = super::repository::note_text_sha256(&parsed.title, &parsed.body);
                if restored {
                    replaced = file_text
                        != super::repository::note_text_sha256(&note.title, &note.content);
                } else if write.mirrored_text_sha256.as_deref() != Some(file_text.as_str()) {
                    return take_outside_edit(database, app_handle, write, md, parsed, target)
                        .await;
                }
            }
            None => replaced = true,
        }
    }
    let mut set_aside_conflict: Option<super::events::VaultConflictDto> = None;
    if replaced {
        let kept = set_aside(suppression, note, target).await?;
        set_aside_conflict = Some(super::events::VaultConflictDto::SetAside {
            id: uuid::Uuid::new_v4().to_string(),
            note_id: note.id.clone(),
            note_title: note.title.clone(),
            set_aside_path: kept.display().to_string(),
        });
        // The note's own file still holds its tags and other front matter.
        existing = existing.filter(|md| {
            restored
                && md
                    .parsed
                    .as_ref()
                    .is_some_and(|parsed| parsed.id == write.note_id)
        });
    }

    let (existing_tags, existing_extra) = existing
        .as_ref()
        .and_then(|md| md.parsed.as_ref())
        .map(|parsed| (parsed.tags.as_slice(), parsed.extra_frontmatter.as_slice()))
        .unwrap_or((&[], &[]));
    let frontmatter = build_frontmatter_with_extra(
        &note.id,
        &note.title,
        &note.created_at,
        &note.updated_at,
        existing_tags,
        existing_extra,
    );
    let document = format!("{frontmatter}\n\n{}", note.content);
    let new_sha256 = sourcework_core::shared::hash::sha256_hex(document.as_bytes());
    let text_sha256 = super::repository::note_text_sha256(&note.title, &note.content);
    let synced = super::repository::Synced {
        file_sha256: &new_sha256,
        text_sha256: &text_sha256,
    };

    if existing.as_ref().is_some_and(|md| md.sha256 == new_sha256) {
        super::repository::mark_mirrored(database, write, Some(synced))
            .await
            .map_err(|error| error.to_string())?;
        return Ok(None);
    }

    let own_unrecorded = existing
        .as_ref()
        .filter(|md| write.writing_sha256.as_deref() == Some(md.sha256.as_str()))
        .and_then(|md| {
            md.parsed.as_ref().map(|parsed| {
                (
                    md.sha256.as_str(),
                    super::repository::note_text_sha256(&parsed.title, &parsed.body),
                )
            })
        });
    super::repository::begin_mirror(
        database,
        &note.id,
        own_unrecorded
            .as_ref()
            .map(|(file, text)| super::repository::Synced {
                file_sha256: file,
                text_sha256: text,
            }),
        &new_sha256,
    )
    .await
    .map_err(|error| error.to_string())?;
    // Record `(filename, new_sha256)` BEFORE and AFTER the atomic write so
    // watcher echoes of our exact bytes are suppressed while any external edit
    // within the 5s window (which has a different SHA-256) is imported immediately.
    suppression
        .mark_written_hash(target.to_path_buf(), new_sha256.clone())
        .await;
    atomic_write(target, &document)
        .await
        .map_err(|error| error.to_string())?;
    suppression
        .mark_written_hash(target.to_path_buf(), new_sha256.clone())
        .await;
    super::repository::mark_mirrored_with_conflict(
        database,
        write,
        Some(synced),
        set_aside_conflict.as_ref(),
    )
    .await
    .map_err(|error| error.to_string())?;
    if let Some(conflict) = set_aside_conflict.as_ref() {
        super::events::emit_note_conflict(app_handle, conflict);
    }
    Ok(None)
}

async fn take_outside_edit(
    database: &Database,
    app_handle: &Arc<std::sync::RwLock<Option<tauri::AppHandle>>>,
    write: &super::repository::PendingWrite,
    md: &ExistingMarkdown,
    parsed: &super::parse::ParsedNote,
    target: &Path,
) -> std::result::Result<Option<String>, String> {
    let expected = write.last_mirrored_sha256.as_deref().unwrap_or_default();
    tracing::warn!(
        note_id = %write.note_id,
        target = %target.display(),
        expected_sha256 = %expected,
        disk_sha256 = %md.sha256,
        "vault worker: target modified externally while writeback was queued; preserving external file"
    );
    let reconciled = super::repository::reconcile_external_note_and_mark_mirrored(
        database,
        write,
        sourcework_core::application::contracts::notes::VaultNoteUpsert {
            id: &parsed.id,
            title: &parsed.title,
            content: &parsed.body,
            created_at: &parsed.created_at,
            updated_at: &parsed.updated_at,
        },
        &md.sha256,
    )
    .await
    .map_err(|error| error.to_string())?;
    if let super::repository::Reconciled::TookFile { conflict } = reconciled {
        super::events::emit_note_imported(app_handle, &parsed.id);
        if let Some(conflict) = conflict.as_ref() {
            super::events::emit_note_conflict(app_handle, conflict);
        }
    }
    Ok(Some(parsed.body.clone()))
}

async fn set_aside(
    suppression: &super::watcher::WriteSuppressionRegistry,
    note: &sourcework_core::application::contracts::notes::WorkspaceNoteRecord,
    target: &Path,
) -> std::result::Result<PathBuf, String> {
    let stem = target
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("note");
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    let mut kept = target.with_file_name(format!("{stem}.replaced-{stamp}.md"));
    let mut n = 2u32;
    while tokio::fs::try_exists(&kept)
        .await
        .map_err(|error| error.to_string())?
    {
        kept = target.with_file_name(format!("{stem}.replaced-{stamp}-{n}.md"));
        n += 1;
    }
    tokio::fs::rename(target, &kept)
        .await
        .map_err(|error| error.to_string())?;
    suppression.mark_written(kept.clone()).await;
    tracing::warn!(
        note_id = %note.id,
        target = %target.display(),
        kept = %kept.display(),
        "vault worker: the note's file was replaced outside Sourcework; kept it beside the note"
    );
    Ok(kept)
}

async fn atomic_write(target: &Path, contents: &str) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let tmp = match target.file_name().and_then(|n| n.to_str()) {
        Some(name) => target.with_file_name(format!("{}.{}.tmp", name, uuid::Uuid::new_v4())),
        None => target.with_extension(format!("md.{}.tmp", uuid::Uuid::new_v4())),
    };
    let write_result: std::io::Result<()> = async {
        let mut file = tokio::fs::File::create(&tmp).await?;
        file.write_all(contents.as_bytes()).await?;
        file.sync_all().await?;
        Ok(())
    }
    .await;
    if let Err(e) = write_result {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    if let Err(e) = tokio::fs::rename(&tmp, target).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
#[path = "writeback_tests.rs"]
mod tests;
