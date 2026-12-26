-- Memory Hub sync_seq space-delete trigger, tombstone retention floor,
-- hot foreign-key indexes, and orphaned `web_assets` table cleanup.

-- 1. SQLite `ON DELETE CASCADE` on `document_space_memberships(space_id)` does
-- not fire `AFTER DELETE` triggers on the child table. Bump `sync_seq` on all
-- member documents BEFORE the space is deleted so deleting a `restricted` space
-- makes multi-space documents in granted vaults visible to incremental spokes.
CREATE TRIGGER IF NOT EXISTS trg_hub_sync_seq_spaces_bd
BEFORE DELETE ON conversation_spaces
BEGIN
    UPDATE hub_scope_state SET sync_seq = sync_seq + 1 WHERE id = 1;
    UPDATE documents
    SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1)
    WHERE id IN (
        SELECT document_id
        FROM document_space_memberships
        WHERE space_id = OLD.id
    );
END;

-- 2. Track the lowest retained `sync_seq` across `hub_memory_tombstones` after
-- retention sweeps so spokes presenting an older cursor receive `InvalidCursor`
-- and trigger a full resync safely instead of silently missing pruned tombstones.
ALTER TABLE hub_scope_state
    ADD COLUMN min_retained_sync_seq INTEGER NOT NULL DEFAULT 0;

-- 3. Index the hottest unindexed foreign-key columns (used by `ON DELETE CASCADE`
-- / `SET NULL` maintenance and frequent joins).
CREATE INDEX IF NOT EXISTS idx_conversation_memory_items_superseded_by
    ON conversation_memory_items(superseded_by);

CREATE INDEX IF NOT EXISTS idx_learning_lesson_reviews_job_id
    ON learning_lesson_reviews(job_id);

CREATE INDEX IF NOT EXISTS idx_conversations_lesson_id
    ON conversations(lesson_id);

CREATE INDEX IF NOT EXISTS idx_explorer_folders_last_thread_id
    ON explorer_folders(last_thread_id);

CREATE INDEX IF NOT EXISTS idx_explorer_folders_space_id
    ON explorer_folders(space_id);

CREATE INDEX IF NOT EXISTS idx_custom_collections_parent_id
    ON custom_collections(parent_id);

CREATE INDEX IF NOT EXISTS idx_content_edits_reverts_edit_id
    ON content_edits(reverts_edit_id);

CREATE INDEX IF NOT EXISTS idx_tutor_card_askings_card_id
    ON tutor_card_askings(card_id);

-- 4. Drop orphaned `web_assets` table (unreferenced in application code;
-- dropping the table also drops its `idx_web_assets_*` indexes).
DROP TABLE IF EXISTS web_assets;
