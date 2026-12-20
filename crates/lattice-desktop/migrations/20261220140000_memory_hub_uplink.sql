-- Memory Hub P2: staged blob uploads & spoke uplink configuration
-- (docs/design/2026-12-20-memory-hub.md §8, §10, §11).

CREATE TABLE IF NOT EXISTS hub_staged_blobs (
    client_id TEXT NOT NULL REFERENCES hub_clients(id) ON DELETE CASCADE,
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
    size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
    uploaded_at TEXT NOT NULL,
    PRIMARY KEY (client_id, sha256)
) STRICT;

CREATE INDEX IF NOT EXISTS idx_hub_staged_blobs_uploaded_at
    ON hub_staged_blobs(uploaded_at);

-- Spaces whose newly imported documents automatically enqueue `hub.uplink`
-- when this instance runs in `spoke` mode.
CREATE TABLE IF NOT EXISTS hub_uplink_spaces (
    space_id TEXT PRIMARY KEY REFERENCES conversation_spaces(id) ON DELETE CASCADE,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    updated_at TEXT NOT NULL
) STRICT;

-- Singleton instance role / spoke uplink settings stored in SQLite so P2
-- requires no breaking changes to existing Tauri/Specta settings DTOs.
CREATE TABLE IF NOT EXISTS hub_spoke_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    role TEXT NOT NULL DEFAULT 'hub' CHECK (role IN ('hub', 'spoke')),
    hub_url TEXT,
    credential_ref TEXT,
    updated_at TEXT NOT NULL
) STRICT;

INSERT OR IGNORE INTO hub_spoke_settings (id, role, hub_url, credential_ref, updated_at)
VALUES (1, 'hub', NULL, NULL, '1970-01-01T00:00:00Z');
