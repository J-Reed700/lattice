//! # Bounded conversation memory
//!
//! Durable, source-backed memory for a single conversation, so a long thread can
//! survive repeated compaction without a recursively rewritten summary becoming
//! the only record of what the user asked for.
//!
//! Design: `docs/design/2026-09-19-conversation-memory.md`.
//!
//! ## What this module owns
//!
//! The *values* and the *pure rules*: item identity, evidence spans, the
//! transitions an item may undergo, and the deterministic validation that turns
//! an untrusted model proposal into something a repository is allowed to commit.
//! Orchestration (calling a model, paging the transcript) belongs to the
//! application layer; SQL belongs to the repository.
//!
//! ## The guarantee
//!
//! Every authoritative memory item is backed by an [`EvidenceSpan`]: a byte
//! range inside an original message of *this* conversation, whose content still
//! hashes to what it hashed to when the span was recorded. A quotation is never
//! stored as text — it is resolved from the source on read, so deleting the
//! source deletes the quotation.
//!
//! This proves provenance. It does **not** prove that the model found every
//! constraint, or read the one it found correctly. Those are measured by the
//! evaluation suite, never asserted here.

use crate::shared::error::{AppError, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod apply;
mod patch;
mod redaction;
mod validation;

pub use apply::{apply_patch, MemoryCommit, SemanticVerdict};
pub use patch::{
    MemoryPatch, MemoryValidationError, ProposedEvidence, ProposedItem, ProposedTransition,
    ValidatedAddition, ValidatedPatch, ValidatedTransition, ValidatedTransitionTarget,
};
pub use redaction::{
    drop_forgotten_additions, redact_suppressed, SuppressedSpan, SuppressionsByMessage,
    FORGOTTEN_MARKER,
};
pub use validation::{parse_patch, validate_patch, SourceIndex};

/// Version of the persisted memory layout. Bump when a stored shape changes in
/// a way older code would misread; an unknown version forces a rebuild rather
/// than being parsed as empty memory (invariant 14).
pub const MEMORY_SCHEMA_VERSION: i64 = 1;

/// Memory kinds that share automatically inside a plain space chat's pool
/// unless the user keeps them to one conversation. Pure domain single source
/// of truth shared by pool reads and hub sync/recall logic.
pub const SHARED_POOL_MEMORY_KINDS: &[&str] = &["user_fact", "preference", "goal"];

/// Effective visibility scope of a memory item when evaluated for cross-chat
/// pool sharing or hub export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareableMemoryScope<'a> {
    /// Explicitly marked personal (visible across spaces when granted).
    Personal,
    /// Shared within the named space identifier.
    Space(&'a str),
}

/// Evaluates whether a memory item is shareable outside its owning
/// conversation, and under which scope.
///
/// Pure domain rule (single source of truth for SQL adapters and tests):
/// - `Some("personal")` => [`ShareableMemoryScope::Personal`].
/// - `Some("space")` => [`ShareableMemoryScope::Space`] with non-blank `scope_key`.
/// - `None` => [`ShareableMemoryScope::Space`] with non-blank `conv_space_id`
///   when the item belongs to a plain space chat and its `kind` is in
///   [`SHARED_POOL_MEMORY_KINDS`].
/// - Otherwise `None` (private to conversation, folder, course, or review).
pub fn effective_shareable_scope<'a>(
    scope_kind: Option<&'a str>,
    scope_key: Option<&'a str>,
    kind: &str,
    conv_space_id: &'a str,
    is_plain_space_chat: bool,
) -> Option<ShareableMemoryScope<'a>> {
    match scope_kind {
        Some("personal") => Some(ShareableMemoryScope::Personal),
        Some("space") => scope_key
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(ShareableMemoryScope::Space),
        None if is_plain_space_chat && SHARED_POOL_MEMORY_KINDS.contains(&kind) => {
            let trimmed = conv_space_id.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(ShareableMemoryScope::Space(trimmed))
            }
        }
        _ => None,
    }
}

/// Prefix on every stored digest, so the hash function is part of the value and
/// a future change is detectable rather than silently compared across schemes.
pub const DIGEST_SCHEME: &str = "sha256:";

// ---------------------------------------------------------------------------
// Limits (§7.5). Named constants so tests assert against the contract, not a
// magic number repeated at the call site.
// ---------------------------------------------------------------------------

