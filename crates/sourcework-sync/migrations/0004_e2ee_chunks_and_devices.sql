-- Additive migration for Sync v2:
-- 1. Per-user monotonic high-watermark counter table (`user_sync_sequences`)
--    eliminating redundant `SELECT MAX(seq)` scans on `document_ops`.
-- 2. Optional opaque zero-knowledge E2EE envelope columns on `document_heads`,
--    `document_ops`, and `conflicts` (100% backwards-compatible with existing
--    plaintext rows during rollout).
-- 3. Content-addressed encrypted chunk store (`encrypted_chunks`) scoped per user.
-- 4. Per-device hashed bearer credentials & instant revocation (`sync_devices`).

CREATE TABLE IF NOT EXISTS user_sync_sequences (
    user_id BIGINT PRIMARY KEY,
    next_seq BIGINT NOT NULL DEFAULT 0,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

INSERT INTO user_sync_sequences (user_id, next_seq)
SELECT user_id, COALESCE(MAX(seq), 0)
FROM document_ops
GROUP BY user_id
ON CONFLICT (user_id) DO UPDATE
SET next_seq = GREATEST(user_sync_sequences.next_seq, EXCLUDED.next_seq),
    updated_at = NOW();

ALTER TABLE document_heads
    ADD COLUMN IF NOT EXISTS ciphertext BYTEA,
    ADD COLUMN IF NOT EXISTS nonce BYTEA,
    ADD COLUMN IF NOT EXISTS key_epoch INT,
    ADD COLUMN IF NOT EXISTS aad_version SMALLINT,
    ADD COLUMN IF NOT EXISTS chunk_refs JSONB;

ALTER TABLE document_ops
    ADD COLUMN IF NOT EXISTS ciphertext BYTEA,
    ADD COLUMN IF NOT EXISTS nonce BYTEA,
    ADD COLUMN IF NOT EXISTS key_epoch INT,
    ADD COLUMN IF NOT EXISTS aad_version SMALLINT,
    ADD COLUMN IF NOT EXISTS chunk_refs JSONB;

ALTER TABLE conflicts
    ADD COLUMN IF NOT EXISTS ciphertext BYTEA,
    ADD COLUMN IF NOT EXISTS nonce BYTEA,
    ADD COLUMN IF NOT EXISTS key_epoch INT,
    ADD COLUMN IF NOT EXISTS aad_version SMALLINT,
    ADD COLUMN IF NOT EXISTS chunk_refs JSONB;

CREATE TABLE IF NOT EXISTS encrypted_chunks (
    user_id BIGINT NOT NULL,
    chunk_hash VARCHAR(64) NOT NULL,
    ciphertext BYTEA NOT NULL,
    byte_len INT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (user_id, chunk_hash),
    CONSTRAINT chk_encrypted_chunks_hash_hex
        CHECK (chunk_hash ~ '^[0-9a-f]{64}$'),
    CONSTRAINT chk_encrypted_chunks_byte_len
        CHECK (byte_len > 0 AND byte_len = octet_length(ciphertext))
);

CREATE TABLE IF NOT EXISTS sync_devices (
    device_id UUID PRIMARY KEY,
    user_id BIGINT NOT NULL,
    token_hash VARCHAR(64) NOT NULL UNIQUE,
    public_key TEXT,
    revoked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT chk_sync_devices_token_hash_hex
        CHECK (token_hash ~ '^[0-9a-f]{64}$')
);

CREATE INDEX IF NOT EXISTS idx_sync_devices_user_active
    ON sync_devices (user_id, revoked_at);
