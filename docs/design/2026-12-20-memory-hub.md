# Memory hub: Lattice as the personal memory every agent reads

2026-12-20 (revised). Status: P1–P3.5 implemented; P4 deferred. Research behind it:
`~/Code/reports/Personal AI memory layer.md` and its notes folder.

## 1. What it is

Lattice already holds the user's library, a hybrid search over it, local
embedding and reranking models, span-exact citations, and a memory ledger
with a `personal` scope. The memory hub adds a way in. It is a headless-first
MCP endpoint and spoke uplink that lets Builder, Claude Code, Claude Desktop,
Cursor, and remote connectors:

- search the library;
- read sources;
- recall remembered facts;
- propose new facts for the user to accept.

Each client sees only the vaults it has been granted.

One always-on headless Lattice server is the **hub**: the single source of
truth that agents query. Other Lattices (such as the Mac desktop app) are
**spokes**: they push new documents and extracted memories up to the hub and
never answer external agent queries. Federation (querying every instance and
merging the results) is rejected in §12.

```
 Builder ─stdio─▶ lattice-mcp-stdio ─┐
 Claude Code ──────── HTTP ──────────┤        ┌──────────── Lattice (hub) ─────────────┐
 Claude Desktop / Cursor ── HTTP ────┼─▶ /mcp │ lattice-mcp ─▶ lattice-hub ─▶ ports    │
 claude.ai connector ─ HTTPS (P4) ───┘        │ (transport)    (policy,        │       │
                                              │                 use cases)     ▼       │
 Lattice (spoke) ── PUT /v1/blobs ──────────▶ │ adapters in lattice-desktop over the   │
                 ── import / remember ──────▶ │ existing search, ledger, CAS, jobs     │
                                              └─────────────────────────────────────────┘
```

## 2. Principles this design holds to

| Principle | How it shows up |
|---|---|
| Single responsibility | Transport, policy, use cases and storage live in different crates. Each use case owns one operation. |
| Open/closed | New clients, auth schemes, search sources and hosts arrive as new adapters. The hub's code doesn't change. |
| Liskov | Every `PassageSearch` returns the same `Passage` contract (library, folder index, test fake), so callers never branch on the source. |
| Interface segregation | Read ports and write ports are split. A read-only deployment wires no writer. |
| Dependency inversion | `lattice-hub` owns its ports. `lattice-desktop` implements them, and the hub never names sqlx, Tauri or axum. |
| Illegal states unrepresentable | A use case only accepts a `Permit<A>`, which only `Policy` can mint. `Restricted` data cannot be granted at all. |
| One path for cross-cutting concerns | Authorization, scope, deadlines and audit happen in one generic guard, not per tool. |
| No arbitrary limits (`AGENTS.md`) | Filtering pushes down to SQL/deny-sets rather than capping corpora. Every bound is a documented protocol, memory, or security constraint (§10). |

## 3. Crates and dependency direction

```
lattice-core            existing: domain, ports (HybridSearchTrait, EmbeddingPort,
                        HubSpokeTriggerPort, …)
lattice-hub      NEW    standalone hub domain, Policy, use cases, ports (Clock,
   ▲                    IdGenerator, MemorySyncFeed, …), cohesive HubBuilder.
   │                    Depends on NO Lattice crate. No I/O, no Tauri, no sqlx, no axum.
lattice-mcp      NEW    MCP transport (axum + stateless Streamable HTTP), header-level
   ▲                    require_auth middleware, Origin/Host guard, staged blob & sync routes.
   │                    Depends on lattice-hub.
lattice-desktop         adapters implementing lattice-hub ports over existing repositories
                        and shared memory_ledger writer; features/hub/ (mount, settings,
                        uplink/forward/pull-sync jobs, review UI commands); bin/lattice-hub.

lattice-mcp-stdio NEW   standalone stdio ↔ Streamable HTTP bridge for stdio-only clients
                        (Builder). Refuses non-loopback plain http:// by default.
                        Depends on no Lattice crate.
```

**Why the ports live in `lattice-hub` and not in core.** Only the hub
consumes them, and under DIP the consumer owns the abstraction. Keeping
`lattice-hub` completely standalone (zero `lattice-core` dependency) keeps
domain, policy, and use-case tests pure and instant; `lattice-desktop` bridges
`lattice-hub` ports to `lattice-core` and SQLite.

**Ports that already exist are reused, not wrapped twice.** The desktop
adapter for `PassageSearch` uses `HybridSearchTrait::search_branches`, `fuse`,
and optionally `rerank` directly (rather than `execute_scoped`, which hides
single-branch degradation).

**Enforce crate boundaries in `Cargo.toml` and `scripts/check-rust-layer-boundaries.sh`**
(`scripts/rust-architecture-check`):
- `lattice-hub` may not depend on `tauri`, `sqlx`, `axum`, `hyper`, `reqwest` or `rmcp`;
- `lattice-mcp` may not depend on `lattice-desktop`;
- `lattice-mcp-stdio` may not depend on any `lattice-*` crate.

## 4. Domain (`lattice-hub::domain`)

