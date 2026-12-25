//! Citation, read, recall, and query contracts shared across hub ports.

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::access::{Provenance, VaultSelector};
use super::ids::{MemoryId, PassageId, VaultId};

/// Default number of passages returned by a search query.
pub const DEFAULT_SEARCH_LIMIT: usize = 10;

/// Maximum passages per search response.
///
/// Bound dictated by client protocol and LLM context budgets (e.g. Builder
/// spills tool responses over 12 KB to disk logs).
pub const MAX_SEARCH_LIMIT: usize = 50;

/// Default number of facts returned by a recall query.
pub const DEFAULT_RECALL_LIMIT: usize = 20;

/// Maximum facts per recall page.
///
/// Bound dictated by client protocol and LLM context budgets; callers paginate
/// deterministically through larger ledgers using [`Cursor`].
pub const MAX_RECALL_LIMIT: usize = 100;

/// Maximum character length of a single search query or recall text filter.
///
/// Bound dictated by tokenization/embedding model prompt limits and DoS
/// protection against unbounded in-memory query strings.
pub const MAX_QUERY_CHARS: usize = 4_096;

/// Maximum byte length of an opaque pagination [`Cursor`].
///
/// Bound dictated by HTTP/JSON-RPC protocol hygiene so untrusted clients
/// cannot send arbitrarily large cursor blobs for decoding or allocation.
pub const MAX_CURSOR_BYTES: usize = 1_024;

/// Default per-request execution deadline.
///
/// Bound dictated by interactive MCP client timeouts and resource hygiene so
/// stalled search/embedding requests release worker tasks promptly.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Error returned when validating a [`Cursor`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidCursorError {
    /// Cursor string was empty or whitespace-only.
    #[error("cursor cannot be empty")]
    Empty,
    /// Cursor exceeded [`MAX_CURSOR_BYTES`].
    #[error("cursor exceeds maximum length of {MAX_CURSOR_BYTES} bytes")]
    TooLong,
}

/// Opaque, non-empty pagination cursor for deterministic keyset endpoints.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Cursor(String);

impl Cursor {
    /// Wraps a validated opaque cursor token.
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidCursorError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(InvalidCursorError::Empty);
        }
        if value.len() > MAX_CURSOR_BYTES {
            return Err(InvalidCursorError::TooLong);
        }
        Ok(Self(value))
    }

    /// Borrows the opaque token string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consumes the cursor and returns the inner string.
    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Debug for Cursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Cursor").field(&self.0).finish()
    }
}

impl fmt::Display for Cursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for Cursor {
    type Error = InvalidCursorError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<Cursor> for String {
    fn from(value: Cursor) -> Self {
        value.0
    }
}

/// Metadata identifying the source document of a passage or span.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentRef {
    /// Stable Lattice document identifier.
    pub id: String,
    /// Human-readable document title.
    pub title: String,
    /// Original file path or URL, when available.
    pub path_or_url: Option<String>,
}

/// Span-exact position of a passage within its document.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Locator {
    /// 1-based page number, when applicable (e.g. PDFs).
    pub page: Option<u32>,
    /// Section or heading title, when available.
    pub section: Option<String>,
    /// Inclusive UTF-8 / character start offset, when available.
    pub char_start: Option<u64>,
    /// Exclusive UTF-8 / character end offset, when available.
    pub char_end: Option<u64>,
}

/// A retrievable passage returned by [`crate::ports::PassageSearch`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Passage {
    /// Stable chunk identifier accepted by `read`.
    pub id: PassageId,
    /// Owning document metadata.
    pub document: DocumentRef,
    /// Exact location within the document.
    pub locator: Locator,
    /// Extracted passage text.
    pub text: String,
    /// Relevance score after fusion/reranking.
    pub score: f32,
    /// Granted vaults containing this document (never includes ungranted vault IDs).
    pub vaults: Vec<VaultId>,
    /// Origin provenance metadata.
    pub provenance: Provenance,
}

/// Source text chunk returned by [`crate::ports::SourceReader`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceText {
    /// Stable chunk identifier.
    pub id: PassageId,
    /// Owning document metadata.
    pub document: DocumentRef,
    /// Exact location within the document.
    pub locator: Locator,
    /// Full text of this chunk/span.
    pub text: String,
    /// Granted vaults containing this document (never includes ungranted vault IDs).
    pub vaults: Vec<VaultId>,
    /// Origin provenance metadata.
    pub provenance: Provenance,
}

/// Typed kind of a remembered fact, mirroring Lattice's memory ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactKind {
    /// A requirement or restriction, including negative or conditional ones.
    Constraint,
    /// Something the user is trying to achieve.
    Goal,
    /// A settled choice that later work depends on.
    Decision,
    /// A fact the user asserted about themselves or their situation.
    UserFact,
    /// A stated preference.
    Preference,
    /// Something left unanswered.
    OpenQuestion,
    /// A fact established from an explicit cited source.
    EstablishedFact,
    /// Conflicting evidence that could not support a confident transition.
    UnresolvedChange,
}

