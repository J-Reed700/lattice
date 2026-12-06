ALTER TABLE learning_programs ADD COLUMN course_depth TEXT CHECK (course_depth IS NULL OR course_depth IN ('focused', 'course', 'deep_dive'));