```rust
/// Who is calling. Built per request by an Authenticator, never from a request body.
pub struct Principal {
    client: ClientId,
    grant: Grant,
}

pub struct Grant {
    /// Vaults this client may read (search/read/recall).
    read_vaults: VaultSelector,              // All | Only(BTreeSet<VaultId>)
    /// Highest sensitivity this client may read. `None` for write-only clients (spokes).
    read_ceiling: Option<GrantableSensitivity>,
    /// Whether global `personal`-scoped memory facts are readable by this client.
    /// Defaults to `true` only when `read_vaults == All` and `read_ceiling >= Personal`.
    include_personal_memory: bool,
    /// Vaults this client may push documents or proposals into. Separate from read_ceiling
    /// so a spoke can blind-push into a `Sensitive` vault without reading from it.
    write_vaults: VaultSelector,
    capabilities: EnumSet<Capability>,
    auto_accept_pool_memory: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sensitivity { Public, Personal, Sensitive, Restricted }

/// `Sensitivity` minus `Restricted`: restricted vaults never leave the app.
/// A grant whose ceiling is `Restricted` cannot be constructed.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct GrantableSensitivity(Sensitivity);
impl TryFrom<Sensitivity> for GrantableSensitivity { /* rejects Restricted */ }

#[derive(EnumSetType)]
pub enum Capability { Search, Read, Recall, Propose, Revise, Import }

pub enum Trust { Owner, Client, Untrusted }

/// Where a document or memory came from. Stamped once, at ingest or proposal.
pub struct Provenance {
    instance: InstanceId,          // which Lattice first held it
    client: Option<ClientId>,      // which agent proposed it, if any
    trust: Trust,                  // Untrusted for web, email, anything third-party
    observed_at: DateTime<Utc>,
}
```

**Results share one citation contract**, whatever produced them:

```rust
pub struct Passage {
    pub id: PassageId,            // stable chunk id; `read` accepts it
    pub document: DocumentRef,    // id, title, path or url
    pub locator: Locator,         // page, section, char span
    pub text: String,
    pub score: f32,
    /// Granted vaults containing this document (never includes ungranted vault ids).
    pub vaults: Vec<VaultId>,
    pub provenance: Provenance,
}

pub struct MemoryFact {
    pub id: MemoryId,
    pub statement: String,
    pub kind: FactKind,           // typed; mirrors the ledger's kinds
    pub scope: FactScope,         // Personal | Space(VaultId)
    pub validity: Validity,       // valid_from / valid_until / verified_at
    pub evidence: Vec<EvidenceRef>,
    pub provenance: Provenance,
}

pub struct SearchPage<T> {
    pub items: Vec<T>,
    pub degraded: Option<Degradation>, // e.g. EmbeddingsUnavailable → lexical only
}

pub struct ListPage<T> {
    pub items: Vec<T>,
    pub next: Option<Cursor>,     // deterministic keyset cursor for read / recall
}
```

*(Search uses a clean `limit` bounded by protocol/token budgets rather than
unstable offset cursors over RRF + cross-encoder reranking. Deterministic
endpoints — `read` by chunk/span range and `recall` ordered by `(created_at,
id)` — use keyset cursors.)*

## 5. Policy, scope rules, and the permit typestate

`Policy` is pure. It checks the client's capability and intersects what the
client asked for with what it was granted. It returns either a `Permit<A>` or
a `Denied` naming the missing capability or vault.

```rust
pub trait Action: sealed::Sealed { const CAPABILITY: Capability; }
pub enum Search {}  impl Action for Search  { const CAPABILITY: Capability = Capability::Search; }
pub enum Read {}    /* … one marker per capability … */

/// Proof that Policy allowed this principal this action in this scope.
/// Fields are private with no public constructor, so a use case cannot be
/// called without passing through Policy.
pub struct Permit<A: Action> {
    principal: Principal,
    scope: EffectiveScope,   // granted ∩ requested vaults, read_ceiling, include_personal_memory
    _action: PhantomData<A>,
}

impl Policy {
    pub fn permit<A: Action>(&self, who: &Principal, wanted: &VaultSelector)
        -> Result<Permit<A>, Denied>;
}
```

### Mandatory scope invariants

1. **Deny by default, no silent narrowing.** When a query explicitly names a
   vault outside the client's grant, `Policy` returns `Denied(ForbiddenVault)`
   so misconfigured agents fail loudly.
2. **Max-sensitivity dominance for multi-space documents.** Lattice's
   `document_space_memberships` is many-to-many (`PRIMARY KEY (document_id,
   space_id)`). A document's effective sensitivity is:
   - `MAX(sensitivity)` across **every** space it belongs to; or
   - the configured default vault sensitivity (`Personal` by default) if it
     belongs to zero spaces.
   If *any* space a document belongs to is `Restricted` or exceeds
   `read_ceiling`, the document is **excluded** — even if it also sits in a
   granted `Personal` space.
