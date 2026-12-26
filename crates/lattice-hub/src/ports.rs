//! Hexagonal ports owned by `lattice-hub` (dependency inversion).
//!
//! Read and control ports are segregated so a read-only deployment wires no
//! writer ports. Concrete adapters live in `lattice-desktop` (or in-memory
//! fakes in tests).

use std::fmt;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::domain::{
    AcceptedChange, AuditEntry, Audited, BlobPresence, ClientId, ContentDigest, Cursor,
    EvidenceRef, Grant, HubResult, ImportReceipt, ImportRequest, InstanceId, ListPage,
    ManifestEntry, ManifestQuery, MemoryFact, MemoryId, MemorySyncPage, MemorySyncQuery,
    OperationId, Passage, PassageQuery, Proposal, ProposalId, ProposalPayload, QueueReceipt,
    RecallQuery, SearchPage, SourceRef, SourceText, StagedBlob, TokenDigest, Trust,
};
use crate::policy::{EffectiveScope, WriteScope};

/// Incrementally readable, `Send` byte stream for staged blob uploads and
/// hub → local blob downloads. Lives in `ports` so `domain/` stays free of
/// `tokio::io::AsyncRead`.
pub type BlobStream = Box<dyn tokio::io::AsyncRead + Unpin + Send>;

/// Streaming chunk buffer size used when hashing and writing uploaded blobs.
///
/// Bound dictated by memory safety so large uploads/downloads stream
/// incrementally with fixed heap overhead rather than loading whole blobs into
/// RAM (§10).
pub const BLOB_STREAM_BUFFER_BYTES: usize = 64 * 1024;

/// Default retention window before unclaimed staged blobs and crashed `.part`
/// files are swept (24 hours).
///
/// Bound dictated by staging disk reclamation (§8, §10).
pub const DEFAULT_STAGING_TTL_SECS: u64 = 24 * 60 * 60;

/// Streaming read handle returned by [`BlobReader::open_blob`].
///
/// Lives in `ports` so `domain/` stays free of `tokio::io::AsyncRead`.
pub struct BlobDownload {
    /// Verified SHA-256 content digest.
    pub sha256: ContentDigest,
    /// Total byte length of the blob.
    pub size_bytes: u64,
    /// Optional MIME type from the referencing library document.
    pub mime_type: Option<String>,
    /// Incremental byte stream (omitted from `Debug`).
    pub stream: BlobStream,
}

impl fmt::Debug for BlobDownload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BlobDownload")
            .field("sha256", &self.sha256)
            .field("size_bytes", &self.size_bytes)
            .field("mime_type", &self.mime_type)
            .field("stream", &"<stream>")
            .finish()
    }
}

impl Audited for BlobDownload {
    fn audited_ids(&self) -> Vec<String> {
        vec![self.sha256.to_hex()]
    }
}

/// Clock abstraction keeping `domain/` and `use_cases/` deterministic and testable.
pub trait Clock: Send + Sync {
    /// Returns the current UTC timestamp.
    fn now(&self) -> DateTime<Utc>;
}

/// Default wall-clock implementation backed by [`Utc::now`].
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// Identifier generator abstraction keeping `domain/` free of RNG/UUID side effects.
pub trait IdGenerator: Send + Sync {
    /// Mints a fresh [`ProposalId`].
    fn next_proposal_id(&self) -> ProposalId;
    /// Mints a fresh [`InstanceId`].
    fn next_instance_id(&self) -> InstanceId;
    /// Mints a fresh [`ClientId`].
    fn next_client_id(&self) -> ClientId;
}

/// Default identifier generator backed by random UUID v4 entropy.
#[derive(Debug, Clone, Copy, Default)]
pub struct UuidGenerator;

impl IdGenerator for UuidGenerator {
    fn next_proposal_id(&self) -> ProposalId {
        ProposalId::from_uuid_bytes(*Uuid::new_v4().as_bytes())
    }

    fn next_instance_id(&self) -> InstanceId {
        InstanceId::from_uuid_bytes(*Uuid::new_v4().as_bytes())
    }

    fn next_client_id(&self) -> ClientId {
        ClientId::from_uuid_bytes(*Uuid::new_v4().as_bytes())
    }
}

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

    /// Resolves a single fact by ID strictly under `scope`.
    ///
    /// Returns `Ok(None)` identically for missing and out-of-scope IDs so
    /// `revise` never exposes an ID existence oracle.
    async fn get_by_id(
        &self,
        id: &MemoryId,
        scope: &EffectiveScope,
    ) -> HubResult<Option<MemoryFact>>;
}

