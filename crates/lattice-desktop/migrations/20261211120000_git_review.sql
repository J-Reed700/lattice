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
    sequence INTEGER NOT NULL CHECK (sequence >= 1),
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
    status TEXT NOT NULL CHECK (status IN
        ('added', 'modified', 'deleted', 'renamed', 'copied', 'type_changed', 'submodule')),
    similarity INTEGER CHECK (similarity IS NULL OR similarity BETWEEN 0 AND 100),
    old_blob TEXT, new_blob TEXT,
    old_mode TEXT, new_mode TEXT,       -- a side that has a blob has its mode
    old_size INTEGER CHECK (old_size IS NULL OR old_size >= 0),
    new_size INTEGER CHECK (new_size IS NULL OR new_size >= 0),
    added INTEGER CHECK (added IS NULL OR added >= 0),   -- NULL until computed
    removed INTEGER CHECK (removed IS NULL OR removed >= 0),
    binary INTEGER NOT NULL DEFAULT 0 CHECK (binary IN (0, 1)),
    generated TEXT CHECK (generated IS NULL OR generated IN
        ('attribute', 'repository_glob', 'lockfile', 'minified', 'snapshot', 'vendored')),
                                        -- GeneratedReason, NULL when not generated
    whitespace_only INTEGER CHECK (whitespace_only IS NULL OR whitespace_only IN (0, 1)),
                                        -- NULL until computed
    position INTEGER NOT NULL CHECK (position >= 0),    -- tree order
    PRIMARY KEY (snapshot_id, path),
    CHECK ((added IS NULL) = (removed IS NULL)),
    CHECK (old_blob IS NULL OR old_mode IS NOT NULL),
    CHECK (new_blob IS NULL OR new_mode IS NOT NULL)
);

CREATE TABLE IF NOT EXISTS git_review_discussions (
    id TEXT PRIMARY KEY NOT NULL,
    review_id TEXT NOT NULL REFERENCES git_reviews(id) ON DELETE CASCADE,
    -- Where it is anchored now. No ON DELETE: a round is not deleted from under
    -- its discussions; deleting the review takes both.
    snapshot_id TEXT NOT NULL REFERENCES git_review_snapshots(id),
    path TEXT NOT NULL,
    side TEXT NOT NULL CHECK (side IN ('base', 'head')),
    start_line INTEGER NOT NULL CHECK (start_line >= 1),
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
-- Deleting a review deletes its rounds, and each finds the discussions anchored to it.
CREATE INDEX IF NOT EXISTS idx_git_review_discussions_snapshot
    ON git_review_discussions(snapshot_id);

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
-- Deleting a conversation, any conversation, finds the comments it drafted.
CREATE INDEX IF NOT EXISTS idx_git_review_comments_conversation
    ON git_review_comments(conversation_id) WHERE conversation_id IS NOT NULL;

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
    size INTEGER NOT NULL CHECK (size >= 0),
    kept_at INTEGER NOT NULL,
    PRIMARY KEY (review_id, blob)
);

CREATE TABLE IF NOT EXISTS git_review_presets (
    id TEXT PRIMARY KEY NOT NULL,
    root TEXT,                          -- NULL: every repository
    name TEXT NOT NULL,
    filter_json TEXT NOT NULL,
    position INTEGER NOT NULL CHECK (position >= 0),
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
-- Deleting a preset finds the repositories that had it as their last.
CREATE INDEX IF NOT EXISTS idx_git_review_repositories_preset
    ON git_review_repositories(last_preset_id) WHERE last_preset_id IS NOT NULL;

ALTER TABLE conversations ADD COLUMN review_id TEXT
    REFERENCES git_reviews(id) ON DELETE SET NULL;
CREATE INDEX IF NOT EXISTS idx_conversations_review_id ON conversations(review_id);