3. **Chat attachments never leak into the default vault.** Documents with
   `documents.owner_conversation_id IS NOT NULL` are private chat attachments,
   not library documents, and are excluded from hub search and read queries.
   *(Important: Lattice's `text_search::scoped_rows` only auto-excludes chat
   attachments when `allowed_document_ids` is `None`, so the hub's scope filter
   must always enforce `owner_conversation_id IS NULL` explicitly.)*
4. **Memory scope mapping (`conversation_memory_attributes`).**
   - `scope_kind = 'space'` (or `NULL` inheriting a space chat): governed by
     that space's sensitivity and grant.
   - `scope_kind = 'personal'`: visible only when `include_personal_memory` is
     true **and** the source conversation's space is neither `Restricted` nor
     above `read_ceiling`.
   - `scope_kind IN ('conversation', 'folder', 'course')`: never exposed over
     the hub unless explicitly promoted to a granted space or `personal`.
5. **No ID existence oracles.** ID-addressed operations (`read(passage_id |
   document_id)` and `revise(memory_id)`) resolve the target under
   `EffectiveScope` and return `not_found` — never `forbidden_vault` — when an
   ID exists only outside the caller's scope.

## 6. Ports (`lattice-hub::ports`)

Ports are split by direction and responsibility (ISP):

```rust
#[async_trait] pub trait PassageSearch: Send + Sync {
    async fn search(&self, q: &PassageQuery, scope: &EffectiveScope) -> HubResult<SearchPage<Passage>>;
}
#[async_trait] pub trait SourceReader: Send + Sync {
    async fn read(&self, at: &SourceRef, cursor: Option<&Cursor>, scope: &EffectiveScope)
        -> HubResult<ListPage<SourceText>>;
}
#[async_trait] pub trait MemoryRecall: Send + Sync {
    async fn recall(&self, q: &RecallQuery, scope: &EffectiveScope) -> HubResult<ListPage<MemoryFact>>;
}
#[async_trait] pub trait ProvenanceLookup: Send + Sync {
    async fn trust_of(&self, evidence: &[EvidenceRef]) -> HubResult<Trust>;
}
#[async_trait] pub trait MemoryWriter: Send + Sync {
    async fn apply(&self, change: AcceptedChange) -> HubResult<MemoryFact>;
}
#[async_trait] pub trait ReviewQueue: Send + Sync {
    async fn enqueue(&self, p: Proposal) -> HubResult<ProposalReceipt>;  // idempotent on (client, operation_id)
}
#[async_trait] pub trait Ingestor: Send + Sync {
    async fn import(&self, blob: ContentDigest, meta: ImportMeta) -> HubResult<DocumentRef>;
}
#[async_trait] pub trait GrantStore: Send + Sync {
    async fn by_token(&self, digest: &TokenDigest) -> HubResult<Option<(ClientId, Grant)>>;
}
#[async_trait] pub trait AuditLog: Send + Sync {
    async fn record(&self, entry: AuditEntry);  // ids and outcomes only, never content
}
```

**Scope is enforced before ranking, without shipping 50k-ID JSON lists.**
- **Lexical (FTS5) branch:** Filter directly in SQLite via `EXISTS`/`NOT EXISTS`
  against `document_space_memberships`, `conversation_spaces.sensitivity`, and
  `documents.owner_conversation_id IS NULL`. Only the handful of granted/denied
  space IDs are bound — never a multi-megabyte JSON array of every document ID.
- **Vector (USearch) branch:** Resolve the permitted or excluded document set
  without cloning per query:
  - When `read_vaults == Only(...)`, pass an `Arc<HashSet<String>>` allow-set.
  - When `read_vaults == All`, compute a compact **deny-set** (chat attachments
    + documents in any space with `sensitivity > read_ceiling` + unfiled docs if
    default sensitivity exceeds `read_ceiling`), so a 100k-doc library with one
    `Restricted` space doesn't allocate or clone 100k UUIDs per search.
  - If cached, invalidate on a `scope_generation` counter triggered by changes
    to `documents` (insert/delete/`owner_conversation_id`),
    `document_space_memberships`, `conversation_spaces.sensitivity`, and the
    default-vault sensitivity setting.
- **Degradation & reranking:** The desktop `PassageSearch` adapter calls
  `HybridSearchTrait::search_branches` → `fuse` → optional `rerank`. If the
  vector branch fails while lexical succeeds, it sets
  `degraded = Some(Degradation::EmbeddingsUnavailable)` instead of hiding it.

## 7. Use cases and the guard

Each use case owns one operation and holds only the ports it uses:

```rust
pub struct SearchKnowledge { search: Arc<dyn PassageSearch> }
pub struct ReadSource      { reader: Arc<dyn SourceReader> }
pub struct RecallMemory    { recall: Arc<dyn MemoryRecall> }
pub struct ProposeMemory   { queue: Arc<dyn ReviewQueue>, writer: Option<Arc<dyn MemoryWriter>>, provenance: Arc<dyn ProvenanceLookup>, rules: AcceptanceRules }
pub struct ReviseMemory    { recall: Arc<dyn MemoryRecall>, queue: Arc<dyn ReviewQueue> }
pub struct ImportDocument  { ingestor: Arc<dyn Ingestor> }
```

