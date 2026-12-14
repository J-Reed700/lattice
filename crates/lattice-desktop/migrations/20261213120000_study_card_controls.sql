-- Per-card suspension flag, unbounded multiple-choice index check, and
-- content-edit cleanup when an individual card is deleted.

ALTER TABLE study_cards
    ADD COLUMN suspended INTEGER NOT NULL DEFAULT 0 CHECK(suspended IN (0, 1));

-- Idempotently widen `correct_index` from BETWEEN 0 AND 7 to >= 0 (no arbitrary
-- 8-option ceiling; validated against `options.len()` at write time). Safe to
-- run before or after any migration that already performed the same widening.
PRAGMA writable_schema = ON;
UPDATE sqlite_schema
SET sql = replace(
    sql,
    'correct_index INTEGER NOT NULL CHECK(correct_index BETWEEN 0 AND 7)',
    'correct_index INTEGER NOT NULL CHECK(correct_index >= 0)'
)
WHERE type = 'table' AND name = 'study_cards';
PRAGMA writable_schema = RESET;

CREATE TRIGGER content_edits_leave_with_their_card
AFTER DELETE ON study_cards
BEGIN
    DELETE FROM content_edits WHERE kind='study.card' AND content_key=OLD.id;
END;
