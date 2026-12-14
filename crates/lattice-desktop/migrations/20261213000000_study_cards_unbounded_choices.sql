-- Recall multiple-choice cards allow any number of options >= 2 without an
-- arbitrary 8-choice ceiling, so `correct_index` may be any non-negative
-- integer (validated against `options.len()` at write time).
--
-- As in 20261024120000_quizzes_and_tests.sql, widen the CHECK constraint in
-- place via SQLite's documented writable_schema procedure so child tables with
-- ON DELETE CASCADE references to study_cards(id) are untouched.

PRAGMA writable_schema = ON;

UPDATE sqlite_schema
SET sql = replace(
    sql,
    'correct_index INTEGER NOT NULL CHECK(correct_index BETWEEN 0 AND 7)',
    'correct_index INTEGER NOT NULL CHECK(correct_index >= 0)'
)
WHERE type = 'table' AND name = 'study_cards';

PRAGMA writable_schema = RESET;
