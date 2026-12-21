-- Memory Hub sync hardening:
-- 1. Persist `last_scope_fingerprint` on `hub_pull_sync_state` so any change to
--    the caller's visible scope (new vault grant, personal memory toggled on,
--    lowered space sensitivity, or re-granted vault) automatically resets
--    incremental cursors and pulls newly visible older documents & memories.
-- 2. Persist `proposal_id` on `hub_forwarded_memories` so forgetting or
--    correcting a locally forwarded memory while its hub proposal is still
--    pending withdraws/revises it instead of dropping the forget or creating
--    duplicates.
-- 3. Touch `documents.updated_at` whenever a document is linked to a space so
--    `(updated_at, id)` manifest sync immediately picks up older documents
--    added to an already-granted vault.

ALTER TABLE hub_pull_sync_state ADD COLUMN last_scope_fingerprint TEXT;
ALTER TABLE hub_forwarded_memories ADD COLUMN proposal_id TEXT;

CREATE TRIGGER IF NOT EXISTS trg_hub_doc_space_touch_updated_at
AFTER INSERT ON document_space_memberships
BEGIN
    UPDATE documents
    SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
    WHERE id = NEW.document_id;
END;