/// Structured-output batch size hint for additions/transitions in one model
/// extraction pass. Deterministic patch validation does not reject valid
/// source-backed operations based on count.
pub const MAX_OPERATIONS_PER_RESPONSE: usize = 256;
/// Maximum evidence spans attached to a single proposed item in one patch.
pub const MAX_EVIDENCE_PER_ITEM: usize = 4;
/// Single-quote in-memory byte bound (`64 KiB`) so dense code blocks, configs,
/// and Markdown tables can be quoted verbatim without unbounded single-span
/// allocation. Over-limit evidence is rejected, never silently clipped — a
/// clipped negation is a reversed requirement.
pub const MAX_QUOTE_BYTES: usize = 64 * 1024;
/// Prompt/display grouping hint for conflict/antecedent links; `apply_patch`
/// never silently truncates recorded relation IDs.
pub const MAX_RELATED_ITEMS: usize = 8;
/// Active memory items are unbounded in storage and commits; prompt inclusion
/// is budgeted dynamically by `ContextAssembler` token capacity. Kept as
/// `usize::MAX` for backwards compatibility with external callers.
pub const MAX_ACTIVE_ITEMS: usize = usize::MAX;

// ---------------------------------------------------------------------------
// Identity
// ---------------------------------------------------------------------------

/// Host-generated, immutable identifier for a memory item.
///
/// The model never picks one: it proposes `candidate_id`s scoped to a single
/// response, and the host assigns durable IDs only after validation. That is
/// what stops old IDs being reused to silently change an item's meaning
/// (invariant 7).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MemoryId(String);

impl MemoryId {
    /// Mint a fresh identifier.
    pub fn new() -> Self {
        Self(uuid::Uuid::new_v4().to_string())
    }

    /// Rebuild an identifier read back from storage.
    pub fn from_string(value: impl Into<String>) -> Result<Self> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(AppError::InvalidInput("Memory id cannot be empty".into()));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for MemoryId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for MemoryId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

// ---------------------------------------------------------------------------
// Classification
// ---------------------------------------------------------------------------

/// What kind of thing an item records.
///
/// The split that matters is [`MemoryKind::is_mandatory`]: mandatory items are
/// loaded into every prompt while active and are never evicted to make room for
/// optional material (invariant 12). Everything else is retrievable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    /// A requirement or restriction, including negative ones ("do not deploy")
    /// and conditional ones ("not until I approve").
    Constraint,
    /// Something the user is trying to achieve.
    Goal,
    /// A settled choice that later work depends on.
    Decision,
    /// A fact the user asserted about themselves or their situation.
    UserFact,
    /// A stated preference. Mandatory only when the wording made it a
    /// requirement — that upgrade is a semantic judgement, not a string match.
    Preference,
    /// Something left unanswered.
    OpenQuestion,
    /// A fact about the world the conversation established from an explicit
    /// source — a cited page, a named document, a URL. The one kind whose
    /// authority may be an assistant passage, because that passage carries
    /// its provenance with it: later turns may rely on the fact without
    /// fetching the source again.
    EstablishedFact,
    /// Host-created. Records that valid source text could not support a
    /// confident transition, keeping both passages visible without pretending
    /// the ambiguity is settled.
    UnresolvedChange,
}

impl MemoryKind {
    /// Whether an *active* item of this kind must appear in every prompt.
    ///
    /// `UnresolvedChange` is mandatory because the alternative — hiding a
    /// conflict until someone asks — is how a restriction quietly stops being
    /// applied.
    pub fn is_mandatory(self) -> bool {
        matches!(
            self,
            Self::Constraint | Self::Goal | Self::Decision | Self::UnresolvedChange
        )
    }

    pub fn as_str(self) -> &'static str {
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

impl std::str::FromStr for MemoryKind {
    type Err = AppError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "constraint" => Ok(Self::Constraint),
            "goal" => Ok(Self::Goal),
            "decision" => Ok(Self::Decision),
            "user_fact" => Ok(Self::UserFact),
            "preference" => Ok(Self::Preference),
            "open_question" => Ok(Self::OpenQuestion),
            "established_fact" => Ok(Self::EstablishedFact),
            "unresolved_change" => Ok(Self::UnresolvedChange),
            other => Err(AppError::InvalidInput(format!(
                "Unknown memory kind: {other}"
            ))),
        }
    }
}

/// Lifecycle position of an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryState {
    /// Applies now.
    Active,
    /// Replaced by a later, source-backed item.
    Superseded,
    /// No longer outstanding (an answered question, a met goal).
    Resolved,
}

impl MemoryState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Superseded => "superseded",
            Self::Resolved => "resolved",
        }
    }
}

