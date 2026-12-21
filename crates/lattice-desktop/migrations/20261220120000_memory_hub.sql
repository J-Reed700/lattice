-- Memory Hub P1 schema (docs/design/2026-12-20-memory-hub.md §11).
--
-- A vault is a conversation space. Existing spaces default to 'personal'.
-- Hub grant ceilings deliberately exclude 'restricted' so restricted spaces
-- can never be granted to an external client at the schema layer as well as
-- in Rust domain types.

ALTER TABLE conversation_spaces
    ADD COLUMN sensitivity TEXT NOT NULL DEFAULT 'personal'
    CHECK (sensitivity IN ('public', 'personal', 'sensitive', 'restricted'));

CREATE TABLE IF NOT EXISTS hub_clients (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    token_digest BLOB NOT NULL UNIQUE CHECK (length(token_digest) = 32),
    created_at TEXT NOT NULL,
    revoked_at TEXT
) STRICT;

CREATE TABLE IF NOT EXISTS hub_grants (
    client_id TEXT PRIMARY KEY REFERENCES hub_clients(id) ON DELETE CASCADE,
    read_vaults_json TEXT NOT NULL CHECK (json_valid(read_vaults_json)),
    read_ceiling TEXT CHECK (read_ceiling IS NULL OR read_ceiling IN ('public', 'personal', 'sensitive')),
    include_personal_memory INTEGER NOT NULL DEFAULT 0 CHECK (include_personal_memory IN (0, 1)),
    write_vaults_json TEXT NOT NULL CHECK (json_valid(write_vaults_json)),
    capabilities TEXT NOT NULL,
    auto_accept_pool_memory INTEGER NOT NULL DEFAULT 0 CHECK (auto_accept_pool_memory IN (0, 1))
) STRICT;

CREATE TABLE IF NOT EXISTS document_provenance (
    document_id TEXT PRIMARY KEY REFERENCES documents(id) ON DELETE CASCADE,
    instance_id TEXT NOT NULL,
    client_id TEXT,
    trust TEXT NOT NULL CHECK (trust IN ('owner', 'client', 'untrusted')),
    observed_at TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS hub_audit (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at TEXT NOT NULL,
    client_id TEXT NOT NULL,
    operation TEXT NOT NULL,
    outcome TEXT NOT NULL,
    result_ids_json TEXT NOT NULL CHECK (json_valid(result_ids_json)),
    latency_ms INTEGER NOT NULL CHECK (latency_ms >= 0)
) STRICT;

CREATE INDEX IF NOT EXISTS idx_hub_audit_at ON hub_audit(at);
CREATE INDEX IF NOT EXISTS idx_hub_audit_client_at ON hub_audit(client_id, at);

-- Monotonic counter invalidated whenever document ownership, space membership,
-- or space sensitivity changes so cached vector deny/allow sets never serve
-- stale permissions.
CREATE TABLE IF NOT EXISTS hub_scope_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    generation INTEGER NOT NULL DEFAULT 0
) STRICT;

INSERT OR IGNORE INTO hub_scope_state (id, generation) VALUES (1, 0);

CREATE TRIGGER IF NOT EXISTS trg_hub_scope_documents_ai
AFTER INSERT ON documents
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_scope_documents_ad
AFTER DELETE ON documents
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_scope_documents_au_owner
AFTER UPDATE OF owner_conversation_id ON documents
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_scope_memberships_ai
AFTER INSERT ON document_space_memberships
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_scope_memberships_ad
AFTER DELETE ON document_space_memberships
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_scope_memberships_au
AFTER UPDATE ON document_space_memberships
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_scope_spaces_au_sensitivity
AFTER UPDATE OF sensitivity ON conversation_spaces
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_scope_spaces_ad
AFTER DELETE ON conversation_spaces
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
END;
