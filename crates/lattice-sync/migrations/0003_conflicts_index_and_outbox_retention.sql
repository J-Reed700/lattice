-- Align pending-conflict listing index with `ORDER BY created_at ASC, id ASC`
-- so PostgreSQL serves `PENDING_CONFLICTS_SQL` in index order without sorting.
DROP INDEX IF EXISTS idx_conflicts_user_status;
CREATE INDEX idx_conflicts_user_status
    ON conflicts (user_id, status, created_at ASC, id ASC);

-- Support retention sweeps over aged and published outbox rows.
CREATE INDEX IF NOT EXISTS idx_outbox_created_at
    ON outbox (created_at);