impl std::str::FromStr for MemoryState {
    type Err = AppError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "active" => Ok(Self::Active),
            "superseded" => Ok(Self::Superseded),
            "resolved" => Ok(Self::Resolved),
            other => Err(AppError::InvalidInput(format!(
                "Unknown memory state: {other}"
            ))),
        }
    }
}

/// Whether the semantic review backed this item's interpretation.
///
/// Deliberately not a confidence score. A number invites a threshold, and a
/// threshold is a rule for making restrictions disappear quietly (§5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryReview {
    /// A reviewer agreed the evidence supports this reading.
    Supported,
    /// The evidence is valid but its meaning is unsettled. Still mandatory when
    /// the item is mandatory; rendered as the raw passages, not a conclusion.
    Ambiguous,
}

impl MemoryReview {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::Ambiguous => "ambiguous",
        }
    }
}

impl std::str::FromStr for MemoryReview {
    type Err = AppError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "supported" => Ok(Self::Supported),
            "ambiguous" => Ok(Self::Ambiguous),
            other => Err(AppError::InvalidInput(format!(
                "Unknown memory review: {other}"
            ))),
        }
    }
}

/// Why a span is attached to an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidencePurpose {
    /// The passage that states the thing. A user-memory item needs at least one
    /// of these from a *user* message.
    Assertion,
    /// Context that makes a short reply legible — the assistant question a
    /// "yes, option B" was answering. Explains; never authorizes.
    Antecedent,
    /// The later passage that supersedes or resolves an earlier item.
    Transition,
}

impl EvidencePurpose {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Assertion => "assertion",
            Self::Antecedent => "antecedent",
            Self::Transition => "transition",
        }
    }
}

impl std::str::FromStr for EvidencePurpose {
    type Err = AppError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "assertion" => Ok(Self::Assertion),
            "antecedent" => Ok(Self::Antecedent),
            "transition" => Ok(Self::Transition),
            other => Err(AppError::InvalidInput(format!(
                "Unknown evidence purpose: {other}"
            ))),
        }
    }
}

// ---------------------------------------------------------------------------
// Evidence
// ---------------------------------------------------------------------------

/// A byte range inside one original message.
///
/// Offsets are into the message's exact UTF-8 bytes, with no normalization of
/// whitespace, Unicode form, newlines, or case anywhere in this module. The
/// digest is of the whole message at the time the span was recorded: if the
/// message is edited the span stops resolving, which is what makes an edit
/// invalidate derived memory rather than silently re-point it at new text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceSpan {
    /// Message this span reads from. Always in the owning conversation.
    pub message_id: String,
    /// Sequence of that message, carried so ordering rules need no extra read.
    pub sequence: i64,
    /// Role of that message. A user assertion cannot come from an assistant.
    pub role: SourceRole,
    /// Inclusive start, on a UTF-8 character boundary.
    pub start_byte: u32,
    /// Exclusive end, on a UTF-8 character boundary. Always `> start_byte`.
    pub end_byte: u32,
    /// `sha256:`-prefixed digest of the *whole* message content.
    pub content_digest: String,
    pub purpose: EvidencePurpose,
}

impl EvidenceSpan {
    /// Resolve this span against live message content.
    ///
    /// Returns `None` when the content no longer hashes to `content_digest` or
    /// the offsets no longer land on character boundaries. A caller that gets
    /// `None` must treat the item as unsupported — never fall back to a cached
    /// copy of the quotation, because that is how deleted text comes back
    /// (invariant 15).
    pub fn resolve<'a>(&self, content: &'a str) -> Option<&'a str> {
        if compute_digest(content) != self.content_digest {
            return None;
        }
        let (start, end) = (self.start_byte as usize, self.end_byte as usize);
        if end <= start || end > content.len() {
            return None;
        }
        if !content.is_char_boundary(start) || !content.is_char_boundary(end) {
            return None;
        }
        Some(&content[start..end])
    }

    pub fn byte_len(&self) -> usize {
        self.end_byte.saturating_sub(self.start_byte) as usize
    }
}

/// Role of a source message, restated here so the domain does not depend on the
/// conversation aggregate's representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceRole {
    User,
    Assistant,
    System,
}

impl SourceRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::System => "system",
        }
    }
}

impl std::str::FromStr for SourceRole {
    type Err = AppError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "user" => Ok(Self::User),
            "assistant" => Ok(Self::Assistant),
            "system" => Ok(Self::System),
            other => Err(AppError::InvalidInput(format!("Unknown role: {other}"))),
        }
    }
}

