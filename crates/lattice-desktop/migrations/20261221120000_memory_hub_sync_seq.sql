-- Replace fragile text-timestamp sync pagination with a monotonic integer
-- `sync_seq` counter driven by SQLite write-transaction triggers.
--
-- Eliminates:
-- 1. Mixed timestamp format ordering bugs (`T` vs space on the same day, e.g.
--    `2026-12-21T08:40:00.000Z` vs SQLite `CURRENT_TIMESTAMP` `2026-12-21 08:41:00`).
-- 2. Commit-order races when timestamps were sampled before acquiring the write lock.
-- 3. Missed visibility transitions when documents leave restricted spaces, when
--    ungranted or source spaces lower sensitivity, when conversations move spaces
--    or become ready, or when `default_vault_sensitivity` / `read_ceiling` changes.

DROP TRIGGER IF EXISTS trg_hub_doc_space_touch_updated_at;

ALTER TABLE hub_scope_state ADD COLUMN default_sensitivity TEXT;

ALTER TABLE documents ADD COLUMN sync_seq INTEGER NOT NULL DEFAULT 0;
ALTER TABLE conversation_memory_items ADD COLUMN sync_seq INTEGER NOT NULL DEFAULT 0;
ALTER TABLE hub_memory_tombstones ADD COLUMN sync_seq INTEGER NOT NULL DEFAULT 0;

UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
UPDATE documents
SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
WHERE sync_seq = 0;
UPDATE conversation_memory_items
SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
WHERE sync_seq = 0;
UPDATE hub_memory_tombstones
SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
WHERE sync_seq = 0;

CREATE INDEX IF NOT EXISTS idx_documents_sync_seq
    ON documents(sync_seq, id);
CREATE INDEX IF NOT EXISTS idx_memory_items_sync_seq
    ON conversation_memory_items(sync_seq, id);
CREATE INDEX IF NOT EXISTS idx_hub_memory_tombstones_sync_seq
    ON hub_memory_tombstones(sync_seq, item_id);

-- Document lifecycle & metadata triggers (column-targeted to avoid self-recursion).
CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_documents_ai
AFTER INSERT ON documents
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
    UPDATE documents
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE id = NEW.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_documents_au
AFTER UPDATE OF checksum, file_name, mime_type, canonical_url, size_bytes, owner_conversation_id, status ON documents
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
    UPDATE documents
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE id = NEW.id;
END;

-- Space membership transitions (adding, removing from a restricted space, or moving).
CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memberships_ai
AFTER INSERT ON document_space_memberships
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
    UPDATE documents
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE id = NEW.document_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memberships_ad
AFTER DELETE ON document_space_memberships
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
    UPDATE documents
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE id = OLD.document_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memberships_au
AFTER UPDATE ON document_space_memberships
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
    UPDATE documents
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE id IN (OLD.document_id, NEW.document_id);
END;

-- Space sensitivity / name changes affect all documents in that space AND all
-- memories scoped to or originating from that space (including personal
-- memories gated by their source conversation's space sensitivity).
CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_spaces_au
AFTER UPDATE OF sensitivity, name ON conversation_spaces
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
    UPDATE documents
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE id IN (SELECT document_id FROM document_space_memberships WHERE space_id = NEW.id);
    UPDATE conversation_memory_items
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE conversation_id IN (SELECT id FROM conversations WHERE space_id = NEW.id)
       OR id IN (
           SELECT item_id FROM conversation_memory_attributes
           WHERE scope_kind = 'space' AND scope_key = NEW.id
       );
    UPDATE hub_memory_tombstones
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE (scope_kind = 'space' AND scope_key = NEW.id)
       OR (scope_kind = 'personal' AND source_space_id = NEW.id);
END;

-- Raising a client's read ceiling can expose unfiled documents whose
-- `default_sensitivity` now falls within the ceiling even if no vault changed.
CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_grants_au_ceiling
AFTER UPDATE OF read_ceiling ON hub_grants
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
    UPDATE documents
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE owner_conversation_id IS NULL
      AND NOT EXISTS (
          SELECT 1 FROM document_space_memberships m WHERE m.document_id = documents.id
      );
END;

-- Memory item, attribute, readiness, conversation-move, and tombstone triggers.
CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memory_items_ai
AFTER INSERT ON conversation_memory_items
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
    UPDATE conversation_memory_items
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE id = NEW.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memory_items_au
AFTER UPDATE OF kind, label, state, updated_at ON conversation_memory_items
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
    UPDATE conversation_memory_items
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE id = NEW.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memory_attrs_ai
AFTER INSERT ON conversation_memory_attributes
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
    UPDATE conversation_memory_items
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE id = NEW.item_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memory_attrs_au
AFTER UPDATE OF scope_kind, scope_key, valid_from, valid_until, verified_at, forgotten ON conversation_memory_attributes
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
    UPDATE conversation_memory_items
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE id = NEW.item_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memory_state_ai
AFTER INSERT ON conversation_memory_state
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
    UPDATE conversation_memory_items
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE conversation_id = NEW.conversation_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memory_state_au
AFTER UPDATE OF validity ON conversation_memory_state
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
    UPDATE conversation_memory_items
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE conversation_id = NEW.conversation_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_conversations_au
AFTER UPDATE OF space_id, explorer_root, program_id, review_id ON conversations
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
    UPDATE conversation_memory_items
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE conversation_id = NEW.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_tombstones_ai
AFTER INSERT ON hub_memory_tombstones
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
    UPDATE hub_memory_tombstones
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE item_id = NEW.item_id
      AND scope_kind = NEW.scope_kind
      AND scope_key = NEW.scope_key;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_tombstones_au
AFTER UPDATE OF tombstoned_at, scope_kind, scope_key, source_space_id ON hub_memory_tombstones
BEGIN
    UPDATE hub_scope_state SET generation = generation + 1 WHERE id = 1;
    UPDATE hub_memory_tombstones
    SET sync_seq = (SELECT generation FROM hub_scope_state WHERE id = 1)
    WHERE item_id = NEW.item_id
      AND scope_kind = NEW.scope_kind
      AND scope_key = NEW.scope_key;
END;
