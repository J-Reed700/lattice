//! The helpers every stage of a drill build uses the same way.

use crate::drills::runner::RunOutcome;
use lattice_core::domain::learning::drills::{Edit, EditFault};
use lattice_core::shared::error::{AppError, Result};

/// What to tell the model about a suite run that did not pass; `None` when it passed. A runtime that is not
/// there is an unavailable service, never a bad answer, and a cancelled run is a cancelled build.
pub(crate) fn suite_failure(what_runs: &str, outcome: RunOutcome) -> Result<Option<String>> {
    match outcome {
        RunOutcome::Passed => Ok(None),
        RunOutcome::Failed { output } => Ok(Some(format!(
            "{what_runs} failed. The runner's output follows.\n{output}"
        ))),
        RunOutcome::TimedOut { output } => Ok(Some(did_not_finish(what_runs, &output))),
        RunOutcome::Cancelled => Err(cancelled()),
        RunOutcome::Unavailable { why } => Err(AppError::ServiceNotAvailable(format!(
            "{what_runs} could not be run: {why}"
        ))),
    }
}

/// What to tell the model about a run that did not finish within the runtime's time limit, and what it wrote.
fn did_not_finish(what_runs: &str, output: &str) -> String {
    let said = format!(
        "{what_runs} did not finish within the runtime's time limit. Look for a loop that does not end, a wait, or work that takes too long."
    );
    if output.trim().is_empty() {
        said
    } else {
        format!("{said} What it wrote before it was stopped follows.\n{output}")
    }
}

/// What a stage fails with when a run was cancelled. The build's own token is cancelled then, and a stage whose
/// token is cancelled is a stop, as the job runtime treats an error raised while stopping.
pub(crate) fn cancelled() -> AppError {
    AppError::Cancelled("The drill build was cancelled.".into())
}

/// A refusal the model is asked again with.
#[allow(dead_code)]
pub(crate) fn refuse(message: impl Into<String>) -> AppError {
    AppError::InvalidInput(message.into())
}

/// `text` with every line ending turned into `\n`.
pub(crate) fn normalise(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// The files as a prompt shows them, each between its own tags.
pub(crate) fn render_files(files: &[lattice_core::domain::learning::drills::DrillFile]) -> String {
    files
        .iter()
        .map(|file| format!("<file path=\"{}\">\n{}\n</file>", file.path, file.text))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// What to tell the model about an edit that does not apply: which one, and the change that fixes it. `labels` and
/// `edits` are in the order the edits were applied in.
pub(crate) fn describe_fault(
    fault: EditFault,
    edits: &[Edit],
    labels: &[String],
    paths: &[String],
) -> String {
    let label = |index: usize| labels.get(index).map_or("An edit", String::as_str);
    let path = |index: usize| edits.get(index).map_or("", |edit| edit.path.as_str());
    match fault {
        EditFault::UnknownFile { edit } => format!(
            "{}: {} is not one of the files. Use the path of one of these: {}.",
            label(edit),
            path(edit),
            paths.join(", ")
        ),
        EditFault::Empty { edit } => format!(
            "{}: `before` is empty. Copy the lines being changed into `before`, and keep a neighbouring line in both `before` and `after`.",
            label(edit)
        ),
        EditFault::NotFound { edit } => format!(
            "{}: `before` is not in {}. Copy it from the code exactly, character for character, indentation included.",
            label(edit),
            path(edit)
        ),
        EditFault::Ambiguous { edit, count } => format!(
            "{}: `before` is in {} {count} times. Take in more of the lines around it so that it occurs once.",
            label(edit),
            path(edit)
        ),
        EditFault::Overlaps { first, second } => format!(
            "{} and {} overlap, touch, or end up on one line. Change different parts of the code, with an unchanged line between them.",
            label(first),
            label(second)
        ),
    }
}
