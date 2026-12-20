//! Hexagonal ports owned by `lattice-hub` (dependency inversion).
//!
//! Read and control ports are segregated so a read-only deployment wires no
//! writer ports. Concrete adapters live in `lattice-desktop` (or in-memory
//! fakes in tests).

use async_trait::async_trait;

use crate::domain::{
    AuditEntry, BlobPresence, ClientId, ContentDigest, Cursor, Grant, HubResult, ImportReceipt,
    ImportRequest, ListPage, MemoryFact, Passage, PassageQuery, RecallQuery, SearchPage, SourceRef,
    SourceText, StagedBlob, TokenDigest,
};
use crate::policy::EffectiveScope;

/// Incrementally readable, `Send` byte stream for staged blob uploads.
pub type BlobStream = Box<dyn tokio::io::AsyncRead + Unpin + Send>;

/// Hybrid passage search constrained strictly by `scope` before ranking.
#[async_trait]
pub trait PassageSearch: Send + Sync {
    /// Executes a scoped search returning passages with citation metadata.
    async fn search(
        &self,
        q: &PassageQuery,
        scope: &EffectiveScope,
    ) -> HubResult<SearchPage<Passage>>;
}

/// Deterministic chunk/span reader constrained strictly by `scope`.
///
/// Implementations must return [`crate::domain::HubError::NotFound`] — never
/// [`crate::domain::HubError::Denied`] — when an ID exists only outside
/// `scope` (no ID existence oracles).
#[async_trait]
pub trait SourceReader: Send + Sync {
    /// Reads source text at `at`, optionally resuming from `cursor`.
    async fn read(
        &self,
        at: &SourceRef,
        cursor: Option<&Cursor>,
        scope: &EffectiveScope,
    ) -> HubResult<ListPage<SourceText>>;
}

/// Deterministic keyset-paginated reader over remembered facts.
#[async_trait]
pub trait MemoryRecall: Send + Sync {
    /// Recalls facts permitted by `scope` ordered deterministically by
    /// `(created_at, id)`.
    async fn recall(
        &self,
        q: &RecallQuery,
        scope: &EffectiveScope,
    ) -> HubResult<ListPage<MemoryFact>>;
}

/// Backing store for per-request bearer-token authentication and grant lookup.
///
/// Implementations must reflect token revocation and grant tightening on the
/// next call (no stale caching that masks revocation).
#[async_trait]
pub trait GrantStore: Send + Sync {
    /// Resolves a SHA-256 token digest to its active `(ClientId, Grant)`.
    ///
    /// Returns `Ok(None)` identically for unknown and revoked tokens.
    async fn by_token(&self, digest: &TokenDigest) -> HubResult<Option<(ClientId, Grant)>>;
}

/// Backing store for staged binary blob uploads prior to library adoption.
///
/// Separate from [`Ingestor`] and read ports (ISP): read-only deployments wire
/// neither. Implementations must stream bytes incrementally, enforce size/quota
/// bounds, verify SHA-256 digests, and prevent cross-vault existence oracles
/// in [`BlobStaging::exists_for_scope`].
#[async_trait]
pub trait BlobStaging: Send + Sync {
    /// Checks whether `sha256` is staged by `client` or already imported
    /// inside `scope`'s writable vaults.
    async fn exists_for_scope(
        &self,
        sha256: &ContentDigest,
        client: &ClientId,
        scope: &EffectiveScope,
    ) -> HubResult<BlobPresence>;

    /// Streams `stream` into staging storage, verifying its SHA-256 equals `sha256`.
    async fn stage(
        &self,
        sha256: &ContentDigest,
        client: &ClientId,
        stream: BlobStream,
    ) -> HubResult<StagedBlob>;
}

/// Adopts staged blobs into Content-Addressed Storage and the hub library.
#[async_trait]
pub trait Ingestor: Send + Sync {
    /// Idempotently adopts the staged blob described by `req` under `scope`.
    async fn import(
        &self,
        client: &ClientId,
        scope: &EffectiveScope,
        req: ImportRequest,
    ) -> HubResult<ImportReceipt>;
}

/// Sink for metadata-only audit entries (IDs and outcomes, never content).
#[async_trait]
pub trait AuditLog: Send + Sync {
    /// Records an audit entry without panicking.
    async fn record(&self, entry: AuditEntry);

    /// Attempts to enqueue an audit entry synchronously without blocking or
    /// spawning a detached task.
    ///
    /// Called on the fast path and from [`Drop`] when a guarded hub future is
    /// cancelled mid-flight or while `record().await` is suspended, ensuring
    /// cancellation never spawns unbounded tasks or races graceful shutdown.
    ///
    /// Channel-backed implementations should delegate to `try_send` and return
    /// `Err(entry)` if the channel is full or closed. The default returns
    /// `Err(entry)`.
    fn try_record(&self, entry: AuditEntry) -> Result<(), AuditEntry> {
        Err(entry)
    }
}
