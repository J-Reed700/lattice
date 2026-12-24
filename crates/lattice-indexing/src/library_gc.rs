//! Garbage collection for the content-addressed library.
//!
//! One blob lives under `~/.lattice/files/{sha256}/` per distinct piece of
//! imported content, and `documents.checksum` is that same SHA-256. A blob is
//! removed only when a record this database wrote names it (`file_intents`:
//! an import that never committed, or a delete that let it go), no document
//! references it and no import holds a lease on it. That no document
//! references a blob is not enough on its own: a restored backup, rows a
//! migration lost or another database sharing the library all leave real
//! files without rows here.
//!
//! A database whose sweep gate is shut does not own the library: another
//! database may reference any blob in it, so it removes none, and records
//! nothing past its next start, when its sweep clears them.
//!
//! This service owns the records and the reference check; the storage owns the
//! locking and the filesystem:
//!
//! - [`LibraryGc::release`] runs after a document referencing a hash was
//!   deleted.
//! - [`LibraryGc::import_failed`] runs after an import failed before
//!   committing its row.
//! - [`LibraryGc::sweep`] runs at startup, once the sweep gate is open for the
//!   database that owns the library (`library_owner`), and finishes what the
//!   records name.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;

use lattice_core::application::ports::content_addressed_storage_port::is_blob_hash;
use lattice_core::application::ports::{
    BlobReferenceCheck, BlobRemoval, ContentAddressedStoragePort, DocumentRepositoryPort,
    RetainReason,
};
use lattice_core::shared::error::Result;
use lattice_core::shared::fs::SweepGate;

use lattice_store::file_intents::{FileIntents, FileStore, IntentKind};

/// What a [`LibraryGc::sweep`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SweepReport {
    /// Blobs a record named and nothing referenced, removed.
    pub removed: usize,
    /// Blobs a record named that were kept: referenced again, leased, already
    /// gone, or not removable now.
    pub retained: usize,
    /// Disk space reclaimed, in bytes.
    pub bytes_freed: u64,
    /// Blobs no document references and no record names: kept.
    pub unexplained: usize,
}

/// Reference check backed by the document table.
///
/// Handed to the storage so the "is anything still using this blob?" question
/// is answered *inside* the per-hash lock, closing the window in which a
/// document could commit between the sweep's read and the removal.
struct DocumentReferences {
    documents: Arc<dyn DocumentRepositoryPort>,
}

#[async_trait]
impl BlobReferenceCheck for DocumentReferences {
    async fn is_referenced(&self, hash: &str) -> Result<bool> {
        Ok(self.documents.count_by_checksum(hash).await? > 0)
    }
}

/// Whether a removal attempt settled what the records for its hash asked: the
/// blob is gone, claimed again, or could never have been a blob. A lease, a
/// shut gate or an error leaves them for the next start.
fn settles(hash: &str, outcome: &Result<BlobRemoval>) -> bool {
    match outcome {
        Ok(BlobRemoval::Retained(RetainReason::Leased | RetainReason::NotOwned)) => false,
        Ok(_) => true,
        Err(_) => !is_blob_hash(hash),
    }
}

use lattice_core::application::ports::content_addressed_storage_port::STALE_CAS_TMP_AGE;

/// Removes library blobs that a record names and no document references.
pub struct LibraryGc {
    library: Arc<dyn ContentAddressedStoragePort>,
    documents: Arc<dyn DocumentRepositoryPort>,
    intents: Option<FileIntents>,
    gate: Arc<SweepGate>,
}

impl LibraryGc {
    /// Create a collector over one library and one document table, which
    /// removes a blob only while `gate` is open. Without
    /// [`Self::with_intents`] it keeps no records, so its sweep removes nothing.
    pub fn new(
        library: Arc<dyn ContentAddressedStoragePort>,
        documents: Arc<dyn DocumentRepositoryPort>,
        gate: Arc<SweepGate>,
    ) -> Self {
        Self {
            library,
            documents,
            intents: None,
            gate,
        }
    }

    #[must_use]
    pub fn with_intents(mut self, intents: FileIntents) -> Self {
        self.intents = Some(intents);
        self
    }

    fn references(&self) -> DocumentReferences {
        DocumentReferences {
            documents: Arc::clone(&self.documents),
        }
    }

    async fn forget(&self, ids: &[i64]) {
        if let Some(intents) = &self.intents {
            if let Err(error) = intents.forget(ids).await {
                tracing::warn!(%error, "Could not clear a settled library record; the next start clears it");
            }
        }
    }

    async fn remove(&self, hash: &str) -> Result<BlobRemoval> {
        if !self.gate.is_open() && is_blob_hash(hash) {
            return Ok(BlobRemoval::Retained(RetainReason::NotOwned));
        }
        self.library
            .remove_if_unreferenced(hash, &self.references())
            .await
    }

    /// Record, before an import writes `hash`'s bytes, that it is about to.
    pub async fn begin_import(&self, hash: &str) -> Result<Option<i64>> {
        match &self.intents {
            Some(intents) => Ok(Some(
                intents
                    .record(FileStore::Library, IntentKind::Import, hash)
                    .await?,
            )),
            None => Ok(None),
        }
    }