impl FactKind {
    /// Canonical lowercase name matching the memory ledger.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Constraint => "constraint",
            Self::Goal => "goal",
            Self::Decision => "decision",
            Self::UserFact => "user_fact",
            Self::Preference => "preference",
            Self::OpenQuestion => "open_question",
            Self::EstablishedFact => "established_fact",
            Self::UnresolvedChange => "unresolved_change",
        }
    }
}

impl fmt::Display for FactKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when parsing an unknown [`FactKind`] label.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown fact kind: {0}")]
pub struct ParseFactKindError(pub String);

impl FromStr for FactKind {
    type Err = ParseFactKindError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "constraint" => Ok(Self::Constraint),
            "goal" => Ok(Self::Goal),
            "decision" => Ok(Self::Decision),
            "user_fact" => Ok(Self::UserFact),
            "preference" => Ok(Self::Preference),
            "open_question" => Ok(Self::OpenQuestion),
            "established_fact" => Ok(Self::EstablishedFact),
            "unresolved_change" => Ok(Self::UnresolvedChange),
            other => Err(ParseFactKindError(other.to_owned())),
        }
    }
}

/// Exposure scope of a remembered fact exposed over the hub.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "vault_id", rename_all = "snake_case")]
pub enum FactScope {
    /// Global personal memory fact (visible only when `include_personal_memory` is active).
    Personal,
    /// Scoped to a specific vault (Lattice space).
    Space(VaultId),
}

/// Temporal validity metadata for a remembered fact.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Validity {
    /// When the fact became true or relevant, if known.
    pub valid_from: Option<DateTime<Utc>>,
    /// When the fact ceased to apply, if known.
    pub valid_until: Option<DateTime<Utc>>,
    /// Most recent time the fact was verified against evidence or by the owner.
    pub verified_at: Option<DateTime<Utc>>,
}

/// Citation linking a remembered fact to supporting source material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceRef {
    /// Source document identifier.
    pub document_id: String,
    /// Optional specific passage identifier.
    pub passage_id: Option<PassageId>,
    /// Optional short verbatim excerpt.
    pub quote: Option<String>,
}

/// A remembered fact returned by [`crate::ports::MemoryRecall`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryFact {
    /// Stable ledger item identifier.
    pub id: MemoryId,
    /// Canonical natural-language statement of the fact.
    pub statement: String,
    /// Typed ledger category.
    pub kind: FactKind,
    /// Scope governing visibility.
    pub scope: FactScope,
    /// Temporal validity timestamps.
    pub validity: Validity,
    /// Supporting source citations.
    pub evidence: Vec<EvidenceRef>,
    /// Origin provenance metadata.
    pub provenance: Provenance,
}

/// Notice that a search ran in a degraded mode rather than full hybrid search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Degradation {
    /// Vector branch was unavailable; results came from lexical search only.
    EmbeddingsUnavailable,
}

/// Result envelope for ranked search endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchPage<T> {
    /// Ranked result items bounded by the query's `limit`.
    pub items: Vec<T>,
    /// Present when one or more ranking branches degraded.
    pub degraded: Option<Degradation>,
}

impl<T> SearchPage<T> {
    /// Constructs a non-degraded search page.
    pub fn ok(items: Vec<T>) -> Self {
        Self {
            items,
            degraded: None,
        }
    }

    /// Constructs a degraded search page.
    pub fn degraded(items: Vec<T>, reason: Degradation) -> Self {
        Self {
            items,
            degraded: Some(reason),
        }
    }
}

/// Result envelope for deterministic keyset-paginated endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListPage<T> {
    /// Items in this page.
    pub items: Vec<T>,
    /// Deterministic cursor for the next page, if more items remain.
    pub next: Option<Cursor>,
    /// Optional high-water cursor emitted by sync feeds when reaching the end
    /// of a pass so callers can resume incrementally from the latest committed
    /// position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watermark: Option<Cursor>,
    /// Damaged rows the page passed over. The cursor is already beyond them, so
    /// a caller that needs everything must not take the pages for complete.
    #[serde(default)]
    pub omitted: u64,
}

impl<T> ListPage<T> {
    /// Constructs a single page with an optional continuation cursor.
    pub fn new(items: Vec<T>, next: Option<Cursor>) -> Self {
        Self {
            items,
            next,
            watermark: None,
            omitted: 0,
        }
    }

    /// Attaches an optional high-water watermark cursor.
    pub fn with_watermark(mut self, watermark: Option<Cursor>) -> Self {
        self.watermark = watermark;
        self
    }

