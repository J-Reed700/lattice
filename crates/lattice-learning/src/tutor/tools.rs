//! The tools a tutor turn adds to the chat's. They are not in the process-wide
//! function registry: the course is the conversation's, so the program comes
//! from the turn and never from the arguments.
//!
//! Each tool is one entry of [`TOOLS`]. What the turn offers, which tools run
//! together, how each is labelled, what it changes and how it runs all come
//! from that table, so adding a tool is adding an entry.
//!
//! `search_course` and `read_course_source` return passages, which the turn
//! numbers; the others return plain text. A read that is cut to the room its
//! call has returns the call that reads on from where it stopped.

mod lesson;
mod outline;
mod reviews;
mod saving;
mod sources;

use super::course_turn::CourseTurn;
use super::effects::CourseTurnEffect;
use async_trait::async_trait;
use lattice_core::application::contracts::tools::{FunctionCall, FunctionResult};
use lattice_core::application::ports::ToolDefinition;
use lattice_core::application::services::model_contract::tools::Parameters;
use lattice_core::shared::error::{AppError, Result};
use serde_json::Value;
use std::collections::BTreeSet;

/// What a tool does to the course.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Access {
    /// It only reads, so it may run alongside the other calls of its round.
    Reads,
    /// It writes, so it runs alone, in the order the model wrote it. These are
    /// the views its write changes: none when what it writes is the tutor's own
    /// record, which no view shows.
    Writes(&'static [CourseTurnEffect]),
}

/// One tool of a course turn.
#[async_trait]
pub(super) trait CourseTool: Sync {
    /// The name the model calls it by.
    fn name(&self) -> &'static str;

    fn access(&self) -> Access;

    /// What the model reads of it.
    fn description(&self) -> &'static str;

    /// Its parameters: the schema the model is offered, and what a call's arguments are read against.
    fn parameters(&self) -> Parameters;

    /// What the turn's activity shows while the call runs.
    fn label(&self, arguments: &Value) -> String;

    /// Runs one call, its result cut to `max_chars`.
    async fn run(&self, turn: &CourseTurn, arguments: &Value, max_chars: usize) -> Result<Value>;
}

/// Every tool of a course turn, in the order the model is offered them.
static TOOLS: &[&dyn CourseTool] = &[
    &sources::SearchCourse,
    &sources::ReadCourseSource,
    &lesson::ReadLesson,
    &outline::CourseOutline,
    &reviews::DueReviews,
    &reviews::AskCard,
    &reviews::RecordRecall,
    &saving::SaveCard,
    &saving::SaveNote,
];

pub(super) fn tool_named(name: &str) -> Option<&'static dyn CourseTool> {
    TOOLS.iter().copied().find(|tool| tool.name() == name)
}

pub(super) fn is_course_tool(name: &str) -> bool {
    tool_named(name).is_some()
}

/// Whether the tool only reads; the tools that write run alone, in the order
/// the model wrote them.
pub(super) fn only_reads(name: &str) -> bool {
    tool_named(name).is_some_and(|tool| tool.access() == Access::Reads)
}

pub(super) fn activity_label(name: &str, arguments: &Value) -> String {
    tool_named(name).map_or_else(|| format!("Running {name}"), |tool| tool.label(arguments))
}

pub(super) fn definitions() -> Vec<ToolDefinition> {
    TOOLS
        .iter()
        .map(|tool| ToolDefinition {
            name: tool.name().to_string(),
            description: tool.description().to_string(),
            parameters: tool.parameters().schema().as_json().clone(),
        })
        .collect()
}

/// The views a course turn's tools can change: those of every tool that writes,
/// each once, in the order of the enum.
pub fn course_turn_effects() -> Vec<CourseTurnEffect> {
    let named: BTreeSet<CourseTurnEffect> = TOOLS
        .iter()
        .filter_map(|tool| match tool.access() {
            Access::Reads => None,
            Access::Writes(effects) => Some(effects),
        })
        .flatten()
        .copied()
        .collect();
    named.into_iter().collect()
}

impl CourseTurn {
    /// Runs one call of a course tool; a refusal is the failed result the model reads and can act on.
    pub(super) async fn run_tool(&self, call: FunctionCall, max_chars: usize) -> FunctionResult {
        match self.dispatch(&call, max_chars).await {
            Ok(data) => FunctionResult::success(data),
            Err(error) => FunctionResult::error("course_error", error.to_string()),
        }
    }

    async fn dispatch(&self, call: &FunctionCall, max_chars: usize) -> Result<Value> {
        let tool = tool_named(&call.name).ok_or_else(|| {
            AppError::InvalidInput(format!("There is no course tool named {}.", call.name))
        })?;
        tool.run(self, &call.arguments, max_chars).await
    }
}
