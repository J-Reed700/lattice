-- Review's code hosts and linked change requests (docs/design/2026-12-11-review.md
-- §11.9): the hosts a person added, the pull or merge request a review is of,
-- and what an imported thread or a published comment needs beside the first
-- migration's tables. Reading (PR 8) and publishing (PR 9) share this file.
--
-- A host's token is never here: it lives in the keychain under
-- `git-review:forge:<host>`.

CREATE TABLE IF NOT EXISTS git_review_forge_hosts (
    host TEXT PRIMARY KEY NOT NULL,             -- github.com, gitlab.example.com
    kind TEXT NOT NULL CHECK (kind IN ('github', 'gitlab')),
    api_base TEXT NOT NULL,
    web_base TEXT NOT NULL,
    aliases_json TEXT NOT NULL DEFAULT '[]',    -- SSH host aliases
    username TEXT,                              -- from whoami
    read_only INTEGER NOT NULL DEFAULT 0 CHECK (read_only IN (0, 1)),
    added_at INTEGER NOT NULL,
    verified_at INTEGER
);

CREATE TABLE IF NOT EXISTS git_review_change_requests (
    review_id TEXT PRIMARY KEY NOT NULL REFERENCES git_reviews(id) ON DELETE CASCADE,
    host TEXT NOT NULL REFERENCES git_review_forge_hosts(host),
    project TEXT NOT NULL,                      -- owner/repo or group/subgroup/project, lowercase
                                                -- (a forge reads a project's path without case)
    number INTEGER NOT NULL,
    last_seen_json TEXT NOT NULL,               -- the ChangeRequest last fetched
    validators_json TEXT NOT NULL DEFAULT '{}', -- ETags per endpoint, per call
    pending_review_json TEXT,                   -- forge ids of an unfinished submit
    synced_at INTEGER,
    UNIQUE (host, project, number)
);

ALTER TABLE git_review_discussions ADD COLUMN origin TEXT NOT NULL DEFAULT 'local'
    CHECK (origin IN ('local', 'forge'));
ALTER TABLE git_review_discussions ADD COLUMN forge_thread_id TEXT;
ALTER TABLE git_review_discussions ADD COLUMN forge_url TEXT;
CREATE UNIQUE INDEX IF NOT EXISTS idx_git_review_discussions_forge
    ON git_review_discussions(review_id, forge_thread_id) WHERE forge_thread_id IS NOT NULL;

ALTER TABLE git_review_comments ADD COLUMN forge_comment_id TEXT;
ALTER TABLE git_review_comments ADD COLUMN forge_author_json TEXT;
ALTER TABLE git_review_comments ADD COLUMN forge_url TEXT;          -- the comment's own address on the host
ALTER TABLE git_review_comments ADD COLUMN publish_state TEXT NOT NULL DEFAULT 'local'
    CHECK (publish_state IN ('local', 'pending', 'published', 'failed'));
ALTER TABLE git_review_comments ADD COLUMN publish_error TEXT;
-- The host's comment is in a discussion once. A sync that matched one wrongly
-- fails here instead of showing it twice.
CREATE UNIQUE INDEX IF NOT EXISTS idx_git_review_comments_forge
    ON git_review_comments(discussion_id, forge_comment_id) WHERE forge_comment_id IS NOT NULL;
