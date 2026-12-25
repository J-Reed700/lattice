//! Decides what each case's report amounts to. The learner's process only says what its code did, and says it
//! on an output the learner's code can write to as well, so nothing it claims about passing counts: the value
//! it returned is compared here, with an expected value that process was never given.

mod literal;
mod value;

use super::python::Report;
use crate::practice::coding::problem::{CaseCompare, CaseResult, CaseStatus, ProblemCase};
use value::Value;

const UNREPORTED: &str = "The run did not report what this case returned.";
const UNREADABLE: &str = "The run reported a value that could not be read.";
const NOT_A_LITERAL: &str = "The case's expected value is not a Python literal.";
const TOO_LARGE: &str = "The result is too large to compare.";

/// One case's result, judged from its report.
pub(super) fn case_result(case: &ProblemCase, report: Report) -> CaseResult {
    let judged = if case.scale {
        judge_digest(case, &report)
    } else {
        judge_value(case, &report)
    };
    let (status, actual, error) = match judged {
        Ok((status, actual)) => (status, Some(actual), None),
        Err(error) => (CaseStatus::Error, None, Some(error)),
    };
    CaseResult {
        case_id: case.id.clone(),
        status,
        actual,
        printed: report.printed.unwrap_or_default(),
        error,
        elapsed_ms: report.elapsed_ms,
    }
}

/// Whether a run passed: its cases decide, and a run that has none passed nothing.
pub fn run_passed(results: &[CaseResult]) -> bool {
    !results.is_empty()
        && results
            .iter()
            .all(|result| matches!(result.status, CaseStatus::Passed | CaseStatus::Ran))
}

/// What a case came to and the result to show for it, or why it could not be judged.
type Judged = Result<(CaseStatus, String), String>;

fn judge_value(case: &ProblemCase, report: &Report) -> Judged {
    if let Some(error) = report.failure() {
        return Err(error.to_owned());
    }
    let shown = report
        .actual
        .as_ref()
        .or(report.value.as_ref())
        .ok_or(UNREPORTED)?;
    let Some(expected) = case.expected.as_deref() else {
        return Ok((CaseStatus::Ran, shown.clone()));
    };
    let want = literal::expected(expected).ok_or(NOT_A_LITERAL)?;
    let Some(value) = report.value.as_deref() else {
        // The result did not fit the report, which only shows how it starts. That start alone is already
        // longer than most expected values, and then the result is not that value.
        return if expected.len() < shown.len() {
            Ok((CaseStatus::Failed, shown.clone()))
        } else {
            Err(TOO_LARGE.to_owned())
        };
    };
    let got = literal::reported(value).ok_or(UNREADABLE)?;
    let status = if matches(&case.compare, &got, &want) {
        CaseStatus::Passed
    } else {
        CaseStatus::Failed
    };
    Ok((status, shown.clone()))
}

fn matches(compare: &CaseCompare, got: &Value, want: &Value) -> bool {
    match compare {
        CaseCompare::Exact => got.equal(want),
        CaseCompare::Unordered => got.same_elements(want),
        CaseCompare::FloatWithin { tolerance } => got.close(want, *tolerance),
    }
}

/// A scale case's result is too large to report, so its digest is, and the expected digest stays here.
fn judge_digest(case: &ProblemCase, report: &Report) -> Judged {
    if let Some(error) = report.failure() {
        return Err(error.to_owned());
    }
    let digest = report.digest.as_ref().ok_or(UNREPORTED)?;
    let status = match &case.digest {
        None => CaseStatus::Ran,
        Some(proven) if proven == digest || report.saved_digest.as_ref() == Some(proven) => {
            CaseStatus::Passed
        }
        Some(_) => CaseStatus::Failed,
    };
    Ok((status, digest.clone()))
}

#[cfg(test)]
mod tests;
