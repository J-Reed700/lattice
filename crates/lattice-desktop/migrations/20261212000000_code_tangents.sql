-- A tangent whose source is a range of code, not a passage of a message.
--
-- A tangent is a conversation with `tangent_parent_id` set; the passage of a
-- message that started one is `tangent_selection`. A code tangent is the same
-- conversation, and this table is what says its source is code: the lines it
-- is about, as they read when it was asked. Every tangent that exists stays
-- valid and has no row here: no row means a passage of a message.
--
-- A tangent leaves with its conversation, so deleting the thread that holds it
-- (or the tangent) deletes the row. `path` is relative to `root`, the
-- repository the lines are from; `revision` is the commit they were read at,
-- and null means the working tree. `review_id` is the review a tangent was
-- asked in. A tangent made a conversation outlives its review, which then
-- reads as none (as `conversations.review_id` does), so a `review` surface does
-- not require one.
CREATE TABLE code_tangents (
    conversation_id TEXT PRIMARY KEY NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    root TEXT NOT NULL,
    path TEXT NOT NULL,
    start_line INTEGER NOT NULL CHECK (start_line >= 1),
    line_count INTEGER NOT NULL CHECK (line_count >= 1),
    revision TEXT,
    excerpt TEXT NOT NULL,
    surface TEXT NOT NULL CHECK (surface IN ('explorer', 'review')),
    review_id TEXT REFERENCES git_reviews(id) ON DELETE SET NULL
);

-- The gutter of one file asks for exactly this: every tangent on (root, path).
CREATE INDEX idx_code_tangents_file ON code_tangents(root, path, start_line);

-- Deleting a review looks for the tangents asked in it.
CREATE INDEX idx_code_tangents_review ON code_tangents(review_id) WHERE review_id IS NOT NULL;
