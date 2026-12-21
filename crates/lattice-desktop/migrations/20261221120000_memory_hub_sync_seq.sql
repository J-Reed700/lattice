-- Replace fragile text-timestamp sync pagination with a monotonic integer
-- `sync_seq` counter driven by SQLite write-transaction triggers, separate from
-- `hub_scope_state.generation` (which invalidates the hub search filter cache).
--
-- Eliminates:
-- 1. Mixed timestamp format ordering bugs (`T` vs space on the same day, e.g.
--    `2026-12-21T08:40:00.000Z` vs SQLite `CURRENT_TIMESTAMP` `2026-12-21 08:41:00`).
-- 2. Commit-order races when timestamps were sampled before acquiring the write lock.
-- 3. Missed visibility transitions when documents leave restricted spaces, when
--    ungranted or source spaces change sensitivity, when conversations move spaces
--    or become non-space chats, or when `default_vault_sensitivity` changes.
-- 4. Unnecessary search-cache invalidations on memory writes, status updates,
--    and conversation moves (`sync_seq` has its own counter column).

DROP TRIGGER IF EXISTS trg_hub_doc_space_touch_updated_at;

ALTER TABLE hub_scope_state ADD COLUMN default_sensitivity TEXT;
ALTER TABLE hub_scope_state ADD COLUMN sync_seq INTEGER NOT NULL DEFAULT 0;

ALTER TABLE documents ADD COLUMN sync_seq INTEGER NOT NULL DEFAULT 0;
ALTER TABLE conversation_memory_items ADD COLUMN sync_seq INTEGER NOT NULL DEFAULT 0;
ALTER TABLE hub_memory_tombstones ADD COLUMN sync_seq INTEGER NOT NULL DEFAULT 0;
ALTER TABLE hub_memory_tombstones ADD COLUMN source_sensitivity TEXT;

UPDATE hub_memory_tombstones
SET source_sensitivity = (
    SELECT cs.sensitivity FROM conversation_spaces cs
    WHERE cs.id = hub_memory_tombstones.source_space_id
)
WHERE source_sensitivity IS NULL AND source_space_id IS NOT NULL;

UPDATE hub_scope_state SET sync_seq = sync_seq + 1 WHERE id = 1;
UPDATE documents
SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
WHERE sync_seq = 0;
UPDATE conversation_memory_items
SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
WHERE sync_seq = 0;
UPDATE hub_memory_tombstones
SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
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
    UPDATE hub_scope_state SET sync_seq = sync_seq + 1 WHERE id = 1;
    UPDATE documents
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
    WHERE id = NEW.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_documents_au
AFTER UPDATE OF checksum, file_name, mime_type, canonical_url, size_bytes, owner_conversation_id, status ON documents
BEGIN
    UPDATE hub_scope_state SET sync_seq = sync_seq + 1 WHERE id = 1;
    UPDATE documents
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
    WHERE id = NEW.id;
END;

-- Space membership transitions (adding, removing from a restricted space, or moving).
CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memberships_ai
AFTER INSERT ON document_space_memberships
BEGIN
    UPDATE hub_scope_state SET sync_seq = sync_seq + 1 WHERE id = 1;
    UPDATE documents
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
    WHERE id = NEW.document_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memberships_ad
AFTER DELETE ON document_space_memberships
BEGIN
    UPDATE hub_scope_state SET sync_seq = sync_seq + 1 WHERE id = 1;
    UPDATE documents
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
    WHERE id = OLD.document_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memberships_au
AFTER UPDATE ON document_space_memberships
BEGIN
    UPDATE hub_scope_state SET sync_seq = sync_seq + 1 WHERE id = 1;
    UPDATE documents
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
    WHERE id IN (OLD.document_id, NEW.document_id);
END;