    /// Records how many damaged rows the page passed over.
    pub fn with_omitted(mut self, omitted: u64) -> Self {
        self.omitted = omitted;
        self
    }
}

/// Target of a [`crate::ports::SourceReader::read`] call.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum SourceRef {
    /// Read centered on/starting at a specific passage ID.
    Passage(PassageId),
    /// Read chunks of a document by document ID.
    Document { id: String },
}

/// Error returned when query fields violate protocol bounds.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QueryValidationError {
    /// Search query string was empty or whitespace-only.
    #[error("query cannot be empty")]
    EmptyQuery,
    /// Query or text filter exceeded [`MAX_QUERY_CHARS`].
    #[error("query exceeds maximum length of {MAX_QUERY_CHARS} characters")]
    QueryTooLong,
    /// Requested `limit` was zero.
    #[error("limit must be at least 1")]
    ZeroLimit,
    /// Requested `limit` exceeded the endpoint's protocol ceiling.
    #[error("limit {requested} exceeds maximum of {max}")]
    LimitTooLarge { requested: usize, max: usize },
    /// Document ID inside [`SourceRef::Document`] was empty or blank.
    #[error("document id cannot be empty")]
    EmptyDocumentId,
}

/// Parameters for hybrid passage search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassageQuery {
    /// Natural-language or keyword search query.
    pub query: String,
    /// Vaults requested by the caller (checked strictly against the grant).
    pub vaults: VaultSelector,
    /// Maximum passages to return (1..=[`MAX_SEARCH_LIMIT`]).
    pub limit: usize,
}

impl PassageQuery {
    /// Constructs a search query targeting `vaults` with [`DEFAULT_SEARCH_LIMIT`].
    pub fn new(query: impl Into<String>, vaults: VaultSelector) -> Self {
        Self {
            query: query.into(),
            vaults,
            limit: DEFAULT_SEARCH_LIMIT,
        }
    }

    /// Sets the requested result limit.
    pub fn with_limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }

    /// Validates protocol bounds before invoking the search port.
    pub fn validate(&self) -> Result<(), QueryValidationError> {
        if self.query.trim().is_empty() {
            return Err(QueryValidationError::EmptyQuery);
        }
        if self.query.chars().count() > MAX_QUERY_CHARS {
            return Err(QueryValidationError::QueryTooLong);
        }
        if self.limit == 0 {
            return Err(QueryValidationError::ZeroLimit);
        }
        if self.limit > MAX_SEARCH_LIMIT {
            return Err(QueryValidationError::LimitTooLarge {
                requested: self.limit,
                max: MAX_SEARCH_LIMIT,
            });
        }
        Ok(())
    }
}

/// Parameters for deterministic memory recall ordered by `(created_at, id)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecallQuery {
    /// Vaults requested by the caller (checked strictly against the grant).
    pub vaults: VaultSelector,
    /// Optional filter restricting returned facts to these kinds.
    pub kinds: Vec<FactKind>,
    /// Optional substring/text filter.
    pub text: Option<String>,
    /// Deterministic keyset cursor from a previous [`ListPage`].
    pub cursor: Option<Cursor>,
    /// Maximum facts to return (1..=[`MAX_RECALL_LIMIT`]).
    pub limit: usize,
}

impl RecallQuery {
    /// Constructs a recall query targeting `vaults` with [`DEFAULT_RECALL_LIMIT`].
    pub fn new(vaults: VaultSelector) -> Self {
        Self {
            vaults,
            kinds: Vec::new(),
            text: None,
            cursor: None,
            limit: DEFAULT_RECALL_LIMIT,
        }
    }

    /// Restricts results to the provided fact kinds.
    pub fn with_kinds(mut self, kinds: Vec<FactKind>) -> Self {
        self.kinds = kinds;
        self
    }

    /// Applies an optional text filter.
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    /// Sets the continuation cursor.
    pub fn with_cursor(mut self, cursor: Cursor) -> Self {
        self.cursor = Some(cursor);
        self
    }

    /// Sets the requested page limit.
    pub fn with_limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }

    /// Validates protocol bounds before invoking the recall port.
    pub fn validate(&self) -> Result<(), QueryValidationError> {
        if let Some(ref text) = self.text {
            if text.chars().count() > MAX_QUERY_CHARS {
                return Err(QueryValidationError::QueryTooLong);
            }
        }
        if self.limit == 0 {
            return Err(QueryValidationError::ZeroLimit);
        }
        if self.limit > MAX_RECALL_LIMIT {
            return Err(QueryValidationError::LimitTooLarge {
                requested: self.limit,
                max: MAX_RECALL_LIMIT,
            });
        }
        Ok(())
    }
}