`Hub` is the façade, with one typed method per operation. All cross-cutting
behavior lives in one generic `guarded` function whose returned future is
explicitly `Send` for `axum`:

```rust
impl Hub {
    pub async fn search(&self, who: &Principal, q: PassageQuery) -> HubResult<SearchPage<Passage>> {
        self.guarded::<Search, _, _>(who, &q.vaults, |permit| self.search.run(permit, q)).await
    }

    /// permit → run under deadline → audit (including Drop guard on cancel).
    async fn guarded<A, T, Fut>(
        &self,
        who: &Principal,
        wanted: &VaultSelector,
        run: impl FnOnce(Permit<A>) -> Fut,
    ) -> HubResult<T>
    where
        A: Action,
        T: Audited,
        Fut: Future<Output = HubResult<T>> + Send;
}
```

- `Hub` is cheap to clone (`Arc` inside) and holds no lock across an await.
- **Cancellation & auditing:** When a client disconnects, hyper drops the
  future; every write runs inside a SQLite transaction that commits or rolls
  back cleanly. A lightweight `Drop` guard inside `guarded` records a
  `Cancelled` audit event if a permitted future is dropped before completion.
- **Batched audit writer:** `AuditLog` enqueues onto a bounded channel drained
  by a background task that flushes batches to SQLite (and flushes on
  shutdown), so read-only MCP calls never contend on Lattice's single SQLite
  write lock.

### 7.1 The write path: propose, then accept

External agents never write the ledger directly. `ProposeMemory` resolves
evidence trust **server-side** via `ProvenanceLookup` (never trusting a
caller-supplied `trust` field) and applies pure, table-tested `AcceptanceRules`:

| Proposal | Outcome |
|---|---|
| Scope is `Personal`, or kind is `UserFact`/`Preference` | always queued |
| Evidence is empty (from an external agent) | always queued (prevents empty-evidence bypass) |
| Any evidence ref resolves to `Trust::Untrusted` via `ProvenanceLookup` | always queued (memory-poisoning guard) |
| Space scope, trusted client with `Propose` and `auto_accept_pool_memory` enabled | applied |
| Otherwise | queued |

**Atomic proposal → ledger commit.** Lattice's existing `ConversationRepository::knowledge`
(`remember` action) does *not* implement compare-and-swap or `operation_id`
idempotency (it generates a fresh UUID per call). Therefore, accepting a
proposal in the desktop adapter runs **in one SQLite write transaction**:
1. Transition `hub_proposals` with `UPDATE hub_proposals SET state = 'accepted', decided_at = ? WHERE id = ? AND state = 'pending'` (returning `0` rows if already accepted, making retries idempotent).
2. Insert the synthetic `memoryNote` message and `conversation_memory_items` / `conversation_memory_attributes` rows in the same transaction (using a per-client inbox conversation bound to the target space).

**One fix at the seam.** `KnowledgeRequestDto` carries `action`, `kind` and
`scope` as `String`. The hub never constructs those strings. It speaks a typed
`KnowledgeCommand` enum in `lattice-core`, with `TryFrom<KnowledgeRequestDto>`
converting at the existing IPC seam.

**Follow-up (separate PR).** Deserialize `KnowledgeRequestDto` straight into
`KnowledgeCommand` with `#[serde(tag = "action")]` so the string form
disappears from IPC as well.

## 8. Transport (`lattice-mcp`)

**Tools.** Small and orthogonal; parameter structs derive `schemars::JsonSchema`:

| Tool | Capability | Annotations | Hub method |
|---|---|---|---|
| `search` | Search | `readOnlyHint` | `Hub::search` |
| `read` | Read | `readOnlyHint` | `Hub::read` |
| `recall` | Recall | `readOnlyHint` | `Hub::recall` |
| `remember` | Propose | | `Hub::propose` |
| `revise` (correct / forget / verify) | Revise | `destructiveHint` on forget | `Hub::revise` |
| `import` | Import | | `Hub::import` |

**Protocol versions & stateless Streamable HTTP.**
- Serve **stateless Streamable HTTP** on `/mcp` so server restarts or restarts
  of the in-app host never strand open Claude Code / Builder sessions with
  stale `Mcp-Session-Id` 404s.
- Accept `2025-06-18` (returning `structuredContent` + compact text rendering)
  and `2025-03-26` / `2024-11-05` (returning the text rendering only from the
  same renderer).
- *Note on `2024-11-05` + `rmcp`:* Streamable HTTP was introduced in
  `2025-03-26`, not `2024-11-05` (which Builder pins over stdio). During P0,
  verify whether `rmcp` accepts `2024-11-05` over stateless Streamable HTTP and
  allows per-request omission of `structuredContent`; if `rmcp` fights that,
  keep `lattice-mcp` as a thin `axum` JSON-RPC 2.0 handler (small, zero
  dependency churn against `axum 0.8.9` and `schemars`).

**Errors.** Two channels, never mixed:
- Auth failures, bad `Origin`/`Host`, and malformed JSON-RPC are protocol
  errors (HTTP 401/403 or JSON-RPC errors).
