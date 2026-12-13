-- Per-card suspension flag and content-edit cleanup when an individual card is deleted.
ALTER TABLE study_cards
    ADD COLUMN suspended INTEGER NOT NULL DEFAULT 0 CHECK(suspended IN (0, 1));

CREATE TRIGGER content_edits_leave_with_their_card
AFTER DELETE ON study_cards
BEGIN
    DELETE FROM content_edits WHERE kind='study.card' AND content_key=OLD.id;
END;
