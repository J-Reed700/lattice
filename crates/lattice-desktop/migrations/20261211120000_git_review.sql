-- Reviews of a repository's changes (docs/design/2026-12-11-review.md).
CREATE TABLE IF NOT EXISTS git_reviews (
    id TEXT PRIMARY KEY NOT NULL,
    root TEXT,                          -- canonical worktree root; NULL for a change
                                        -- request reviewed without a clone (§11.8)
    title TEXT NOT NULL,
    comparison_json TEXT NOT NULL,      -- ComparisonSpec as asked
    state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'done')),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_git_reviews_root ON git_reviews(root, updated_at DESC);

-- Each resolution of a review's comparison. The latest is the one shown.
CREATE TABLE IF NOT EXISTS git_review_snapshots (
    id TEXT PRIMARY KEY NOT NULL,
    review_id TEXT NOT NULL REFERENCES git_reviews(id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL,
    base_commit TEXT,                   -- NULL for the empty tree
    merge_base TEXT,                    -- when the comparison used one
    head_kind TEXT NOT NULL CHECK (head_kind IN ('commit', 'index', 'worktree')),
    head_commit TEXT,                   -- for 'commit'; HEAD at the time otherwise
    source TEXT NOT NULL DEFAULT 'local' CHECK (source IN ('local', 'forge')),  -- §11.4
    fingerprint TEXT NOT NULL,
    truncated INTEGER NOT NULL DEFAULT 0 CHECK (truncated IN (0, 1)),
    created_at INTEGER NOT NULL,
    UNIQUE (review_id, sequence)
);

-- The changed files a snapshot showed.
CREATE TABLE IF NOT EXISTS git_review_files (
    snapshot_id TEXT NOT NULL REFERENCES git_review_snapshots(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    old_path TEXT,
    status TEXT NOT NULL,               -- added|modified|deleted|renamed|copied|type_changed|submodule
    similarity INTEGER,
    old_blob TEXT, new_blob TEXT,
    old_mode TEXT, new_mode TEXT,
    old_size INTEGER, new_size INTEGER,
    added INTEGER, removed INTEGER,     -- NULL until computed
    binary INTEGER NOT NULL DEFAULT 0,
    generated TEXT,                     -- GeneratedReason, NULL when not generated
    whitespace_only INTEGER,            -- NULL until computed
    position INTEGER NOT NULL,          -- tree order
    PRIMARY KEY (snapshot_id, path)
);

CREATE TABLE IF NOT EXISTS git_review_discussions (
    id TEXT PRIMARY KEY NOT NULL,
    review_id TEXT NOT NULL REFERENCES git_reviews(id) ON DELETE CASCADE,
    snapshot_id TEXT NOT NULL REFERENCES git_review_snapshots(id),  -- where it is anchored now
    path TEXT NOT NULL,
    side TEXT NOT NULL CHECK (side IN ('base', 'head')),
    start_line INTEGER NOT NULL,
    line_count INTEGER NOT NULL CHECK (line_count >= 1),
    anchor_json TEXT NOT NULL,          -- domain Anchor: blob, text, context
    anchor_status TEXT NOT NULL DEFAULT 'current'
        CHECK (anchor_status IN ('current', 'moved', 'outdated', 'file_gone')),
    state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'resolved')),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_git_review_discussions_file
    ON git_review_discussions(review_id, path, start_line);

CREATE TABLE IF NOT EXISTS git_review_comments (
    id TEXT PRIMARY KEY NOT NULL,
    discussion_id TEXT NOT NULL REFERENCES git_review_discussions(id) ON DELETE CASCADE,
    author TEXT NOT NULL CHECK (author IN ('user', 'assistant', 'forge')),  -- forge: §11.6
    kind TEXT NOT NULL CHECK (kind IN ('comment', 'question', 'must_fix', 'nit', 'praise')),
    body TEXT NOT NULL,                 -- Markdown
    suggestion TEXT,                    -- replacement for the anchored lines
    status TEXT NOT NULL CHECK (status IN ('draft', 'posted')),
    conversation_id TEXT REFERENCES conversations(id) ON DELETE SET NULL,  -- the chat that drafted it
    message_id TEXT,                    -- the assistant message that drafted it
    sent_at INTEGER,                    -- last included in a handoff
    created_at INTEGER NOT NULL,
    edited_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_git_review_comments_discussion
    ON git_review_comments(discussion_id, created_at);

CREATE TABLE IF NOT EXISTS git_review_marks (
    review_id TEXT NOT NULL REFERENCES git_reviews(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    viewed_blob TEXT NOT NULL,
    viewed_at INTEGER NOT NULL,
    PRIMARY KEY (review_id, path)
);

-- Text of index or worktree versions that git does not keep, held only
-- while an anchor or a later round's interdiff needs them.
CREATE TABLE IF NOT EXISTS git_review_kept_blobs (
    review_id TEXT NOT NULL REFERENCES git_reviews(id) ON DELETE CASCADE,
    blob TEXT NOT NULL,
    text TEXT NOT NULL,
    size INTEGER NOT NULL,
    kept_at INTEGER NOT NULL,
    PRIMARY KEY (review_id, blob)
);

CREATE TABLE IF NOT EXISTS git_review_presets (
    id TEXT PRIMARY KEY NOT NULL,
    root TEXT,                          -- NULL: every repository
    name TEXT NOT NULL,
    filter_json TEXT NOT NULL,
    position INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS git_review_repositories (
    root TEXT PRIMARY KEY NOT NULL,
    default_base TEXT,                  -- overrides the detected default branch
    generated_globs_json TEXT NOT NULL DEFAULT '[]',
    last_preset_id TEXT REFERENCES git_review_presets(id) ON DELETE SET NULL,
    updated_at INTEGER NOT NULL
);

ALTER TABLE conversations ADD COLUMN review_id TEXT
    REFERENCES git_reviews(id) ON DELETE SET NULL;
CREATE INDEX IF NOT EXISTS idx_conversations_review_id ON conversations(review_id);