- Domain failures are tool results with `isError: true` and a stable `code`:
  `forbidden_vault`, `forbidden_capability`, `not_found`, `invalid_cursor`,
  `degraded` (warning, not error).

**Authentication & HTTP security.**
- Behind `trait Authenticator { async fn principal(&self, req: &Parts) -> Result<Principal, AuthError>; }`.
- **Per-request evaluation:** Token lookup, `revoked_at`, and `Grant` are
  evaluated on **every HTTP request** so revoking a token or tightening a grant
  takes effect immediately.
- **Bearer tokens (v1):** 256-bit random tokens, shown once; only their SHA-256
  digest is stored. Unknown and revoked tokens return identical HTTP `401`
  responses.
- **DNS rebinding / CSRF guard:** Validate `Host` and `Origin` headers on every
  request per the MCP Streamable HTTP spec (rejecting cross-origin browser
  requests unless explicitly allowlisted).
- **OAuth 2.1 + PKCE (P4):** Added as a second `Authenticator` adapter
  (`OAuthResource`) with Protected Resource Metadata for `claude.ai`.

**Staged blob route (`HEAD|PUT /v1/blobs/{sha256}`).**
- Sits on the same `axum` router, behind the same `Authenticator`, requiring
  `Capability::Import`.
- Separate from MCP because JSON tool arguments inflate binary files by ~33%
  via base64 and force the whole file into memory (a physical constraint).
- **Staging, not direct CAS writes:** Lattice's `ContentAddressedStorage` stores
  files at `~/.lattice/files/{sha256}/{original_filename.ext}` and protects
  in-flight imports from `LibraryGc` via an in-memory `BlobLease`. `PUT` has no
  filename yet and finishes before `import` runs. Therefore:
  1. `PUT /v1/blobs/{sha256}` streams into `data_dir/hub_staging/{sha256}.part`,
     enforcing a documented max upload size and staging disk quota while
     hashing incrementally. Mismatches delete `.part` and return HTTP 400. On
     match, atomically rename to `data_dir/hub_staging/{sha256}` and record a
     `hub_staged_blobs` row. Interrupted uploads leave no visible blob and
     retry idempotently from byte 0.
  2. The `import` tool adopts `hub_staging/{sha256}` into
     `ContentAddressedStorage` with its filename under a `BlobLease`, writes
     the `documents` / `document_space_memberships` / `document_provenance`
     rows, and triggers indexing on the hub.
  3. A startup & periodic sweep deletes unclaimed staged blobs older than 24h
     without touching `ContentAddressedStorage` or `LibraryGc`.
- **Threat model on `HEAD /v1/blobs/{sha256}`:** `Capability::Import` is
  restricted to owner-controlled spokes (or `HEAD` only returns `200` for blobs
  already referenced in the client's `write_vaults`, avoiding a cross-vault
  existence oracle).

**Binding.** Binds to `127.0.0.1` by default. Remote reach comes from a reverse
tunnel (Pangolin / Tailscale) forwarding `/mcp` and `/v1/blobs`, with Lattice's
own `Authenticator` as the gate (the tunnel must not place an interactive login
in front of those paths).

## 9. Hosts: headless-first, one mount function

```rust
// lattice-desktop/src/features/hub/di.rs
pub fn mount_hub(container: &Container, config: HubConfig) -> HubHandle // Router + shutdown token
```

- **Headless server host (primary, P1):** `bin/lattice-hub` builds
  `Container::new(db, None, …)` (following `examples/shipped_path_eval/app.rs`)
  and serves `mount_hub` on the always-on Linux server.
  - **Shared cross-process instance lock:** `lattice-desktop` currently only
    uses `tauri_plugin_single_instance` (GUI-only). Add a shared OS file lock
    (`std::fs::File::try_lock` on `data_dir/.lattice.lock`) acquired by **both**
    `lattice-desktop` bootstrap and `bin/lattice-hub`, so two processes can
    never open the same `lattice.db` concurrently.
  - **Headless credential storage:** `keyring` uses `sync-secret-service` on
    Linux, which fails without a D-Bus daemon. Support `LATTICE_HUB_TOKEN` /
    `0600` token files on headless Linux alongside OS keychain on macOS/Windows.
  - **Build caveat:** `Container::new` currently names `tauri::AppHandle`, so
    building `bin/lattice-hub` on Linux initially requires WebKitGTK libraries
    installed (no display needed). Feature-gating Tauri types out of
    `Container` is a clean follow-up, not a blocker.
- **In-app host (optional toggle):** Calls the same `mount_hub` against the
  live desktop `Container` when running locally without a Linux server.
- **Stdio bridge (`lattice-mcp-stdio --hub <url>`):** Forwards
  newline-delimited JSON-RPC to stateless Streamable HTTP. Reads its bearer
  token from OS keychain or `LATTICE_HUB_TOKEN` / `0600` file. Exists only for
  stdio-only clients (Builder); Claude Code, Claude Desktop, and Cursor connect
  over HTTP directly.

## 10. Hub and spokes

```rust
pub enum InstanceRole {
    Hub,
    Spoke { hub: Url, credential: SecretRef },
} // stored in settings; InstanceId generated once
```

