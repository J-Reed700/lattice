-- Memory Hub P3: memory proposal review queue and spoke memory forwarding
-- (docs/design/2026-12-20-memory-hub.md §7.1, §10, §11).

CREATE TABLE IF NOT EXISTS hub_proposals (
    id TEXT PRIMARY KEY,
    client_id TEXT NOT NULL REFERENCES hub_clients(id) ON DELETE CASCADE,
    operation_id TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    provenance_json TEXT NOT NULL,
    evidence_trust TEXT NOT NULL CHECK (evidence_trust IN ('owner', 'client', 'untrusted')),
    state TEXT NOT NULL CHECK (state IN ('pending', 'accepted', 'rejected')),
    created_at TEXT NOT NULL,
    decided_at TEXT,
    UNIQUE (client_id, operation_id)
) STRICT;

CREATE INDEX IF NOT EXISTS idx_hub_proposals_state_created
    ON hub_proposals(state, created_at DESC, id);

ALTER TABLE hub_spoke_settings
    ADD COLUMN memory_forwarding TEXT NOT NULL DEFAULT 'off'
    CHECK (memory_forwarding IN ('off', 'propose_to_hub'));