    /// The import that recorded `intent` no longer needs the record: its
    /// document committed, or the content was already in the library.
    pub async fn end_import(&self, intent: Option<i64>) {
        if let Some(id) = intent {
            self.forget(&[id]).await;
        }
    }

    /// Give back `hash` after the import that recorded `intent` failed before
    /// its document committed. The record stays when the blob could not be
    /// dealt with, so the next start finishes it.
    pub async fn import_failed(&self, hash: &str, intent: Option<i64>) {
        let outcome = self.remove(hash).await;
        let settled = settles(hash, &outcome);
        match outcome {
            Ok(removal) => tracing::info!(
                %hash,
                ?removal,
                "Rolled back the library blob of a failed import"
            ),
            Err(error) => tracing::warn!(
                %hash,
                %error,
                "Could not roll back a failed import's blob; the next startup sweep will collect it"
            ),
        }
        if settled {
            if let Some(id) = intent {
                self.forget(&[id]).await;
            }
        }
    }

    /// Consider `hash` for removal, after a document referencing it was
    /// deleted, and clear the release records of that delete once the blob is
    /// gone or another document still references it.
    ///
    /// Deduplication means a blob can outlive the document that triggered
    /// this: the storage refuses while any other document still points at the
    /// hash, and while another import is mid-flight on it.
    ///
    /// # Errors
    ///
    /// - `AppError::InvalidInput` if `hash` is not a library blob hash
    /// - `AppError::Database` if the records or the reference count cannot be read
    /// - `AppError::FileStorage` if the blob cannot be removed
    pub async fn release(&self, hash: &str) -> Result<BlobRemoval> {
        let released = match &self.intents {
            Some(intents) => intents.releases_of(FileStore::Library, hash).await?,
            None => Vec::new(),
        };
        let outcome = self.remove(hash).await;
        if settles(hash, &outcome) {
            self.forget(&released).await;
        }
        let removal = outcome?;

        match removal {
            BlobRemoval::Removed { bytes_freed } => {
                tracing::info!(%hash, bytes_freed, "Released library blob")
            }
            BlobRemoval::Retained(reason) => {
                tracing::debug!(%hash, ?reason, "Library blob kept")
            }
        }

        Ok(removal)
    }

    /// Remove every blob a record names that no document references, and
    /// count the blobs no record explains, which stay. While the gate is shut
    /// it removes nothing and clears the records, which this database will
    /// never act on; an import this process is running keeps its own.
    ///
    /// An import this process recorded may still be running, so its record is
    /// left alone. The storage re-checks references and leases under its own
    /// per-hash lock before deleting anything.
    ///
    /// # Errors
    ///
    /// - `AppError::Database` if the records or the checksum set cannot be read
    /// - `AppError::FileStorage` if the library cannot be listed
    ///
    /// A blob that cannot be removed is logged and counted as retained rather
    /// than failing the whole sweep; its record stays for the next start.
    pub async fn sweep(&self) -> Result<SweepReport> {
        let mut named: BTreeMap<String, Vec<i64>> = BTreeMap::new();
        let mut in_flight: HashSet<String> = HashSet::new();
        if let Some(intents) = &self.intents {
            for intent in intents.pending(FileStore::Library).await? {
                if intent.kind == IntentKind::Import && intent.this_run {
                    in_flight.insert(intent.name);
                } else {
                    named.entry(intent.name).or_default().push(intent.id);
                }
            }
        }
        if !self.gate.is_open() {
            tracing::debug!("Left the library alone: this database does not own its files");
            let ids: Vec<i64> = named.into_values().flatten().collect();
            self.forget(&ids).await;
            return Ok(SweepReport::default());
        }

        match self.library.sweep_stale_tmp_files(STALE_CAS_TMP_AGE).await {
            Ok(0) => {}
            Ok(count) => tracing::info!(count, "Removed stale CAS staging temp files"),
            Err(error) => {
                tracing::warn!(%error, "Failed to sweep stale CAS staging temp files")
            }
        }

        let mut report = SweepReport::default();
        for (hash, ids) in &named {
            let outcome = self.remove(hash).await;
            let settled = settles(hash, &outcome);
            match outcome {
                Ok(BlobRemoval::Removed { bytes_freed }) => {
                    report.removed += 1;
                    report.bytes_freed = report.bytes_freed.saturating_add(bytes_freed);
                }
                Ok(BlobRemoval::Retained(reason)) => {
                    tracing::debug!(%hash, ?reason, "Sweep kept a library blob a record names");
                    report.retained += 1;
                }
                Err(error) => {
                    tracing::warn!(%hash, %error, "Could not collect a library blob; leaving it for the next sweep");
                    report.retained += 1;
                }
            }
            if settled {
                self.forget(ids).await;
            }
        }

        let referenced: HashSet<String> =
            self.documents.list_checksums().await?.into_iter().collect();
        report.unexplained = self
            .library
            .list_hashes()
            .await?
            .into_iter()
            .filter(|hash| {
                !referenced.contains(hash) && !named.contains_key(hash) && !in_flight.contains(hash)
            })
            .count();

        Ok(report)
    }
}