Because the headless Linux hub holds the single source of truth while the Mac
desktop app stays responsive locally, **both** new documents and new memories
flow from spoke → hub automatically so nothing is stranded locally:

1. **Document uplink (`hub.uplink` durable job on `JobRuntime`):**
   - Triggered automatically for documents imported into auto-push spaces (or
     manually via "Send to hub"). Resumes cleanly after app restart.
   - Calls `HEAD /v1/blobs/{sha256}` → streams `PUT /v1/blobs/{sha256}` only if
     `404` → calls `import` with filename, target vault, and
     `Provenance { instance: <spoke>, trust: Owner }`.
   - The hub extracts, chunks, embeds, and indexes the document using the hub's
     own models (derived data is never shipped, avoiding embedding-model
     mismatches across machines).
2. **Memory forwarding (`MemoryForwarding = Off | ProposeToHub`):**
   - Under `ProposeToHub`, personal/space facts extracted on a spoke are queued
     on the hub via `remember` (with the spoke as provenance) and reviewed in
     the existing memory panel.
3. **Code stays local.** Explorer folder indexes are tied to local filesystem
   paths and are never shipped to the hub.
4. **Idempotent pull sync & safe permanent disconnect (P3.5):**
   - A spoke (or fresh local desktop) can pull its entire readable library back
     from the hub before disconnecting permanently — turning it back into a
     standalone hub with resumable cursor watermarks, non-destructive
     preservation of local spoke forgets/corrections/verifications, explicit
     tombstones for hub forgets/deletes/un-shares, scope-revocation pruning,
     and idempotent retries.
   - **Read-only sync endpoints (`lattice-mcp`):**
     * `GET /v1/sync/documents` (`DocumentManifest` port, `Permit<Sync>`) —
       deterministic `(created_at, id)` keyset-paginated manifest of readable
       non-chat library documents (`DEFAULT_MANIFEST_LIMIT = 50`,
       `MAX_MANIFEST_LIMIT = 200`), emitting optional `watermark` for
       incremental resume. Vault metadata uses `VaultSummary` with
       `GrantableSensitivity`, making `Restricted` vaults unrepresentable.
     * `GET /v1/sync/memories` (`MemorySyncFeed` port, `Permit<Sync>`) —
       deterministic `(updated_at, id)` keyset-paginated feed of readable
       memories (`active`, `resolved`, `superseded`, and explicit `forgotten`
       tombstones from `hub_memory_tombstones` via `UNION ALL`), emitting
       optional `watermark`, caller-scoped `originOperationId` (never leaked
       across clients), and `scope_summary` (`include_personal_memory`,
       `accessible_vaults`) for scope-revocation pruning.
     * `GET /v1/blobs/{sha256}` (`BlobReader` port, `Permit<Sync>`) — streams
       blob bytes in 64 KiB chunks (`BLOB_STREAM_BUFFER_BYTES`) with
       `X-Content-Type-Options: nosniff` and `Cache-Control: private, no-store`,
       returning `404` when no readable non-chat document in scope references
       `sha256` (zero cross-vault existence oracle).
   - **Resumable checkpoints & relational idempotency (`lattice-desktop`):**
     * `hub_pull_sync_state` persists `hub_url`, `hub_instance_id`,
       `doc_cursor`, `memory_cursor`, `docs_complete`, `memories_complete`, and
       completion/error status so interrupted and incremental syncs resume from
       saved watermarks (and reject mid-sync hub swaps if `hub_instance_id`
       changes).
     * Documents deduplicate by SHA-256 against local `documents` and adopt
       new blobs via `ContentAddressedStoragePort::import_file_named` under a
       real `BlobLease`.
     * Vault reconciliation is **monotonic in sensitivity**: a local space's
       sensitivity is never downgraded (e.g., local `Restricted` stays
       `Restricted`) when pulling a manifest entry sharing its ID.
     * `hub_pulled_memories` maps `(hub_instance_id, remote_memory_id)` →
       `local_memory_id`, tracking `origin` (`hub` vs `spoke_forwarded`),
       `remote_scope_kind`, `remote_vault_id`, `last_remote_updated_at`, and
       `tombstoned_by_hub`. Each memory page reconciles inside **one** write
       transaction alongside advancing `memory_cursor`, preserving local spoke
       forgets/corrections and monotonic `verified_at` while pruning hub-pulled
       copies when scope is revoked.
     * `hub_memory_tombstones` has **no** cascading foreign key to
       `conversation_memory_items` and is populated by `BEFORE DELETE` triggers
       on both `conversation_memory_items` and `conversations` as well as
       `forget_memory_tx` and un-sharing `set_scope_tx`, ensuring hard deletes,
       chat deletions, and scope narrowings emit tombstones to authorized
       spokes.
   - **Atomic safe disconnect:** `disconnect_on_complete` flips
     `hub_spoke_settings` back to `role = 'hub'` and
     `memory_forwarding = 'off'` inside the **same** write transaction that
     marks `hub_pull_sync_state.state = 'completed'` — only after both
     `docs_complete` and `memories_complete` are true. Any mid-sync error
     preserves checkpoints and leaves `role = 'spoke'`.

