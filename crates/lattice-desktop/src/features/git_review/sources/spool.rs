//! Bounded-memory batch sink for streaming non-Git kept blobs.
//!
//! - For an existing review (`refresh` / `set_comparison`), each batch that
//!   reaches `batch_bytes` is flushed directly to `git_review_kept_blobs` via
//!   [`repository::store_kept_blobs_batch`] in its own short write transaction.
//! - For a brand-new review (`create_non_git`), the `git_reviews` row does not
//!   exist yet (and `git_review_kept_blobs.review_id` enforces a foreign key).
//!   Small reviews (`<= batch_bytes`) stay in memory and commit in one atomic
//!   `create_review` transaction; larger folders spill completed batches to an
//!   anonymous unlinked temp file (`tempfile::tempfile()`) and replay them in
//!   bounded `store_kept_blobs_batch` transactions once the review row exists.

use crate::features::git_review::kept::KeptBlob;
use crate::features::git_review::repository;
use crate::features::git_review::service::blocking;
use lattice_core::domain::git_review::{BlobId, ReviewId};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::{AppError, Result};
use std::collections::HashSet;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};

/// Accumulated blobs returned by [`super::capture_non_git`].
pub struct CapturedBlobs {
    /// Blobs still held in memory (at most one batch; for small reviews, every
    /// blob lives here with no temp file ever created).
    pub inline: Vec<KeptBlob>,
    /// Overflow batches spilled during `create_non_git` when total extracted
    /// text exceeded `batch_bytes`.
    spool: Option<BlobSpoolFile>,
}

impl CapturedBlobs {
    pub(super) fn inline(inline: Vec<KeptBlob>) -> Self {
        Self {
            inline,
            spool: None,
        }
    }

    /// Splits into the remaining in-memory tail and any spilled batch file.
    pub fn into_parts(self) -> (Vec<KeptBlob>, Option<BlobSpoolFile>) {
        (self.inline, self.spool)
    }
}

/// An anonymous unlinked temp file holding framed [`KeptBlob`] batches ready
/// to be streamed into `git_review_kept_blobs` in bounded transactions.
pub struct BlobSpoolFile {
    file: std::fs::File,
    batches: usize,
}

impl BlobSpoolFile {
    /// Streams every spooled batch into `git_review_kept_blobs` in bounded
    /// SQLite write transactions, dropping the temp file when finished.
    pub async fn flush_to_database(
        self,
        db: &Database,
        review_id: &ReviewId,
        now: i64,
    ) -> Result<()> {
        let mut file = self.file;
        let batches = self.batches;
        let mut reader = blocking(move || {
            file.seek(SeekFrom::Start(0)).map_err(|error| {
                AppError::InternalError(format!("Failed to rewind folder blob spool: {error}"))
            })?;
            Ok(BufReader::new(file))
        })
        .await?;

        for _ in 0..batches {
            let (next_reader, batch) = blocking(move || {
                let batch = read_spool_batch(&mut reader)?;
                Ok((reader, batch))
            })
            .await?;
            reader = next_reader;
            repository::store_kept_blobs_batch(db, review_id, &batch, now).await?;
        }
        Ok(())
    }
}

enum BlobSinkTarget<'a> {
    Database {
        db: &'a Database,
        review_id: &'a ReviewId,
        now: i64,
    },
    Spool {
        file: Option<std::fs::File>,
        batches: usize,
    },
}

/// Streaming sink that bounds in-memory kept-blob buffering to `batch_bytes`.
pub struct BlobSink<'a> {
    batch_bytes: u64,
    pending: Vec<KeptBlob>,
    pending_bytes: u64,
    seen: HashSet<BlobId>,
    target: BlobSinkTarget<'a>,
}

impl<'a> BlobSink<'a> {
    /// Creates a sink for a brand-new review whose `git_reviews` row has not
    /// been inserted yet.
    pub fn for_new_review(batch_bytes: u64) -> Self {
        Self {
            batch_bytes: batch_bytes.max(1),
            pending: Vec::new(),
            pending_bytes: 0,
            seen: HashSet::new(),
            target: BlobSinkTarget::Spool {
                file: None,
                batches: 0,
            },
        }
    }

    /// Creates a sink for an existing review (`refresh` / `set_comparison`)
    /// that flushes completed batches directly to `git_review_kept_blobs`.
    pub fn for_existing_review(
        db: &'a Database,
        review_id: &'a ReviewId,
        now: i64,
        batch_bytes: u64,
    ) -> Self {
        Self {
            batch_bytes: batch_bytes.max(1),
            pending: Vec::new(),
            pending_bytes: 0,
            seen: HashSet::new(),
            target: BlobSinkTarget::Database { db, review_id, now },
        }
    }

    /// Records a unique text blob, flushing completed batches whenever the
    /// physical batch buffer reaches `batch_bytes`.
    pub(super) async fn push(&mut self, id: BlobId, text: String) -> Result<()> {
        if !self.seen.insert(id.clone()) {
            return Ok(());
        }
        let size = u64::try_from(text.len()).unwrap_or(u64::MAX);
        if !self.pending.is_empty() && self.pending_bytes.saturating_add(size) > self.batch_bytes {
            self.flush_pending().await?;
        }
        self.pending_bytes = self.pending_bytes.saturating_add(size);
        self.pending.push(KeptBlob { id, text });
        if self.pending_bytes >= self.batch_bytes {
            self.flush_pending().await?;
        }
        Ok(())
    }

