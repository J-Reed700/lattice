-- Tracks hub-originated memory operations for exact round-trip idempotency,
-- spoke-forwarded memories so pull sync never matches unrelated facts by text,
-- and pre-forget scopes for shareable memories so tombstones never leak
-- private `conversation`/`folder`/`course` items or `personal` items when
-- `include_personal_memory = false`.

CREATE TABLE IF NOT EXISTS hub_memory_origins (
    item_id TEXT PRIMARY KEY REFERENCES conversation_memory_items(id) ON DELETE CASCADE,
    client_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_hub_memory_origins_client_op
    ON hub_memory_origins(client_id, operation_id);

CREATE TABLE IF NOT EXISTS hub_forwarded_memories (
    local_memory_id TEXT PRIMARY KEY REFERENCES conversation_memory_items(id) ON DELETE CASCADE,
    operation_id TEXT NOT NULL UNIQUE,
    forwarded_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS hub_memory_tombstones (
    item_id TEXT PRIMARY KEY REFERENCES conversation_memory_items(id) ON DELETE CASCADE,
    scope_kind TEXT NOT NULL CHECK (scope_kind IN ('personal', 'space')),
    scope_key TEXT,
    forgotten_at TEXT NOT NULL,
    CHECK (
        (scope_kind = 'personal' AND scope_key IS NULL)
        OR (scope_kind = 'space' AND scope_key IS NOT NULL)
    )
);