**Documented bounds (per `AGENTS.md`):**

| Bound | Constraint / Why |
|---|---|
| Token entropy: 256 bits | Security (brute-force resistance) |
| Page size per tool response (`search` / `recall` / `read`) | Client protocol & LLM context budgets (Builder spills >12 KB to a log) |
| Blob streaming buffer (e.g. 64 KiB) | Memory safety during streaming upload |
| Max single blob size & staging directory quota + 24h TTL | Disk-exhaustion DoS protection on the server |
| Audit channel capacity | Backpressure for batched SQLite flusher (never silently drops; flushed on shutdown) |

## 11. Persistence (desktop migrations)

| Table / column | Purpose |
|---|---|
| `hub_clients(id, name, token_digest, created_at, revoked_at)` | One row per agent or spoke. Revocation is a timestamp, never a delete. |
| `hub_grants(client_id, read_vaults_json, read_ceiling, include_personal_memory, write_vaults_json, capabilities, auto_accept_pool_memory)` | The `Grant`, persisted. |
| `conversation_spaces.sensitivity` (default `'personal'`) | **A vault is a space.** Documents in zero spaces inherit the default vault sensitivity (`Personal`, configurable in Settings). |
| `hub_staged_blobs(sha256, size_bytes, client_id, uploaded_at)` | Tracks staged uploads for atomic adoption and 24h TTL cleanup. |
| `document_provenance(document_id, instance_id, client_id, trust, observed_at)` | Side table so the hot `documents` table keeps its shape. |
| `hub_proposals(id, client_id, operation_id, payload_json, provenance_json, state, created_at, decided_at)`, `UNIQUE(client_id, operation_id)` | Idempotent review queue, surfaced in the existing memory panel. |
| `hub_pull_sync_state(id, hub_url, hub_instance_id, doc_cursor, memory_cursor, docs_complete, memories_complete, last_scope_fingerprint, state, last_error, completed_at, updated_at)` | Resumable P3.5 pull-sync checkpoint guarding atomic safe disconnect, incremental cursor watermarks, and scope-change cursor resets. |
| `hub_pulled_memories(hub_instance_id, remote_memory_id, local_memory_id, last_synced_at, last_remote_updated_at, tombstoned_by_hub, origin, remote_scope_kind, remote_vault_id)` | Relational idempotency ledger mapping remote hub facts to local rows while tracking origin, remote scope, and hub-driven tombstones. |
| `hub_memory_origins(item_id, client_id, operation_id, created_at)` | Records provenance for hub-ingested memory items (for `Trust::Client` recall and caller-scoped `originOperationId`). |
| `hub_forwarded_memories(local_memory_id, operation_id, proposal_id, remote_memory_id, forwarded_at)` | Tracks spoke-forwarded memories, their pending hub `proposal_id` (for `DELETE /v1/proposals/{id}` withdrawal before hub review), and their accepted `remote_memory_id` (for `revise`). |
| `hub_memory_tombstones(item_id, scope_kind, scope_key, origin_client_id, origin_operation_id, tombstoned_at)` | Standalone tombstone ledger (no cascading FK) populated by `forget_memory_tx`, un-sharing `set_scope_tx`, and `BEFORE DELETE` triggers on `conversation_memory_items` and `conversations`. |
| `hub_audit(id, at, client_id, operation, outcome, result_ids_json, latency_ms)` | IDs and outcomes only, never query text or document content. |

> **Default General space mapping:** Every Lattice install starts with `space_general`. Unmapped spokes deliberately map `space_general` directly to the hub's `space_general` vault so default-space knowledge converges across devices; set an explicit `hub_uplink_spaces.remote_vault_id` mapping to isolate a spoke's General space into a separate hub vault.

The hub adds no new database or writer: everything goes through the existing
write connection and transactions.

**Encryption at rest (OS full-disk encryption, no SQLCipher).** Lattice stores
sensitive data across `lattice.db`, `~/.lattice/files/{sha256}/` (raw PDFs and
notes), USearch vector indexes, web snapshots, and chat images. Encrypting only
`lattice.db` via SQLCipher would leave raw files in plaintext on disk while
adding heavy maintenance overhead. Instead, at-rest encryption is provided by
the OS (**FileVault** on macOS — already enabled — and **LUKS2** on the
headless Linux server), covering every file together with zero application
overhead.

**Default client grants:**

| Client | Read vaults | Read ceiling | Write vaults | Capabilities |
|---|---|---|---|---|
| `owner` (Claude Code) | All | `Sensitive` | All | Search, Read, Recall, Propose, Revise |
| `builder` | All | `Personal` | All | Search, Read, Recall, Propose |
| `spoke:<name>` (Mac app) | — (write-only) | `None` | All (or chosen) | Import, Propose |
| `claude-web` (P4) | chosen | `Personal` | — | Search, Read, Recall |

## 12. Deliberately not done