/// The one framing for a generated summary anywhere in a prompt, so every
/// path says the text was written by a model rather than presenting a
/// paraphrase as transcript. The `[generated summary` opening is
/// load-bearing: the assembler finds the summary by that prefix when it has
/// to evict something, so reword only inside the bracket.
pub fn frame_generated_summary(summary: &str) -> String {
    format!(
        "[generated summary of earlier conversation \u{2014} written by a model, may be \
         incomplete or wrong; original messages remain searchable]\n{}",
        summary.trim()
    )
}

/// Digest of exact message content, scheme prefix included.
pub fn compute_digest(content: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(content.as_bytes());
    format!("{DIGEST_SCHEME}{:x}", hasher.finalize())
}

// ---------------------------------------------------------------------------
// Items
// ---------------------------------------------------------------------------

/// One durable memory record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryItem {
    pub id: MemoryId,
    pub conversation_id: String,
    pub kind: MemoryKind,
    pub state: MemoryState,
    /// Short generated text for search and display. **Not** evidence: renderers
    /// must mark it as a label so it cannot be mistaken for a quotation.
    pub label: String,
    pub evidence: Vec<EvidenceSpan>,
    /// Lowest assertion sequence. Derived from evidence in host code; a model
    /// cannot assert when something was said.
    pub created_at_sequence: i64,
    /// Highest sequence among all this item's evidence, including transitions.
    pub changed_at_sequence: i64,
    pub superseded_by: Option<MemoryId>,
    pub revision: i64,
    pub review: MemoryReview,
    /// Bounded conflict/antecedent links. A conflict link is not a supersession.
    pub related_item_ids: Vec<MemoryId>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl MemoryItem {
    /// Whether this item must be in the prompt right now.
    pub fn is_mandatory_now(&self) -> bool {
        self.state == MemoryState::Active && self.kind.is_mandatory()
    }

    /// Spans that state the item, as opposed to explaining or retiring it.
    pub fn assertions(&self) -> impl Iterator<Item = &EvidenceSpan> {
        self.evidence
            .iter()
            .filter(|span| span.purpose == EvidencePurpose::Assertion)
    }

    /// True when at least one assertion came from the user.
    ///
    /// Enforced on the way in, and re-checked on the way out: an item that lost
    /// its user assertion through an edit is not a user requirement any more.
    pub fn has_user_assertion(&self) -> bool {
        self.assertions().any(|span| span.role == SourceRole::User)
    }
}

// ---------------------------------------------------------------------------
// Conversation-level state
// ---------------------------------------------------------------------------

/// Whether stored memory can be used as-is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryValidity {
    /// Usable.
    Ready,
    /// Source material changed underneath it, or the stored schema is unknown.
    /// Memory is not consulted until it has been rebuilt from originals.
    RebuildRequired,
}

impl MemoryValidity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::RebuildRequired => "rebuild_required",
        }
    }
}

impl std::str::FromStr for MemoryValidity {
    type Err = AppError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "ready" => Ok(Self::Ready),
            "rebuild_required" => Ok(Self::RebuildRequired),
            other => Err(AppError::InvalidInput(format!(
                "Unknown memory validity: {other}"
            ))),
        }
    }
}

/// Per-conversation memory bookkeeping (§5.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationMemoryState {
    pub conversation_id: String,
    pub schema_version: i64,
    pub memory_revision: i64,
    /// Transcript revision the last successful build read.
    pub source_transcript_revision: i64,
    /// Everything at or below this sequence has been *submitted* for
    /// extraction. A watermark records processing, not that the model noticed
    /// anything in particular.
    pub processed_through_sequence: i64,
    pub validity: MemoryValidity,
    /// Machine-readable code only. Never raw transcript text.
    pub last_error_code: Option<String>,
    pub extractor_model_identity: Option<String>,
    pub extractor_prompt_version: Option<String>,
    pub validator_version: Option<String>,
    pub updated_at: DateTime<Utc>,
}

impl ConversationMemoryState {
    /// The state a conversation has before anything has been extracted.
    pub fn empty(conversation_id: impl Into<String>) -> Self {
        Self {
            conversation_id: conversation_id.into(),
            schema_version: MEMORY_SCHEMA_VERSION,
            memory_revision: 0,
            source_transcript_revision: 0,
            processed_through_sequence: 0,
            validity: MemoryValidity::Ready,
            last_error_code: None,
            extractor_model_identity: None,
            extractor_prompt_version: None,
            validator_version: None,
            updated_at: Utc::now(),
        }
    }

