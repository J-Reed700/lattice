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
    remote_memory_id TEXT,
    forwarded_at TEXT NOT NULL
);

-- Deliberately NO foreign-key CASCADE onto `conversation_memory_items(id)` so
-- hard deletions, message edits, rebuilds, and conversation deletes never erase
-- tombstones before spokes pull them. `source_space_id` preserves the owning
-- conversation's space for `personal` tombstones so sensitivity ceilings still
-- gate metadata visibility after forget/delete.
CREATE TABLE IF NOT EXISTS hub_memory_tombstones (
    item_id TEXT NOT NULL,
    scope_kind TEXT NOT NULL CHECK (scope_kind IN ('personal', 'space')),
    scope_key TEXT NOT NULL DEFAULT '',
    source_space_id TEXT,
    origin_client_id TEXT,
    origin_operation_id TEXT,
    tombstoned_at TEXT NOT NULL,
    PRIMARY KEY (item_id, scope_kind, scope_key),
    CHECK (
        (scope_kind = 'personal' AND scope_key = '')
        OR (scope_kind = 'space' AND scope_key <> '')
    )
);

CREATE INDEX IF NOT EXISTS idx_hub_memory_tombstones_ts
    ON hub_memory_tombstones(tombstoned_at, item_id);

-- Capture tombstones whenever a shareable memory item is hard-deleted directly
-- (message edits, memory rebuilds, explicit DELETE).
CREATE TRIGGER IF NOT EXISTS trg_hub_memory_tombstone_on_item_delete
BEFORE DELETE ON conversation_memory_items
BEGIN
    INSERT OR REPLACE INTO hub_memory_tombstones
        (item_id, scope_kind, scope_key, source_space_id, origin_client_id, origin_operation_id, tombstoned_at)
    SELECT
        OLD.id,
        CASE WHEN a.scope_kind = 'personal' THEN 'personal' ELSE 'space' END,
        CASE
            WHEN a.scope_kind = 'personal' THEN ''
            WHEN a.scope_kind = 'space' THEN TRIM(a.scope_key)
            ELSE TRIM(c.space_id)
        END,
        c.space_id,
        o.client_id,
        o.operation_id,
        strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
    FROM conversations c
    LEFT JOIN conversation_memory_attributes a ON a.item_id = OLD.id
    LEFT JOIN hub_memory_origins o ON o.item_id = OLD.id
    WHERE c.id = OLD.conversation_id
      AND COALESCE(a.forgotten, 0) = 0
      AND (
          a.scope_kind = 'personal'
          OR (a.scope_kind = 'space' AND a.scope_key IS NOT NULL AND TRIM(a.scope_key) <> '')
          OR (
              a.scope_kind IS NULL
              AND OLD.kind IN ('user_fact', 'preference', 'goal')
              AND c.explorer_root IS NULL
              AND c.program_id IS NULL
              AND c.review_id IS NULL
              AND TRIM(c.space_id) <> ''
          )
      );
END;

-- Capture tombstones before deleting a conversation (SQLite FK cascades do not
-- fire child BEFORE DELETE triggers on `conversation_memory_items`).
CREATE TRIGGER IF NOT EXISTS trg_hub_memory_tombstone_on_conv_delete
BEFORE DELETE ON conversations
BEGIN
    INSERT OR REPLACE INTO hub_memory_tombstones
        (item_id, scope_kind, scope_key, source_space_id, origin_client_id, origin_operation_id, tombstoned_at)
    SELECT
        i.id,
        CASE WHEN a.scope_kind = 'personal' THEN 'personal' ELSE 'space' END,
        CASE
            WHEN a.scope_kind = 'personal' THEN ''
            WHEN a.scope_kind = 'space' THEN TRIM(a.scope_key)
            ELSE TRIM(OLD.space_id)
        END,
        OLD.space_id,
        o.client_id,
        o.operation_id,
        strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
    FROM conversation_memory_items i
    LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id
    LEFT JOIN hub_memory_origins o ON o.item_id = i.id
    WHERE i.conversation_id = OLD.id
      AND COALESCE(a.forgotten, 0) = 0
      AND (
          a.scope_kind = 'personal'
          OR (a.scope_kind = 'space' AND a.scope_key IS NOT NULL AND TRIM(a.scope_key) <> '')
          OR (
              a.scope_kind IS NULL
              AND i.kind IN ('user_fact', 'preference', 'goal')
              AND OLD.explorer_root IS NULL
              AND OLD.program_id IS NULL
              AND OLD.review_id IS NULL
              AND TRIM(OLD.space_id) <> ''
          )
      );
END;

-- Track remote revision/tombstone ownership and origin on spoke pull mappings
-- so local forgets/corrections are never undone and scope-revocation pruning
-- never touches locally authored `spoke_forwarded` memories.
ALTER TABLE hub_pulled_memories ADD COLUMN last_remote_updated_at TEXT;
ALTER TABLE hub_pulled_memories ADD COLUMN tombstoned_by_hub INTEGER NOT NULL DEFAULT 0;
ALTER TABLE hub_pulled_memories ADD COLUMN origin TEXT NOT NULL DEFAULT 'hub'
    CHECK (origin IN ('hub', 'spoke_forwarded'));
ALTER TABLE hub_pulled_memories ADD COLUMN remote_scope_kind TEXT NOT NULL DEFAULT 'space'
    CHECK (remote_scope_kind IN ('personal', 'space'));
ALTER TABLE hub_pulled_memories ADD COLUMN remote_vault_id TEXT;

-- Explicit opt-in for plain `http://` to non-loopback hubs (trusted LAN / proxy).
ALTER TABLE hub_spoke_settings ADD COLUMN allow_insecure_http INTEGER NOT NULL DEFAULT 0;