-- Space sensitivity / name changes affect all documents in that space AND all
-- memories scoped to or originating from that space (including personal
-- memories gated by their source conversation's space sensitivity).
CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_spaces_au
AFTER UPDATE OF sensitivity, name ON conversation_spaces
BEGIN
    UPDATE hub_scope_state SET sync_seq = sync_seq + 1 WHERE id = 1;
    UPDATE documents
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
    WHERE id IN (SELECT document_id FROM document_space_memberships WHERE space_id = NEW.id);
    UPDATE conversation_memory_items
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
    WHERE conversation_id IN (SELECT id FROM conversations WHERE space_id = NEW.id)
       OR id IN (
           SELECT item_id FROM conversation_memory_attributes
           WHERE scope_kind = 'space' AND scope_key = NEW.id
       );
    UPDATE hub_memory_tombstones
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
    WHERE (scope_kind = 'space' AND scope_key = NEW.id)
       OR (scope_kind = 'personal' AND source_space_id = NEW.id);
END;

-- Raising a space's sensitivity can hide `personal` memories whose source
-- conversation lives in that space without changing any client's
-- `accessible_vaults` (especially when the space is ungranted). Record a
-- tombstone with `source_sensitivity = OLD.sensitivity` (preserving any lower
-- prior rank) so every spoke that could previously see the memory prunes it,
-- while clients with a lower ceiling than `OLD.sensitivity` never learn of it.
CREATE TRIGGER IF NOT EXISTS trg_hub_memory_tombstone_on_space_sensitivity_raise
AFTER UPDATE OF sensitivity ON conversation_spaces
WHEN (
    CASE NEW.sensitivity
        WHEN 'public' THEN 0
        WHEN 'personal' THEN 1
        WHEN 'sensitive' THEN 2
        WHEN 'restricted' THEN 3
        ELSE 3
    END
    >
    CASE OLD.sensitivity
        WHEN 'public' THEN 0
        WHEN 'personal' THEN 1
        WHEN 'sensitive' THEN 2
        WHEN 'restricted' THEN 3
        ELSE 3
    END
)
BEGIN
    INSERT INTO hub_memory_tombstones
        (item_id, scope_kind, scope_key, source_space_id, source_sensitivity,
         origin_client_id, origin_operation_id, tombstoned_at)
    SELECT
        i.id,
        'personal',
        '',
        NEW.id,
        OLD.sensitivity,
        o.client_id,
        o.operation_id,
        strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
    FROM conversation_memory_items i
    JOIN conversations c ON c.id = i.conversation_id
    JOIN conversation_memory_attributes a ON a.item_id = i.id
    LEFT JOIN hub_memory_origins o ON o.item_id = i.id
    WHERE c.space_id = NEW.id
      AND a.scope_kind = 'personal'
      AND COALESCE(a.forgotten, 0) = 0
    ON CONFLICT(item_id, scope_kind, scope_key) DO UPDATE SET
        source_space_id = excluded.source_space_id,
        source_sensitivity = CASE
            WHEN hub_memory_tombstones.source_sensitivity IS NULL THEN excluded.source_sensitivity
            WHEN (
                CASE excluded.source_sensitivity
                    WHEN 'public' THEN 0
                    WHEN 'personal' THEN 1
                    WHEN 'sensitive' THEN 2
                    WHEN 'restricted' THEN 3
                    ELSE 3
                END
                <
                CASE hub_memory_tombstones.source_sensitivity
                    WHEN 'public' THEN 0
                    WHEN 'personal' THEN 1
                    WHEN 'sensitive' THEN 2
                    WHEN 'restricted' THEN 3
                    ELSE 3
                END
            ) THEN excluded.source_sensitivity
            ELSE hub_memory_tombstones.source_sensitivity
        END,
        origin_client_id = COALESCE(excluded.origin_client_id, hub_memory_tombstones.origin_client_id),
        origin_operation_id = COALESCE(excluded.origin_operation_id, hub_memory_tombstones.origin_operation_id),
        tombstoned_at = excluded.tombstoned_at;
END;

-- Memory item, attribute, readiness, conversation-move, and tombstone triggers.
CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memory_items_ai
AFTER INSERT ON conversation_memory_items
BEGIN
    UPDATE hub_scope_state SET sync_seq = sync_seq + 1 WHERE id = 1;
    UPDATE conversation_memory_items
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
    WHERE id = NEW.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memory_items_au
AFTER UPDATE OF kind, label, state, updated_at ON conversation_memory_items
BEGIN
    UPDATE hub_scope_state SET sync_seq = sync_seq + 1 WHERE id = 1;
    UPDATE conversation_memory_items
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
    WHERE id = NEW.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memory_attrs_ai
AFTER INSERT ON conversation_memory_attributes
BEGIN
    UPDATE hub_scope_state SET sync_seq = sync_seq + 1 WHERE id = 1;
    UPDATE conversation_memory_items
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
    WHERE id = NEW.item_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memory_attrs_au
AFTER UPDATE OF scope_kind, scope_key, valid_from, valid_until, verified_at, forgotten ON conversation_memory_attributes
BEGIN
    UPDATE hub_scope_state SET sync_seq = sync_seq + 1 WHERE id = 1;
    UPDATE conversation_memory_items
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
    WHERE id = NEW.item_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memory_state_ai
AFTER INSERT ON conversation_memory_state
BEGIN
    UPDATE hub_scope_state SET sync_seq = sync_seq + 1 WHERE id = 1;
    UPDATE conversation_memory_items
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
    WHERE conversation_id = NEW.conversation_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_memory_state_au
AFTER UPDATE OF validity ON conversation_memory_state
BEGIN
    UPDATE hub_scope_state SET sync_seq = sync_seq + 1 WHERE id = 1;
    UPDATE conversation_memory_items
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
    WHERE conversation_id = NEW.conversation_id;
END;

-- Moving a conversation to another space or converting it to an explorer/
-- course/review chat can both reveal items to new clients (handled by bumping
-- `sync_seq`) AND hide previously visible items from clients that lost access
-- (handled by recording tombstones for the old space / old source sensitivity).
CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_conversations_au
AFTER UPDATE OF space_id, explorer_root, program_id, review_id ON conversations
BEGIN
    UPDATE hub_scope_state SET sync_seq = sync_seq + 1 WHERE id = 1;
    UPDATE conversation_memory_items
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
    WHERE conversation_id = NEW.id;

    -- Implicit space memories (`a.scope_kind IS NULL`) that were visible in
    -- `OLD.space_id` when the conversation leaves `OLD.space_id` or stops being
    -- a plain space chat. Clients that still see the item in `NEW.space_id`
    -- suppress the tombstone via `NOT EXISTS (live arm)`.
    INSERT INTO hub_memory_tombstones
        (item_id, scope_kind, scope_key, source_space_id, source_sensitivity,
         origin_client_id, origin_operation_id, tombstoned_at)
    SELECT
        i.id,
        'space',
        TRIM(OLD.space_id),
        OLD.space_id,
        (SELECT cs.sensitivity FROM conversation_spaces cs WHERE cs.id = OLD.space_id),
        o.client_id,
        o.operation_id,
        strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
    FROM conversation_memory_items i
    LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id
    LEFT JOIN hub_memory_origins o ON o.item_id = i.id
    WHERE i.conversation_id = NEW.id
      AND COALESCE(a.forgotten, 0) = 0
      AND a.scope_kind IS NULL
      AND i.kind IN ('user_fact', 'preference', 'goal')
      AND OLD.explorer_root IS NULL
      AND OLD.program_id IS NULL
      AND OLD.review_id IS NULL
      AND TRIM(OLD.space_id) <> ''
      AND (
          NEW.space_id IS NOT OLD.space_id
          OR NEW.explorer_root IS NOT NULL
          OR NEW.program_id IS NOT NULL
          OR NEW.review_id IS NOT NULL
      )
    ON CONFLICT(item_id, scope_kind, scope_key) DO UPDATE SET
        source_space_id = excluded.source_space_id,
        source_sensitivity = COALESCE(excluded.source_sensitivity, hub_memory_tombstones.source_sensitivity),
        origin_client_id = COALESCE(excluded.origin_client_id, hub_memory_tombstones.origin_client_id),
        origin_operation_id = COALESCE(excluded.origin_operation_id, hub_memory_tombstones.origin_operation_id),
        tombstoned_at = excluded.tombstoned_at;

    -- Personal memories (`a.scope_kind = 'personal'`) whose source conversation
    -- moves into a strictly higher-sensitivity (or missing) space.
    INSERT INTO hub_memory_tombstones
        (item_id, scope_kind, scope_key, source_space_id, source_sensitivity,
         origin_client_id, origin_operation_id, tombstoned_at)
    SELECT
        i.id,
        'personal',
        '',
        OLD.space_id,
        cs_old.sensitivity,
        o.client_id,
        o.operation_id,
        strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
    FROM conversation_memory_items i
    JOIN conversation_memory_attributes a ON a.item_id = i.id
    JOIN conversation_spaces cs_old ON cs_old.id = OLD.space_id
    LEFT JOIN conversation_spaces cs_new ON cs_new.id = NEW.space_id
    LEFT JOIN hub_memory_origins o ON o.item_id = i.id
    WHERE i.conversation_id = NEW.id
      AND NEW.space_id IS NOT OLD.space_id
      AND a.scope_kind = 'personal'
      AND COALESCE(a.forgotten, 0) = 0
      AND (
          CASE cs_new.sensitivity
              WHEN 'public' THEN 0
              WHEN 'personal' THEN 1
              WHEN 'sensitive' THEN 2
              WHEN 'restricted' THEN 3
              ELSE 3
          END
          >
          CASE cs_old.sensitivity
              WHEN 'public' THEN 0
              WHEN 'personal' THEN 1
              WHEN 'sensitive' THEN 2
              WHEN 'restricted' THEN 3
              ELSE 3
          END
      )
    ON CONFLICT(item_id, scope_kind, scope_key) DO UPDATE SET
        source_space_id = excluded.source_space_id,
        source_sensitivity = CASE
            WHEN hub_memory_tombstones.source_sensitivity IS NULL THEN excluded.source_sensitivity
            WHEN (
                CASE excluded.source_sensitivity
                    WHEN 'public' THEN 0
                    WHEN 'personal' THEN 1
                    WHEN 'sensitive' THEN 2
                    WHEN 'restricted' THEN 3
                    ELSE 3
                END
                <
                CASE hub_memory_tombstones.source_sensitivity
                    WHEN 'public' THEN 0
                    WHEN 'personal' THEN 1
                    WHEN 'sensitive' THEN 2
                    WHEN 'restricted' THEN 3
                    ELSE 3
                END
            ) THEN excluded.source_sensitivity
            ELSE hub_memory_tombstones.source_sensitivity
        END,
        origin_client_id = COALESCE(excluded.origin_client_id, hub_memory_tombstones.origin_client_id),
        origin_operation_id = COALESCE(excluded.origin_operation_id, hub_memory_tombstones.origin_operation_id),
        tombstoned_at = excluded.tombstoned_at;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_tombstones_ai
AFTER INSERT ON hub_memory_tombstones
BEGIN
    UPDATE hub_scope_state SET sync_seq = sync_seq + 1 WHERE id = 1;
    UPDATE hub_memory_tombstones
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1),
        source_sensitivity = COALESCE(
            NEW.source_sensitivity,
            (SELECT cs.sensitivity FROM conversation_spaces cs WHERE cs.id = NEW.source_space_id)
        )
    WHERE item_id = NEW.item_id
      AND scope_kind = NEW.scope_kind
      AND scope_key = NEW.scope_key;
END;

CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_tombstones_au
AFTER UPDATE OF tombstoned_at, scope_kind, scope_key, source_space_id ON hub_memory_tombstones
BEGIN
    UPDATE hub_scope_state SET sync_seq = sync_seq + 1 WHERE id = 1;
    UPDATE hub_memory_tombstones
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
    WHERE item_id = NEW.item_id
      AND scope_kind = NEW.scope_kind
      AND scope_key = NEW.scope_key;
END;