    /// Whether the stored layout is one this build understands.
    ///
    /// A *newer* schema is not read as empty memory: that would silently drop
    /// every constraint a later version recorded (invariant 14).
    pub fn is_schema_supported(&self) -> bool {
        self.schema_version == MEMORY_SCHEMA_VERSION
    }
}

/// One original message, as the memory layer sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceMessage {
    pub id: String,
    pub conversation_id: String,
    pub sequence: i64,
    pub role: SourceRole,
    pub content: String,
    pub content_digest: String,
    /// `pending`, `completed` or `failed`, from the message row.
    pub status: String,
    /// The names of the pictures the reader attached to this message, which
    /// a replay names in caption lines; never part of `content` or its
    /// digest. Empty for an answer.
    #[serde(default)]
    pub pictures: Vec<String>,
    /// Where the references of an answer saved with them sit in `content`.
    /// Empty for every other message, and for an answer saved before them.
    #[serde(default)]
    pub references: Vec<std::ops::Range<usize>>,
    /// The text a prompt replays in place of `content`, for an answer saved
    /// before references; `content` itself is never rewritten.
    #[serde(default)]
    pub replayed: Option<String>,
}

impl SourceMessage {
    /// Whether this message may supply evidence.
    ///
    /// A *failed assistant output* is excluded: it is not an answer that was
    /// returned. A pending or failed *user* message is not — the user still
    /// said it, and a generation failure must not erase their "do not send"
    /// (§7.2). This is the deliberate divergence from the blanket
    /// `is_completed()` history filter, and it is tested.
    pub fn is_eligible_source(&self) -> bool {
        match self.role {
            SourceRole::User | SourceRole::System => true,
            SourceRole::Assistant => self.status == "completed",
        }
    }

    /// The message as the memory layer reads it: the text without its
    /// references, under the digest of that text. Offsets, digests and quotes
    /// of memory all mean this text, so a handle of one conversation's scope
    /// never reaches an item, a summary or another conversation. A message
    /// without references is returned as it is.
    pub fn memory_view(&self) -> Self {
        if self.references.is_empty() {
            return self.clone();
        }
        let text = crate::shared::stored_references::cut(
            &self.content,
            0..self.content.len(),
            &self.references,
        )
        .into_owned();
        Self {
            content_digest: compute_digest(&text),
            content: text,
            references: Vec::new(),
            replayed: None,
            ..self.clone()
        }
    }

    /// Whether the recorded digest still matches the content.
    pub fn digest_matches(&self) -> bool {
        compute_digest(&self.content) == self.content_digest
    }
}

/// A consistent read of everything the memory layer needs (§14).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemorySnapshot {
    pub state: ConversationMemoryState,
    pub transcript_revision: i64,
    /// Active items only. Inactive history is paged separately.
    pub active_items: Vec<MemoryItem>,
    /// Working summary text, if a compaction has produced one.
    pub summary: Option<String>,
    /// Sequence of the message the summary was folded through (its
    /// `up_to_message_id`). `None` when there is no summary, or when its
    /// boundary cannot be placed.
    ///
    /// Tracked apart from the watermark, and usually behind it: extraction
    /// runs after every answer, while the summary moves only when a prompt's
    /// window has to drop turns it does not cover (see [`SummaryRefold`]). A
    /// delete or a user correction can also drop the summary while the ledger
    /// stays usable. Source past this point is covered by extraction and by
    /// the window, and by no summary until one is folded over it.
    pub summary_through_sequence: Option<i64>,
    /// Sequence of the newest message in the transcript.
    pub latest_sequence: i64,
}

impl MemorySnapshot {
    /// The items that must reach every prompt, oldest assertion first so the
    /// rendered order matches the order the user said them in.
    pub fn mandatory_items(&self) -> Vec<&MemoryItem> {
        let mut items: Vec<&MemoryItem> = self
            .active_items
            .iter()
            .filter(|item| item.is_mandatory_now())
            .collect();
        items.sort_by_key(|item| (item.created_at_sequence, item.id.clone()));
        items
    }

    /// Active, non-mandatory items: candidates for the optional pool.
    pub fn optional_items(&self) -> Vec<&MemoryItem> {
        let mut items: Vec<&MemoryItem> = self
            .active_items
            .iter()
            .filter(|item| item.state == MemoryState::Active && !item.kind.is_mandatory())
            .collect();
        items.sort_by_key(|item| (item.created_at_sequence, item.id.clone()));
        items
    }

