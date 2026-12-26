-- Recreate the hub memory tombstone BEFORE DELETE triggers so hard-deleting
-- an item or conversation after raising a space's sensitivity (e.g.
-- `personal -> restricted`) or moving a conversation preserves any existing
-- lower-ranked (more permissive) `source_sensitivity` instead of clobbering it
-- via `INSERT OR REPLACE` without `source_sensitivity`.
--
-- Without this fix, `INSERT OR REPLACE` dropped the previously recorded
-- `'personal'` `source_sensitivity`, causing `trg_hub_sync_seq_tombstones_ai`
-- to backfill the space's current `'restricted'` sensitivity and permanently
-- hide the deletion tombstone from `personal`-ceiling spokes.

DROP TRIGGER IF EXISTS trg_hub_memory_tombstone_on_item_delete;
DROP TRIGGER IF EXISTS trg_hub_memory_tombstone_on_conv_delete;

CREATE TRIGGER trg_hub_memory_tombstone_on_item_delete
BEFORE DELETE ON conversation_memory_items
BEGIN
    INSERT INTO hub_memory_tombstones
        (item_id, scope_kind, scope_key, source_space_id, source_sensitivity,
         origin_client_id, origin_operation_id, tombstoned_at)
    SELECT
        OLD.id,
        CASE WHEN a.scope_kind = 'personal' THEN 'personal' ELSE 'space' END,
        CASE
            WHEN a.scope_kind = 'personal' THEN ''
            WHEN a.scope_kind = 'space' THEN TRIM(a.scope_key)
            ELSE TRIM(c.space_id)
        END,
        c.space_id,
        (SELECT cs.sensitivity FROM conversation_spaces cs WHERE cs.id = c.space_id),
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
      )
    ON CONFLICT(item_id, scope_kind, scope_key) DO UPDATE SET
        source_space_id = COALESCE(excluded.source_space_id, hub_memory_tombstones.source_space_id),
        source_sensitivity = CASE
            WHEN hub_memory_tombstones.source_sensitivity IS NULL THEN excluded.source_sensitivity
            WHEN excluded.source_sensitivity IS NULL THEN hub_memory_tombstones.source_sensitivity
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

CREATE TRIGGER trg_hub_memory_tombstone_on_conv_delete
BEFORE DELETE ON conversations
BEGIN
    INSERT INTO hub_memory_tombstones
        (item_id, scope_kind, scope_key, source_space_id, source_sensitivity,
         origin_client_id, origin_operation_id, tombstoned_at)
    SELECT
        i.id,
        CASE WHEN a.scope_kind = 'personal' THEN 'personal' ELSE 'space' END,
        CASE
            WHEN a.scope_kind = 'personal' THEN ''
            WHEN a.scope_kind = 'space' THEN TRIM(a.scope_key)
            ELSE TRIM(OLD.space_id)
        END,
        OLD.space_id,
        (SELECT cs.sensitivity FROM conversation_spaces cs WHERE cs.id = OLD.space_id),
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
      )
    ON CONFLICT(item_id, scope_kind, scope_key) DO UPDATE SET
        source_space_id = COALESCE(excluded.source_space_id, hub_memory_tombstones.source_space_id),
        source_sensitivity = CASE
            WHEN hub_memory_tombstones.source_sensitivity IS NULL THEN excluded.source_sensitivity
            WHEN excluded.source_sensitivity IS NULL THEN hub_memory_tombstones.source_sensitivity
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
