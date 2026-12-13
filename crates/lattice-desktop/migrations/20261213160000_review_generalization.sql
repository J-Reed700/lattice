-- Domain-agnostic Review: per-review lens configuration and saved reusable lenses.
-- Existing rows get lens_json = NULL, which decodes to the default Auto lens.
ALTER TABLE git_reviews ADD COLUMN lens_json TEXT;

CREATE TABLE IF NOT EXISTS review_lenses (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('auto', 'general', 'code', 'editorial', 'research', 'contract', 'custom')),
    rubric TEXT NOT NULL DEFAULT '',
    position INTEGER NOT NULL DEFAULT 0 CHECK (position >= 0),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