/// Server-side provenance trust resolver for cited evidence.
///
/// Implementations must fail closed to [`Trust::Untrusted`] whenever any
/// evidence reference is missing, out of `scope`, or lacks verified owner/client
/// provenance (memory-poisoning guard, §7.1).
#[async_trait]
pub trait ProvenanceLookup: Send + Sync {
    /// Returns the lowest (most conservative) trust level across `evidence`
    /// visible within `scope`.
    async fn trust_of(&self, evidence: &[EvidenceRef], scope: &EffectiveScope) -> HubResult<Trust>;
}

/// Idempotent review queue storing proposals awaiting owner decision.
#[async_trait]
pub trait ReviewQueue: Send + Sync {
    /// Persists `proposal` idempotently on `(client_id, operation_id)`.
    async fn enqueue(&self, proposal: Proposal) -> HubResult<QueueReceipt>;

    /// Looks up an existing proposal by `(client_id, operation_id)` for
    /// cross-path idempotency verification before auto-applying or enqueueing.
    async fn lookup_by_operation(
        &self,
        _client: &ClientId,
        _operation_id: &OperationId,
    ) -> HubResult<Option<(QueueReceipt, ProposalPayload)>> {
        Ok(None)
    }

    /// Atomically withdraws a caller-owned `pending` proposal (`WHERE id = ?
    /// AND client_id = ?`).
    ///
    /// Returns [`crate::domain::HubError::NotFound`] identically for missing
    /// proposals and proposals owned by other clients (zero existence oracle).
    async fn withdraw(
        &self,
        _client: &ClientId,
        _proposal_id: &ProposalId,
    ) -> HubResult<crate::domain::WithdrawReceipt> {
        Err(crate::domain::HubError::FeatureDisabled)
    }
}

/// Applies auto-accepted space-scoped memory additions directly to the ledger.
///
/// Separate from [`ReviewQueue`] (ISP): deployments that queue every proposal
/// wire no [`MemoryWriter`].
#[async_trait]
pub trait MemoryWriter: Send + Sync {
    /// Atomically writes `change` into the memory ledger and returns the stored fact.
    async fn apply(&self, change: AcceptedChange) -> HubResult<MemoryFact>;

    /// Looks up an already-applied memory fact by `(client_id, operation_id)`
    /// for cross-path idempotency verification before auto-applying or enqueueing.
    async fn lookup_by_operation(
        &self,
        _client: &ClientId,
        _operation_id: &OperationId,
    ) -> HubResult<Option<MemoryFact>> {
        Ok(None)
    }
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
        scope: &WriteScope,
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
        scope: &WriteScope,
        req: ImportRequest,
    ) -> HubResult<ImportReceipt>;
}

/// Deterministic keyset-paginated reader listing readable library documents
/// for hub → local pull sync.
#[async_trait]
pub trait DocumentManifest: Send + Sync {
    /// Lists non-chat library documents permitted by `scope` ordered by
    /// `(created_at, id)`, exposing only granted non-`Restricted` vaults.
    async fn list_documents(
        &self,
        query: &ManifestQuery,
        scope: &EffectiveScope,
    ) -> HubResult<ListPage<ManifestEntry>>;
}

/// Scoped streaming reader serving library document blobs for pull sync.
///
/// Implementations must return [`crate::domain::HubError::NotFound`] if no
/// readable non-chat document within `scope` references `sha256` (zero
/// cross-vault existence oracle).
#[async_trait]
pub trait BlobReader: Send + Sync {
    /// Opens an incremental read stream for `sha256` if permitted by `scope`.
    async fn open_blob(
        &self,
        sha256: &ContentDigest,
        scope: &EffectiveScope,
    ) -> HubResult<BlobDownload>;
}

/// Explicit, tombstone-bearing memory feed for hub → local pull sync.
///
/// Separate from [`MemoryRecall`] (which serves only active, currently valid
/// facts to agents): includes `forgotten`, `resolved`, and `superseded` rows
/// and does not filter out future/expired validity windows.
#[async_trait]
pub trait MemorySyncFeed: Send + Sync {
    /// Lists in-scope memory entries ordered deterministically by
    /// `(updated_at, id)`, returning a scope summary and watermark cursor.
    async fn list_memory_sync(
        &self,
        q: &MemorySyncQuery,
        scope: &EffectiveScope,
        caller: &ClientId,
    ) -> HubResult<MemorySyncPage>;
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
