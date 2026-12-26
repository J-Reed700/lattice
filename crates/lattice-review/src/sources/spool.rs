//! Bounded-memory batch sink for streaming non-Git kept blobs.
//!
//! Small captures (`<= batch_bytes`) keep every blob in memory with no temp
//! file created; larger folders spill completed batches to an anonymous
//! unlinked temp file (`tempfile::tempfile()`) and replay them inside the
//! caller's atomic SQLite write transaction (`create_review_with_spool` /
//! `append_snapshot_with_spool`). That keeps peak RAM bounded regardless of
//! total folder size while guaranteeing zero orphaned blobs on unchanged
//! refreshes, conflicts, or crashes, and zero half-committed reviews missing
//! their blobs.

use crate::kept::{KeptBlob, KeptTexts};
use crate::repository;
use crate::service::blocking;
use lattice_core::domain::git_review::{BlobId, ReviewId};
use lattice_core::shared::persistence::WriteTx;
use lattice_core::shared::{AppError, Result};
use std::collections::HashSet;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};

/// Accumulated blobs returned by [`super::capture_non_git`].
pub struct CapturedBlobs {
    /// Blobs still held in memory (at most one batch; for small reviews, every
    /// blob lives here with no temp file ever created).
    pub inline: Vec<KeptBlob>,
    /// Overflow batches spilled during capture when total extracted text
    /// exceeded `batch_bytes`.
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
/// to be streamed into `git_review_kept_blobs` inside an atomic write
/// transaction.
pub struct BlobSpoolFile {
    file: Option<std::fs::File>,
    batches: usize,
}

impl BlobSpoolFile {
    /// Scans spooled batches one at a time and populates `into` with any blobs
    /// in `wanted` that are not already present in `into`. Keeps peak memory
    /// bounded to one batch plus the matched discussion blobs.
    pub async fn load_matching(
        &mut self,
        wanted: &HashSet<BlobId>,
        into: &mut KeptTexts,
    ) -> Result<()> {
        if self.batches == 0 || wanted.is_empty() {
            return Ok(());
        }
        let mut missing: HashSet<BlobId> = wanted
            .iter()
            .filter(|id| into.text(id).is_none())
            .cloned()
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        let Some(mut file) = self.file.take() else {
            return Err(AppError::InternalError(
                "Folder blob spool file was already consumed.".to_owned(),
            ));
        };
        let batches = self.batches;
        let (file, matched) = blocking(move || {
            file.seek(SeekFrom::Start(0)).map_err(|error| {
                AppError::InternalError(format!("Failed to rewind folder blob spool: {error}"))
            })?;
            let mut reader = BufReader::new(file);
            let mut matched = Vec::new();
            for _ in 0..batches {
                let batch = read_spool_batch(&mut reader)?;
                for blob in batch {
                    if missing.remove(&blob.id) {
                        matched.push(blob);
                    }
                }
                if missing.is_empty() {
                    break;
                }
            }
            Ok((reader.into_inner(), matched))
        })
        .await?;
        self.file = Some(file);
        for blob in matched {
            into.insert(blob.id, blob.text);
        }
        Ok(())
    }

    /// Streams every spooled batch into `git_review_kept_blobs` inside the
    /// caller's SQLite write transaction, dropping the temp file when finished.
    pub async fn flush_into_tx(
        mut self,
        tx: &mut WriteTx,
        review_id: &ReviewId,
        now: i64,
    ) -> Result<()> {
        if self.batches == 0 {
            return Ok(());
        }
        let Some(mut file) = self.file.take() else {
            return Ok(());
        };
        file.seek(SeekFrom::Start(0)).map_err(|error| {
            AppError::InternalError(format!("Failed to rewind folder blob spool: {error}"))
        })?;
        let mut reader = BufReader::new(file);
        for _ in 0..self.batches {
            let batch = read_spool_batch(&mut reader)?;
            repository::upsert_kept_blobs_in(tx, review_id, &batch, now).await?;
        }
        Ok(())
    }
}

/// Streaming sink that bounds in-memory kept-blob buffering to `batch_bytes`
/// by spilling completed batches to an anonymous unlinked temp file until
/// commit time.
pub struct BlobSink {
    batch_bytes: u64,
    pending: Vec<KeptBlob>,
    pending_bytes: u64,
    seen: HashSet<BlobId>,
    file: Option<std::fs::File>,
    batches: usize,
}

impl BlobSink {
    /// Creates a sink that keeps at most one `batch_bytes` buffer in memory
    /// and spills overflow batches to an anonymous temp file.
    pub fn new(batch_bytes: u64) -> Self {
        Self {
            batch_bytes: batch_bytes.max(1),
            pending: Vec::new(),
            pending_bytes: 0,
            seen: HashSet::new(),
            file: None,
            batches: 0,
        }
    }

    /// Returns the physical memory batch budget configured for this sink.
    pub(super) fn batch_bytes(&self) -> u64 {
        self.batch_bytes
    }

    /// Records a unique text blob, spilling completed batches whenever the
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
        let existing = self.file.take();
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
        self.file = Some(updated);
        self.batches = self.batches.saturating_add(1);
        Ok(())
    }

    /// Returns the remaining in-memory tail and any spilled batch file.
    pub(super) fn finish(self) -> CapturedBlobs {
        let spool = match self.file {
            Some(file) if self.batches > 0 => Some(BlobSpoolFile {
                file: Some(file),
                batches: self.batches,
            }),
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
