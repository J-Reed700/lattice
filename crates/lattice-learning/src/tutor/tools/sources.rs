//! The tools that read the course's sources: a search over all of them, and a
//! read of one.

use super::{Access, CourseTool};
use crate::tutor::course_turn::CourseTurn;
use crate::tutor::names::Source;
use crate::tutor::stretch::{reading_on, starts_at};
use async_trait::async_trait;
use lattice_core::application::contracts::tools::explorer::arg_str;
use lattice_core::application::services::model_contract::tools::Parameters;
use lattice_core::application::services::tool_handles::SourceResult;
use lattice_core::shared::error::{AppError, Result};
use serde_json::Value;

/// The parameter of `search_course` that says what to find.
const QUERY: &str = "query";

/// The parameter of `read_course_source` that names the source.
const SOURCE: &str = "source";

/// `search_course`: the course's sources searched for the learner's question.
pub(super) struct SearchCourse;

#[async_trait]
impl CourseTool for SearchCourse {
    fn name(&self) -> &'static str {
        "search_course"
    }

    fn access(&self) -> Access {
        Access::Reads
    }

    fn description(&self) -> &'static str {
        "Search the course's sources. Returns passages labelled module › lesson › source, each \
         under the number to cite it by, with the name of its source to read it further."
    }

    fn parameters(&self) -> Parameters {
        Parameters::new().text(QUERY, "What to find, in plain words.")
    }

    fn label(&self, arguments: &Value) -> String {
        match arg_str(arguments, QUERY) {
            Some(query) => format!("Searched the course for \"{query}\""),
            None => "Searched the course".to_string(),
        }
    }

    async fn run(&self, turn: &CourseTurn, arguments: &Value, max_chars: usize) -> Result<Value> {
        let query = turn.read_arguments(&self.parameters(), arguments, |args| args.text(QUERY))?;
        let found = turn.search_course(&query, max_chars).await?;
        SourceResult::passages(found, None).into_data()
    }
}

/// `read_course_source`: one stretch of one source, which reads on where it
/// stopped.
pub(super) struct ReadCourseSource;

#[async_trait]
impl CourseTool for ReadCourseSource {
    fn name(&self) -> &'static str {
        "read_course_source"
    }

    fn access(&self) -> Access {
        Access::Reads
    }

    fn description(&self) -> &'static str {
        "Read a section of one of the course's sources, as much as this turn has room for, under \
         the number to cite it by. Says where to read on."
    }

    fn parameters(&self) -> Parameters {
        Parameters::new().handle::<Source>(
            SOURCE,
            "The bracketed name of a source, such as [r2], from a passage's label or the outline.",
        )
    }

    fn label(&self, _arguments: &Value) -> String {
        "Read a course source".to_string()
    }

    async fn run(&self, turn: &CourseTurn, arguments: &Value, max_chars: usize) -> Result<Value> {
        let source = turn.read_arguments(&self.parameters(), arguments, |args| {
            args.handle::<Source>(SOURCE)
        })?;
        let name = source.handle.bracketed();
        let read = turn
            .read_source(&source.reference, starts_at(arguments)?, max_chars)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("The course has no source {name}.")))?;
        let read_on = read
            .next
            .map(|next| reading_on(self.name(), &[(SOURCE, name.as_str())], next));
        SourceResult::passages(read.passages, read_on).into_data()
    }
}
