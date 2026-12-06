//! A lesson of an accepted course, read for working in it.
use super::*;
use crate::lessons::ready_lesson::{lesson_not_in_course, CourseHeading, ReadyLesson};

impl LearningRepository {
    /// Lesson `lesson_id` of course `program_id`, once its course is accepted
    /// and it is prepared, with each section's verified text and valid deep
    /// dive. Read in one transaction, which reads of the course only what the
    /// lesson is told of it. `doing` completes the refusal: "Accept this
    /// course before {doing}." or "Prepare the lesson before {doing}.".
    pub(crate) async fn ready_lesson(
        &self,
        program_id: &str,
        lesson_id: &str,
        doing: &str,
    ) -> Result<ReadyLesson> {
        let mut read = self.db.begin_read().await?;
        let program = program_row(&mut read, program_id).await?;
        let course = CourseHeading {
            status: parse_status(program.get("status"))?,
            goal: program.get("goal"),
            prior_knowledge: program.get("prior_knowledge"),
            course_depth: parse_course_depth(
                program.get::<Option<String>, _>("course_depth").as_deref(),
            )?,
        };
        let row = sqlx::query(
            "SELECT l.*, m.title AS module_title FROM learning_lessons l \
             JOIN learning_modules m ON m.id=l.module_id \
             WHERE l.program_id=? AND l.id=?",
        )
        .bind(program_id)
        .bind(lesson_id)
        .fetch_optional(&mut *read)
        .await?
        .ok_or_else(lesson_not_in_course)?;
        let blocks = blocks_in(&mut read, lesson_id).await?;
        let stored = deep_dives::stored_for(&mut read, lesson_id).await?;
        let policy = verified_text::policy_in(&mut read, lesson_id).await?;
        let (lesson, verified) = lesson_on(&row, course.status, blocks, stored, &policy)?;
        read.commit().await?;
        ReadyLesson::of(course, row.get("module_title"), lesson, verified, doing)
    }
}