- **No SQLCipher / app-level DB encryption.** OS full-disk encryption
  (FileVault / LUKS2) covers SQLite, CAS blobs, vector indexes, and swap
  together without fork fragility or false security.
- **No federated querying.** Asleep/offline instances, duplicate docs,
  conflicting memories, and N× latency outweigh the benefit. One hub answers.
- **No knowledge graph.** The existing ledger with validity dates covers the
  measured benefit at a fraction of the cost.
- **No shared crate with Builder.** `libsqlite3-sys` versions conflict at link
  time (0.35 vs 0.39). The two share MCP instead.
- **No business logic in the transport.** Removing `lattice-mcp` leaves a fully
  tested `lattice-hub`.
- **No new `impl Container` sprawl.** The hub feature adds one accessor,
  `hub()`, in its own `di.rs`.

## 13. Verification

Per `AGENTS.md`: one verifier, no concurrent builds, and never the live
database.

- **`lattice-hub`:**
  - Table tests for `Policy` (grant × request × read/write vaults × sensitivity)
    and `AcceptanceRules` (including empty evidence & untrusted provenance).
  - Use-case tests against in-memory fakes of every port (`tokio::test` only).
- **`lattice-mcp`:**
  - Golden JSON-RPC transcripts: `initialize` (`2024-11-05` and current),
    `tools/list`, each tool's success and denial, `not_found` on out-of-scope
    IDs, `401` (unknown & revoked identical), `403` on bad `Origin`/`Host`.
  - Staged blob route: valid digest, digest mismatch (no partial file left),
    idempotent retry after interrupted upload, TTL sweep, size-limit rejection.
- **Desktop adapters:**
  - Scope-leak tests on a temp DB:
    - multi-space doc in `Personal` + `Restricted` never leaks to `Personal`
      or `Sensitive` clients (even as the sole exact match);
    - chat attachment (`owner_conversation_id IS NOT NULL`) never leaks into
      default vault;
    - `read` / `revise` on out-of-scope IDs returns `not_found`;
    - single-branch failure surfaces `Degradation::EmbeddingsUnavailable`.
  - Atomic proposal acceptance test: concurrent/retried accept writes exactly
    one memory item.
  - Shared `.lattice.lock` test: second process fails fast when lock is held.
- **End to end:** run `bin/lattice-hub` on a temp dir, push a document via the
  spoke uplink client, connect `lattice-mcp-stdio`, and verify Builder / Claude
  Code retrieval with citations.
- **Architecture:** `scripts/check-rust-layer-boundaries.sh` passes with the
  new crate rules (§3).

## 14. Phases

| Phase | Ships | Done when |
|---|---|---|
| **P1** Headless read-only hub + vaults | `lattice-hub` (search, read, recall, policy), `lattice-mcp` (stateless Streamable HTTP, `Host`/`Origin`, bearer auth), `bin/lattice-hub` + shared `.lattice.lock`, `lattice-mcp-stdio`, `hub_clients`/`hub_grants`, space `sensitivity` (max-sensitivity dominance + SQL filtering), batched `hub_audit` | Headless server runs; Builder and Claude Code search the library with citations and recall memories; all scope-leak tests pass |
| **P2** Spoke document uplink | Staged blob route (`HEAD`/`PUT /v1/blobs/{sha256}` + 24h sweep), `import` tool adopting into CAS under `BlobLease`, `document_provenance`, spoke `hub.uplink` job on `JobRuntime` + Settings hub URL/token | Dropping a PDF into Lattice on Mac automatically uploads (deduplicated) and indexes it on the Linux hub |
| **P3** Memory write path & forwarding | `remember`/`revise` tools, `ProvenanceLookup` guard, `hub_proposals` review queue inside the existing memory panel, atomic proposal → ledger commit (`KnowledgeCommand`), spoke `MemoryForwarding` | Mac-extracted facts and agent proposals appear in the memory panel; accepting writes once to the hub's ledger |
| **P3.5** Idempotent pull sync & safe disconnect | `Capability::Sync` (separate from `Read`), `GET /v1/sync/documents`, `GET /v1/sync/memories` (explicit `active`/`resolved`/`superseded`/`forgotten` entries, `watermark`, caller-scoped `originOperationId`, `scope_summary`), `GET /v1/blobs/{sha256}`, `DocumentManifest`/`MemorySyncFeed`/`BlobReader` ports, `hub_pull_sync_state` resumable watermark checkpoint, `hub_pulled_memories` + `hub_memory_origins` + `hub_forwarded_memories` + `hub_memory_tombstones` (no cascade, `BEFORE DELETE` triggers), monotonic space sensitivity, scope-revocation pruning, canonical `memory_ledger` reconciliation, atomic `role = 'hub'` disconnect | A spoke pulls its readable library and memories back idempotently with resumable cursor watermarks, non-destructive preservation of local spoke forgets/corrections/verifications, explicit tombstones for hub forgets/deletes/un-shares, scope-revocation pruning, idempotent retries, and atomic disconnect only after complete sync |
| **P4** Anywhere (deferred) | `OAuthResource` (`OAuth 2.1 + PKCE`), Settings → Connections client management polish | `claude.ai` remote connector works |
