-- Persisted learner-requested deep dives per lesson block.
-- Stored in a child table so saving a deep dive never mutates `learning_blocks`
-- or bumps `learning_programs.content_revision`.
-- `section_sha256` is the hash of the title and verified text of the section
-- the deep dive was written from; a deep dive is read only while its section
-- still hashes to it.
CREATE TABLE learning_block_deep_dives (
  lesson_id TEXT NOT NULL,
  ordinal INTEGER NOT NULL,
  content TEXT NOT NULL,
  source_ids_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(source_ids_json)),
  section_sha256 TEXT NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY(lesson_id, ordinal),
  FOREIGN KEY(lesson_id, ordinal) REFERENCES learning_blocks(lesson_id, ordinal) ON DELETE CASCADE
);