    /// Whether memory may be consulted at all.
    pub fn is_usable(&self) -> bool {
        self.state.validity == MemoryValidity::Ready && self.state.is_schema_supported()
    }

    /// Sequence of the last message the working summary covers, or zero
    /// without a summary. A summary whose boundary cannot be placed is trusted
    /// to reach the watermark, as it always was.
    pub fn summary_covers_through(&self) -> i64 {
        match (&self.summary, self.summary_through_sequence) {
            (None, _) => 0,
            (Some(_), Some(through)) => through,
            (Some(_), None) => self.state.processed_through_sequence,
        }
    }
}

/// A prompt's request to move the working summary's end forward.
///
/// The prompt opens its verbatim window where the summary ends, so the two
/// together are a stable prefix the server can keep cached. When the window
/// no longer fits it has to start later, and the turns it then drops are
/// carried by nothing but the ledger and recall until the summary covers
/// them. This names both ends of that: where the window had to start, and
/// where the summary should end so the next window starts with room to grow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SummaryRefold {
    /// The oldest message the prompt carried verbatim.
    pub window_start_sequence: i64,
    /// The sequence the summary should cover through. At or past the dropped
    /// turns, and inside the window: the newest part of the window stays
    /// verbatim and the rest is folded, so the turns that follow append to
    /// an unchanged prefix for a while before the start has to move again.
    pub through_sequence: i64,
}

impl SummaryRefold {
    /// Whether a summary ending at `summary_through` still leaves a gap
    /// before the window, so the refold has not happened yet.
    ///
    /// A request that a refold since then already satisfied asks for nothing:
    /// two turns can both ask before the first refold lands, and refolding
    /// twice would change the prompt's prefix twice.
    pub fn is_needed(&self, summary_through: i64) -> bool {
        summary_through.saturating_add(1) < self.window_start_sequence
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod shareable_scope_tests {
    use super::{effective_shareable_scope, ShareableMemoryScope, SHARED_POOL_MEMORY_KINDS};

    #[test]
    fn explicit_personal_scope_always_shares_as_personal() {
        assert_eq!(
            effective_shareable_scope(Some("personal"), None, "constraint", "space-1", false),
            Some(ShareableMemoryScope::Personal)
        );
        assert_eq!(
            effective_shareable_scope(
                Some("personal"),
                Some("ignored"),
                "open_question",
                "",
                false
            ),
            Some(ShareableMemoryScope::Personal)
        );
    }

    #[test]
    fn explicit_space_scope_requires_non_blank_key() {
        assert_eq!(
            effective_shareable_scope(Some("space"), Some("space-work"), "decision", "", false),
            Some(ShareableMemoryScope::Space("space-work"))
        );
        assert_eq!(
            effective_shareable_scope(Some("space"), Some("  space-a  "), "decision", "", false),
            Some(ShareableMemoryScope::Space("space-a"))
        );
        assert_eq!(
            effective_shareable_scope(Some("space"), None, "decision", "space-fallback", true),
            None
        );
        assert_eq!(
            effective_shareable_scope(Some("space"), Some("   "), "decision", "space-1", true),
            None
        );
    }

    #[test]
    fn unset_scope_shares_only_shared_kinds_in_plain_space_chats() {
        for &kind in SHARED_POOL_MEMORY_KINDS {
            assert_eq!(
                effective_shareable_scope(None, None, kind, "space-general", true),
                Some(ShareableMemoryScope::Space("space-general"))
            );
            assert_eq!(
                effective_shareable_scope(None, None, kind, "  space-trim  ", true),
                Some(ShareableMemoryScope::Space("space-trim"))
            );
            assert_eq!(
                effective_shareable_scope(None, None, kind, "space-general", false),
                None
            );
            assert_eq!(
                effective_shareable_scope(None, None, kind, "   ", true),
                None
            );
        }

        for private_kind in [
            "constraint",
            "decision",
            "open_question",
            "established_fact",
            "unresolved_change",
        ] {
            assert_eq!(
                effective_shareable_scope(None, None, private_kind, "space-general", true),
                None
            );
        }
    }

    #[test]
    fn private_explicit_scopes_never_share() {
        for scope in ["conversation", "folder", "course", "review", "unknown"] {
            assert_eq!(
                effective_shareable_scope(Some(scope), Some("k"), "user_fact", "space-1", true),
                None
            );
        }
    }
}
