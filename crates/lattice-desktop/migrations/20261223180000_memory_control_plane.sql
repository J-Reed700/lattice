-- Memory Workspace & Memory Hub Control Plane schema extensions.
--
-- 1. Marks synthetic ledger anchor conversations (`hub_inbox:*`, `manual_memory:*`)
--    explicitly so Chat conversation listings exclude them.
-- 2. Adds a keyset index on `conversation_memory_items(created_at DESC, id DESC)`
--    for unbounded global Memory Workspace browsing without OFFSET scans, and one
--    on `superseded_by` for walking a memory's history.
-- 3. Persists in-app Memory Hub HTTP host settings with a scope-generation trigger
--    on `default_vault_sensitivity` so cached vector deny-sets invalidate immediately.
-- 4. Records the scope a memory had when it was forgotten, so restoring it returns to
--    exactly that audience. An 'inherited' scope keeps the space its chat shared it
--    with, so a chat moved since then does not carry the memory to a new audience.
--    NULL means unknown (forgotten before this migration, or by
--    `trg_memory_suppression_evidence`), and such an item is restored as private.
-- 5. Records when the Hub withdrew a pulled memory, also when the user had already
--    forgotten the local copy, so a local restore cannot bring it back.

ALTER TABLE conversations
    ADD COLUMN is_system_ledger INTEGER NOT NULL DEFAULT 0
    CHECK (is_system_ledger IN (0, 1));

UPDATE conversations
SET is_system_ledger = 1
WHERE id LIKE 'hub\_inbox:%' ESCAPE '\' OR id LIKE 'manual\_memory:%' ESCAPE '\';

CREATE INDEX IF NOT EXISTS idx_memory_items_catalog
    ON conversation_memory_items(created_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_memory_items_superseded_by
    ON conversation_memory_items(superseded_by) WHERE superseded_by IS NOT NULL;

CREATE TABLE IF NOT EXISTS hub_host_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
    auto_start INTEGER NOT NULL DEFAULT 0 CHECK (auto_start IN (0, 1)),
    bind_addr TEXT NOT NULL DEFAULT '127.0.0.1:7420',
    allow_hosts_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(allow_hosts_json)),
    allow_origins_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(allow_origins_json)),
    default_vault_sensitivity TEXT NOT NULL DEFAULT 'personal'
        CHECK (default_vault_sensitivity IN ('public', 'personal', 'sensitive', 'restricted')),
    updated_at TEXT NOT NULL
) STRICT;

INSERT OR IGNORE INTO hub_host_settings (
    id, enabled, auto_start, bind_addr, allow_hosts_json, allow_origins_json,
    default_vault_sensitivity, updated_at
) VALUES (
    1, 0, 0, '127.0.0.1:7420', '[]', '[]', 'personal', '1970-01-01T00:00:00Z'
);

CREATE TRIGGER IF NOT EXISTS trg_hub_scope_host_settings_au_default_sensitivity
AFTER UPDATE OF default_vault_sensitivity ON hub_host_settings
WHEN OLD.default_vault_sensitivity IS NOT NEW.default_vault_sensitivity
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
END;

ALTER TABLE conversation_memory_attributes
    ADD COLUMN forgotten_scope_kind TEXT
    CHECK (forgotten_scope_kind IN
        ('inherited', 'conversation', 'space', 'folder', 'course', 'personal'));
ALTER TABLE conversation_memory_attributes
    ADD COLUMN forgotten_scope_key TEXT;

ALTER TABLE hub_pulled_memories
    ADD COLUMN withdrawn_by_hub INTEGER NOT NULL DEFAULT 0
    CHECK (withdrawn_by_hub IN (0, 1));

UPDATE hub_pulled_memories SET withdrawn_by_hub = 1 WHERE tombstoned_by_hub = 1;
