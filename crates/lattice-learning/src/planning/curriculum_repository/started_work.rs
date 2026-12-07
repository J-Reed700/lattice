//! The work a learner has started in a program, which fixes the plan around
//! it.
use lattice_core::shared::error::Result;
use sqlx::SqliteConnection;
use std::collections::HashSet;

/// What a program's learner has begun: the lessons they have practised and the
/// lessons and modules a form assesses. Read once for the whole program.
pub(super) struct StartedWork {
    practised_lessons: HashSet<String>,
    /// Lessons with a form on an outcome that belongs to the lesson.
    assessed_lessons: HashSet<String>,
    /// Modules with a form on an outcome that belongs to the module itself
    /// rather than to one of its lessons.
    assessed_modules: HashSet<String>,
}

impl StartedWork {
    pub(super) async fn of(conn: &mut SqliteConnection, program_id: &str) -> Result<Self> {
        let practised_lessons = sqlx::query_scalar::<_, String>(
            "SELECT DISTINCT lesson_id FROM learning_practice_sessions WHERE program_id=?",
        )
        .bind(program_id)
        .fetch_all(&mut *conn)
        .await?
        .into_iter()
        .collect();
        let outcomes = sqlx::query_as::<_, (Option<String>, Option<String>)>(
            "SELECT DISTINCT o.lesson_id, o.module_id FROM learning_assessment_form_item_outcomes fio \
             JOIN learning_assessment_forms f ON f.id=fio.form_id \
             JOIN learning_outcome_definitions o ON o.id=fio.outcome_id \
             WHERE f.program_id=?",
        )
        .bind(program_id)
        .fetch_all(&mut *conn)
        .await?;
        Ok(Self {
            practised_lessons,
            assessed_lessons: outcomes
                .iter()
                .filter_map(|(lesson_id, _)| lesson_id.clone())
                .collect(),
            assessed_modules: outcomes
                .iter()
                .filter(|(lesson_id, _)| lesson_id.is_none())
                .filter_map(|(_, module_id)| module_id.clone())
                .collect(),
        })
    }

    /// Whether work in `lesson_id`, a lesson of `module_id`, has begun: the
    /// lesson has a practice session, a form assesses an outcome of the
    /// lesson, or a form assesses an outcome of its module as a whole.
    pub(super) fn covers(&self, module_id: &str, lesson_id: &str) -> bool {
        self.practised_lessons.contains(lesson_id)
            || self.assessed_lessons.contains(lesson_id)
            || self.assessed_modules.contains(module_id)
    }
}

#[cfg(test)]
mod tests;