    async fn flush_pending(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let batch = std::mem::take(&mut self.pending);
        self.pending_bytes = 0;
        match &mut self.target {
            BlobSinkTarget::Database { db, review_id, now } => {
                repository::store_kept_blobs_batch(db, review_id, &batch, *now).await
            }
            BlobSinkTarget::Spool { file, batches } => {
                let existing = file.take();
                let updated = blocking(move || {
                    let mut handle = match existing {
                        Some(handle) => handle,
                        None => tempfile::tempfile().map_err(|error| {
                            AppError::InternalError(format!(
                                "Failed to open temporary spool for folder blobs: {error}"
                            ))
                        })?,
                    };
                    write_spool_batch(&mut handle, &batch)?;
                    Ok(handle)
                })
                .await?;
                *file = Some(updated);
                *batches = batches.saturating_add(1);
                Ok(())
            }
        }
    }

    /// Returns the remaining in-memory tail and any spilled batch file.
    pub(super) fn finish(self) -> CapturedBlobs {
        let spool = match self.target {
            BlobSinkTarget::Spool {
                file: Some(file),
                batches,
            } if batches > 0 => Some(BlobSpoolFile { file, batches }),
            _ => None,
        };
        CapturedBlobs {
            inline: self.pending,
            spool,
        }
    }
}

fn write_spool_batch(file: &mut std::fs::File, batch: &[KeptBlob]) -> Result<()> {
    let count = u32::try_from(batch.len())
        .map_err(|_| AppError::InternalError("Folder blob batch exceeded u32 count.".to_owned()))?;
    let mut writer = BufWriter::new(file);
    writer.write_all(&count.to_le_bytes()).map_err(|error| {
        AppError::InternalError(format!("Failed to write folder blob batch header: {error}"))
    })?;
    for blob in batch {
        let id_bytes = blob.id.as_str().as_bytes();
        let text_bytes = blob.text.as_bytes();
        let id_len = u32::try_from(id_bytes.len())
            .map_err(|_| AppError::InternalError("Kept blob id exceeded u32 length.".to_owned()))?;
        let text_len = u64::try_from(text_bytes.len()).map_err(|_| {
            AppError::InternalError("Kept blob text exceeded u64 length.".to_owned())
        })?;
        writer
            .write_all(&id_len.to_le_bytes())
            .and_then(|()| writer.write_all(id_bytes))
            .and_then(|()| writer.write_all(&text_len.to_le_bytes()))
            .and_then(|()| writer.write_all(text_bytes))
            .map_err(|error| {
                AppError::InternalError(format!("Failed to spool folder blob batch: {error}"))
            })?;
    }
    writer.flush().map_err(|error| {
        AppError::InternalError(format!("Failed to flush spooled folder blobs: {error}"))
    })
}

fn read_spool_batch(reader: &mut impl Read) -> Result<Vec<KeptBlob>> {
    let mut count_buf = [0u8; 4];
    reader.read_exact(&mut count_buf).map_err(|error| {
        AppError::InternalError(format!("Failed to read folder blob batch header: {error}"))
    })?;
    let count = usize::try_from(u32::from_le_bytes(count_buf)).map_err(|_| {
        AppError::InternalError("Folder blob batch count exceeded usize.".to_owned())
    })?;
    let mut batch = Vec::with_capacity(count);
    for _ in 0..count {
        let mut id_len_buf = [0u8; 4];
        reader.read_exact(&mut id_len_buf).map_err(|error| {
            AppError::InternalError(format!("Failed to read spooled blob id length: {error}"))
        })?;
        let id_len = usize::try_from(u32::from_le_bytes(id_len_buf)).map_err(|_| {
            AppError::InternalError("Spooled blob id length exceeded usize.".to_owned())
        })?;
        let mut id_bytes = vec![0u8; id_len];
        reader.read_exact(&mut id_bytes).map_err(|error| {
            AppError::InternalError(format!("Failed to read spooled blob id: {error}"))
        })?;
        let id_str = String::from_utf8(id_bytes).map_err(|error| {
            AppError::InternalError(format!("Spooled blob id was not valid UTF-8: {error}"))
        })?;
        let id = BlobId::parse(&id_str).map_err(|error| {
            AppError::InternalError(format!("Spooled blob id was invalid: {error}"))
        })?;

        let mut text_len_buf = [0u8; 8];
        reader.read_exact(&mut text_len_buf).map_err(|error| {
            AppError::InternalError(format!("Failed to read spooled blob text length: {error}"))
        })?;
        let text_len = usize::try_from(u64::from_le_bytes(text_len_buf)).map_err(|_| {
            AppError::InternalError("Spooled blob text length exceeded usize.".to_owned())
        })?;
        let mut text_bytes = vec![0u8; text_len];
        reader.read_exact(&mut text_bytes).map_err(|error| {
            AppError::InternalError(format!("Failed to read spooled blob text: {error}"))
        })?;
        let text = String::from_utf8(text_bytes).map_err(|error| {
            AppError::InternalError(format!("Spooled blob text was not valid UTF-8: {error}"))
        })?;
        batch.push(KeptBlob { id, text });
    }
    Ok(batch)
}
