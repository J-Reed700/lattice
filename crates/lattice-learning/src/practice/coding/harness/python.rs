//! The Python harness: `checks.py` runs each case of `cases.json` against `solution.py` and prints one line per
//! case, `<nonce>{json}`, as soon as the case ends. The line reports what the call did; `judge` decides the rest.

use super::{judge, CaseHarness, RunEnd};
use crate::embedded_runtime::LearningBuiltinRuntime;
use crate::lab_runtime::LearningLabFile;
use crate::practice::coding::problem::{CaseResult, CaseStatus, ProblemCase, ProblemSpec};
use lattice_core::shared::error::{AppError, Result};
use serde::Deserialize;
use std::collections::HashMap;

const CHECKS_PY: &str = include_str!("checks.py");
const LATTICE_CHECK_PY: &str = include_str!("lattice_check.py");
const NONCE_MARK: &str = "__NONCE__";
const CASES_PATH: &str = "cases.json";
const TIMED_OUT: &str = "The run exceeded the runtime's time limit and was stopped.";

#[derive(Debug, Clone, Default)]
pub struct PythonHarness;

impl PythonHarness {
    pub fn new() -> Self {
        Self
    }
}

/// The helper a project's `checks.py` imports as `lattice_check`, bound to this run's nonce.
pub fn lattice_check_file(nonce: &str) -> LearningLabFile {
    LearningLabFile {
        path: "lattice_check.py".to_owned(),
        content: LATTICE_CHECK_PY.replace(NONCE_MARK, nonce),
    }
}

/// One harness line: what a case's call did. The learner's code can print these lines too, so a line is only
/// ever evidence.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Report {
    case_id: String,
    /// What the call returned, as the literal `judge` compares. Missing when it did not fit the line.
    pub(super) value: Option<String>,
    /// How the result reads, where that is not `value` itself.
    pub(super) actual: Option<String>,
    /// A scale case's result: the SHA-256 of its canonical form.
    pub(super) digest: Option<String>,
    /// The same for the form older problems saved their digests in.
    pub(super) saved_digest: Option<String>,
    pub(super) printed: Option<String>,
    pub(super) error: Option<String>,
    pub(super) elapsed_ms: Option<u64>,
    /// What `lattice_check` made of its own assertions. Only [`PythonHarness::helper_results`] reads it.
    status: Option<CaseStatus>,
}

impl Report {
    /// Why the case has no result, if it has none.
    pub(super) fn failure(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Whether the line says what the call did, and does not just claim a status.
    fn reports(&self) -> bool {
        self.error.is_some()
            || self.value.is_some()
            || self.actual.is_some()
            || self.digest.is_some()
    }
}

/// Each case's first line that `keep` accepts.
fn reports(stdout: &str, nonce: &str, keep: fn(&Report) -> bool) -> HashMap<String, Report> {
    let mut reports = HashMap::new();
    for line in harness_lines(stdout, nonce) {
        if let Ok(report) = serde_json::from_str::<Report>(line) {
            if keep(&report) {
                reports.entry(report.case_id.clone()).or_insert(report);
            }
        }
    }
    reports
}

/// One result per case, in case order: `judge`'s for a case the run reported, or how the run left it.
fn collect(
    cases: &[ProblemCase],
    mut reports: HashMap<String, Report>,
    end: RunEnd,
    judge: impl Fn(&ProblemCase, Report) -> CaseResult,
) -> Vec<CaseResult> {
    let mut timed_out_seen = false;
    cases
        .iter()
        .map(|case| match reports.remove(&case.id) {
            Some(report) => judge(case, report),
            None if end == RunEnd::TimedOut && !timed_out_seen => {
                timed_out_seen = true;
                unreported(case, CaseStatus::TimedOut, Some(TIMED_OUT))
            }
            None => unreported(case, CaseStatus::NotRun, None),
        })
        .collect()
}

fn unreported(case: &ProblemCase, status: CaseStatus, error: Option<&str>) -> CaseResult {
    CaseResult {
        case_id: case.id.clone(),
        status,
        actual: None,
        printed: String::new(),
        error: error.map(str::to_owned),
        elapsed_ms: None,
    }
}

impl PythonHarness {
    /// The results of a project's own `checks.py`, whose assertions run beside the code they check. Nothing here
    /// can repeat them, so unlike a coding case's, their word is taken.
    pub fn helper_results(
        &self,
        cases: &[ProblemCase],
        stdout: &str,
        nonce: &str,
        end: RunEnd,
    ) -> Vec<CaseResult> {
        let reports = reports(stdout, nonce, |report| report.status.is_some());
        collect(cases, reports, end, |case, report| CaseResult {
            case_id: case.id.clone(),
            status: report.status.unwrap_or(CaseStatus::NotRun),
            actual: report.actual,
            printed: report.printed.unwrap_or_default(),
            error: report.error,
            elapsed_ms: report.elapsed_ms,
        })
    }
}

fn harness_lines<'a>(stdout: &'a str, nonce: &'a str) -> impl Iterator<Item = &'a str> {
    stdout.lines().flat_map(move |line| {
        let len = nonce.len();
        let non_empty = !nonce.is_empty();
        line.match_indices(nonce)
            .filter(move |_| non_empty)
            .filter_map(move |(index, _)| line.get(index + len..))
    })
}

impl CaseHarness for PythonHarness {
    fn evaluator(
        &self,
        spec: &ProblemSpec,
        cases: &[ProblemCase],
        nonce: &str,
    ) -> Result<Vec<LearningLabFile>> {
        // The learner's code can read this file, so it names no expected value and no digest.
        let calls: Vec<_> = cases
            .iter()
            .map(|case| {
                serde_json::json!({
                    "id": case.id,
                    "args": case.args,
                    "scale": case.scale,
                    "compare": case.compare,
                })
            })
            .collect();
        let cases_json = serde_json::to_string(&serde_json::json!({
            "function": spec.signature.function,
            "nonce": nonce,
            "cases": calls,
        }))
        .map_err(|error| AppError::Serialization(error.to_string()))?;
        Ok(vec![
            LearningLabFile {
                path: LearningBuiltinRuntime::Python.entrypoint().to_owned(),
                content: CHECKS_PY.to_owned(),
            },
            LearningLabFile {
                path: CASES_PATH.to_owned(),
                content: cases_json,
            },
        ])
    }

    fn results(
        &self,
        cases: &[ProblemCase],
        stdout: &str,
        nonce: &str,
        end: RunEnd,
    ) -> Vec<CaseResult> {
        let reports = reports(stdout, nonce, Report::reports);
        collect(cases, reports, end, judge::case_result)
    }

    fn program_output(&self, stdout: &str, nonce: &str) -> String {
        if nonce.is_empty() {
            return stdout.to_owned();
        }
        let mut output = String::with_capacity(stdout.len());
        for line in stdout.split_inclusive('\n') {
            match line.split_once(nonce) {
                Some((prefix, _)) => output.push_str(prefix),
                None => output.push_str(line),
            }
        }
        output
    }
}
