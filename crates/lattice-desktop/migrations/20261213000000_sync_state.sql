-- End-to-end encrypted multi-device sync client state.
--
-- Secrets (bearer token and E2EE passphrase) are NEVER stored in SQLite; they
-- live exclusively in the OS keyring via CredentialsPort. Only non-sensitive
-- connection metadata, public KDF salt, sequence checkpoints, pending outbox
-- entries, synced document versions, and conflict records live here.

CREATE TABLE IF NOT EXISTS sync_config (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    server_url TEXT NOT NULL,
    device_id TEXT NOT NULL,
    device_name TEXT NOT NULL,
    key_salt_b64 TEXT NOT NULL,
    registered_at TEXT,
    last_acked_seq INTEGER NOT NULL DEFAULT 0,
    server_high_watermark_seq INTEGER NOT NULL DEFAULT 0,
    last_synced_at TEXT,
    last_error TEXT,
    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS sync_documents (
    path TEXT PRIMARY KEY,
    title TEXT,
    content TEXT,
    content_hash TEXT,
    version INTEGER NOT NULL DEFAULT 0,
    deleted INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1)),
    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS sync_outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    client_op_id TEXT NOT NULL UNIQUE,
    action TEXT NOT NULL CHECK (action IN ('create', 'update', 'delete')),
    path TEXT NOT NULL,
    title TEXT,
    content TEXT,
    base_version INTEGER,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX IF NOT EXISTS idx_sync_outbox_path
    ON sync_outbox(path, id);

CREATE TABLE IF NOT EXISTS sync_conflicts (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL,
    server_version INTEGER,
    incoming_base_version INTEGER,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'resolved_local', 'resolved_remote', 'resolved_merge')),
    local_title TEXT,
    local_content TEXT,
    remote_title TEXT,
    remote_content TEXT,
    created_at TEXT NOT NULL,
    resolved_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_sync_conflicts_status
    ON sync_conflicts(status, created_at);
