-- Memory Hub P3.5: resumable hub -> local pull sync state and relational
-- memory idempotency ledger (docs/design/2026-12-20-memory-hub.md §10).

CREATE TABLE IF NOT EXISTS hub_pull_sync_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    hub_url TEXT,
    hub_instance_id TEXT,
    state TEXT NOT NULL DEFAULT 'idle'
        CHECK (state IN ('idle', 'running', 'completed', 'failed')),
    doc_cursor TEXT,
    docs_complete INTEGER NOT NULL DEFAULT 0 CHECK (docs_complete IN (0, 1)),
    memory_cursor TEXT,
    memories_complete INTEGER NOT NULL DEFAULT 0 CHECK (memories_complete IN (0, 1)),
    disconnect_on_complete INTEGER NOT NULL DEFAULT 0 CHECK (disconnect_on_complete IN (0, 1)),
    docs_synced INTEGER NOT NULL DEFAULT 0 CHECK (docs_synced >= 0),
    docs_deduped INTEGER NOT NULL DEFAULT 0 CHECK (docs_deduped >= 0),
    memories_synced INTEGER NOT NULL DEFAULT 0 CHECK (memories_synced >= 0),
    memories_deduped INTEGER NOT NULL DEFAULT 0 CHECK (memories_deduped >= 0),
    last_error TEXT,
    started_at TEXT,
    updated_at TEXT NOT NULL,
    completed_at TEXT
) STRICT;

INSERT OR IGNORE INTO hub_pull_sync_state (
    id, state, docs_complete, memories_complete, disconnect_on_complete,
    docs_synced, docs_deduped, memories_synced, memories_deduped, updated_at
) VALUES (
    1, 'idle', 0, 0, 0, 0, 0, 0, 0, '1970-01-01T00:00:00Z'
);

-- Relational idempotency ledger mapping each (hub_instance_id, remote_memory_id)
-- to its local `conversation_memory_items.id`, so replays and remote revisions
-- update in place with zero duplicate rows.
CREATE TABLE IF NOT EXISTS hub_pulled_memories (
    hub_instance_id TEXT NOT NULL,
    remote_memory_id TEXT NOT NULL,
    local_memory_id TEXT NOT NULL REFERENCES conversation_memory_items(id) ON DELETE CASCADE,
    last_synced_at TEXT NOT NULL,
    PRIMARY KEY (hub_instance_id, remote_memory_id)
) STRICT;

CREATE INDEX IF NOT EXISTS idx_hub_pulled_memories_local
    ON hub_pulled_memories(local_memory_id);
