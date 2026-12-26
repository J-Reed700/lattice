use super::fake::{case, sample_spec};
use super::*;
use crate::embedded_runtime::LearningBuiltinRuntime;
use crate::lab_runtime::{LearningLabExecutionResult, LearningLabRunStatus};
use crate::persistence::now;
use crate::practical_dto::{LearningPracticalCheckStatus, StartLearningPracticalRunRequestDto};
use crate::practice::coding::problem::{CaseCompare, CaseStatus, CaseVisibility, ProblemCase};
use crate::practice::kinds::program::dto::CodingRunScope;
use crate::practice::practical_repository::{
    LearningPracticalRepository, PreparedExecution, PreparedHarness, PreparedRun,
};
use crate::practice::practical_runs::CodingRunStart;
use lattice_core::shared::error::Result;
use lattice_core::shared::hash::sha256_hex;
use lattice_core::shared::persistence::Database;
use serde_json::json;
use sqlx::SqlitePool;

const NONCE: &str = "0123456789abcdef0123456789abcdef";

/// A line as `checks.py` prints it: what the call did, and no verdict.
fn report(id: &str, value: Option<&str>, printed: &str, error: Option<&str>) -> String {
    report_with(NONCE, id, value, printed, error)
}

fn report_with(
    nonce: &str,
    id: &str,
    value: Option<&str>,
    printed: &str,
    error: Option<&str>,
) -> String {
    format!(
        "{nonce}{}\n",
        json!({
            "caseId": id,
            "value": value,
            "printed": printed,
            "error": error,
            "elapsedMs": 4,
        })
    )
}

fn three_cases() -> Vec<ProblemCase> {
    vec![
        case("exact", ["[2, 7]", "9"], Some("[0, 1]"), false),
        ProblemCase {
            compare: CaseCompare::Unordered,
            ..case("unordered", ["[3, 2, 4]", "6"], Some("[1, 2]"), false)
        },
        ProblemCase {
            compare: CaseCompare::FloatWithin { tolerance: 0.01 },
            ..case("floats", ["[1.0, 2.0]", "3"], Some("[0.5, 0.5]"), true)
        },
    ]
}

#[test]
fn three_cases_read_back_in_case_order_with_their_lines() {
    let stdout = format!(
        "setup noise\n{}{}{}trailing noise\n",
        report("floats", Some("[0.5, 0.5]"), "", None),
        report("exact", Some("[0, 1]"), "adding", None),
        report("unordered", Some("[2, 1, 3]"), "", None),
    );
    let results = PythonHarness::new().results(&three_cases(), &stdout, NONCE, RunEnd::Finished);
    let ids: Vec<&str> = results.iter().map(|r| r.case_id.as_str()).collect();
    assert_eq!(ids, ["exact", "unordered", "floats"]);
    assert_eq!(results[0].status, CaseStatus::Passed);
    assert_eq!(results[0].printed, "adding");
    assert_eq!(results[0].actual.as_deref(), Some("[0, 1]"));
    assert_eq!(results[0].elapsed_ms, Some(4));
    assert_eq!(results[1].status, CaseStatus::Failed);
    assert_eq!(results[2].status, CaseStatus::Passed);
}

#[test]
fn a_timeout_keeps_finished_cases_marks_the_running_one_and_leaves_the_rest_not_run() {
    let cases = vec![
        case("one", ["1", "1"], Some("2"), false),
        case("two", ["2", "2"], Some("4"), false),
        case("three", ["3", "3"], Some("6"), true),
        ProblemCase {
            scale: true,
            ..case("big", ["4", "4"], None, true)
        },
    ];
    let stdout = report("one", Some("2"), "", None);
    let results = PythonHarness::new().results(&cases, &stdout, NONCE, RunEnd::TimedOut);
    let statuses: Vec<CaseStatus> = results.iter().map(|r| r.status).collect();
    assert_eq!(
        statuses,
        [
            CaseStatus::Passed,
            CaseStatus::TimedOut,
            CaseStatus::NotRun,
            CaseStatus::NotRun
        ]
    );
    assert!(results[1].error.is_some());
    assert!(results[2].error.is_none());
}

#[test]
fn a_stopped_run_leaves_every_case_not_run() {
    let results = PythonHarness::new().results(&three_cases(), "", NONCE, RunEnd::Stopped);
    assert!(results.iter().all(|r| r.status == CaseStatus::NotRun));
    let finished = PythonHarness::new().results(&three_cases(), "", NONCE, RunEnd::Finished);
    assert!(finished.iter().all(|r| r.status == CaseStatus::NotRun));
}

#[test]
fn a_line_forged_with_another_nonce_is_ignored_and_stays_in_the_program_output() {
    let forged = report_with(
        "ffffffffffffffffffffffffffffffff",
        "exact",
        Some("[0, 1]"),
        "",
        None,
    );
    let stdout = format!("{forged}{}", report("unordered", Some("[1, 2]"), "", None));
    let harness = PythonHarness::new();
    let results = harness.results(&three_cases(), &stdout, NONCE, RunEnd::Finished);
    assert_eq!(results[0].status, CaseStatus::NotRun);
    assert_eq!(results[1].status, CaseStatus::Passed);
    assert_eq!(harness.program_output(&stdout, NONCE), forged);
}

#[test]
fn program_output_drops_only_the_harness_lines() {
    let stdout = format!(
        "before\n{}between\n{}after",
        report("exact", None, "", None),
        report("unordered", None, "", None),
    );
    assert_eq!(
        PythonHarness::new().program_output(&stdout, NONCE),
        "before\nbetween\nafter"
    );
}

#[test]
fn unnewlined_output_before_nonce_parses_cases_and_redacts_without_blank_lines() {
    let harness = PythonHarness::new();
    let hidden_frame = report("floats", None, "secret print", Some("ValueError: secret"));
    let truncated_hidden = format!("{NONCE}{{\"caseId\":\"floats\",\"error\":\"leaked");
    let stdout = format!("partial{}next\n{truncated_hidden}", hidden_frame);
    let results = harness.results(&three_cases(), &stdout, NONCE, RunEnd::Finished);
    assert_eq!(results[2].status, CaseStatus::Error);
    assert_eq!(results[2].error.as_deref(), Some("ValueError: secret"));

    let visible = harness.program_output(&stdout, NONCE);
    assert_eq!(visible, "partialnext\n");
    assert!(!visible.contains(NONCE));
    assert!(!visible.contains("secret"));
    assert!(!visible.contains("leaked"));
}

#[test]
fn harness_line_containing_nonce_inside_json_value_still_parses() {
    let harness = PythonHarness::new();
    let frame = report("exact", Some(&format!("'{NONCE}'")), "", None);
    let stdout = format!("raw{frame}");
    let results = harness.results(&three_cases(), &stdout, NONCE, RunEnd::Finished);
    assert_eq!(results[0].status, CaseStatus::Failed);
    assert_eq!(
        results[0].actual.as_deref(),
        Some(format!("'{NONCE}'").as_str())
    );
    assert_eq!(harness.program_output(&stdout, NONCE), "raw");
}

#[test]
fn lines_of_unknown_cases_are_ignored() {
    let stdout = report("somebody else", Some("1"), "", None);
    let results = PythonHarness::new().results(&three_cases(), &stdout, NONCE, RunEnd::Finished);
    assert_eq!(results.len(), 3);
    assert!(results.iter().all(|r| r.status == CaseStatus::NotRun));
}

#[test]
fn the_evaluator_holds_checks_and_cases_and_nothing_of_the_problem() {
    let files = PythonHarness::new()
        .evaluator(&sample_spec(), &three_cases(), NONCE)
        .unwrap();
    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["checks.py", "cases.json"]);
    let cases: serde_json::Value = serde_json::from_str(&files[1].content).unwrap();
    assert_eq!(cases["function"], "add");
    assert_eq!(cases["nonce"], NONCE);
    assert_eq!(cases["cases"].as_array().map(Vec::len), Some(3));
    assert_eq!(cases["cases"][1]["compare"]["kind"], "unordered");
    assert_eq!(cases["cases"][2]["compare"]["tolerance"], 0.01);
    assert!(!files[0].content.contains(NONCE));
}

#[test]
fn a_harness_exists_for_python_only_and_nonces_are_fresh_hex() {
    assert!(harness_for("python").is_some());
    assert!(harness_for("cobol").is_none());
    let (first, second) = (new_nonce(), new_nonce());
    assert_eq!(first.len(), 32);
    assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(first, second);
}

struct Setup {
    repo: LearningPracticalRepository,
    program_id: String,
    activity_id: String,
    session_id: String,
}

async fn setup(pool: &SqlitePool, database: &Database) -> Result<Setup> {
    let repo = LearningPracticalRepository::new(database.clone());
    let program = crate::tests::fixture();
    let program_id = program.summary.id.clone();
    let lesson_id = program.modules[0].lessons[0].id.clone();
    let programs = crate::repository::LearningRepository::new(database.clone());
    programs.create(&program).await?;
    programs
        .accept(&crate::dto::AcceptLearningProgramRequestDto {
            program_id: program_id.clone(),
            expected_revision: 0,
            title: program.summary.title.clone(),
        })
        .await?;
    let activity_id = uuid::Uuid::new_v4().to_string();
    let session_id = uuid::Uuid::new_v4().to_string();
    let timestamp = now();
    sqlx::query(
        "INSERT INTO learning_practical_activities(id, program_id, lesson_id, predecessor_id, kind, title, brief, status, practice_mode, allowed_aids_json, outcome_ids_json, source_version_ids_json, rubric_json, runtime_kind, runtime_profile_id, runtime_engine, runtime_image_id, runtime_command_json, runtime_limits_json, generator_model, revision, created_at, updated_at, builtin_runtime, builtin_runtime_version) \
         VALUES(?, ?, ?, NULL, 'exercise', 'Add two numbers', 'Brief', 'ready', 'practice', '[]', '[]', '[]', '[]', 'none', NULL, NULL, NULL, NULL, NULL, 'fixture-model', 0, ?, ?, 'python', ?)",
    )
    .bind(&activity_id)
    .bind(&program_id)
    .bind(&lesson_id)
    .bind(timestamp)
    .bind(timestamp)
    .bind(LearningBuiltinRuntime::Python.version())
    .execute(pool)
    .await?;
    let files = [
        ("solution.py", "starter", "def add(a, b):\n    pass\n", 1),
        ("problem/problem.json", "check", "{\"hidden\": true}", 0),
        (
            "reference/solution.py",
            "reference",
            "def add(a, b):\n    return a + b\n",
            0,
        ),
    ];
    for (ordinal, (path, role, content, editable)) in files.into_iter().enumerate() {
        sqlx::query("INSERT INTO learning_practical_files(activity_id,ordinal,path,role,content,content_sha256,editable) VALUES(?,?,?,?,?,?,?)")
            .bind(&activity_id)
            .bind(ordinal as i64)
            .bind(path)
            .bind(role)
            .bind(content)
            .bind(sha256_hex(content))
            .bind(editable)
            .execute(pool)
            .await?;
    }
    sqlx::query("INSERT INTO learning_simulation_sessions(id,program_id,activity_id,activity_revision,activity_snapshot_json,practice_session_id,operation_id,payload_hash,learner_role,counterpart_role,status,revision,created_at,updated_at) VALUES(?,?,?,0,'{}',NULL,?,'hash','Candidate','Coach','active',0,?,?)")
        .bind(&session_id)
        .bind(&program_id)
        .bind(&activity_id)
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(timestamp)
        .bind(timestamp)
        .execute(pool)
        .await?;
    sqlx::query("INSERT INTO learning_exercise_sessions(id,program_id,activity_id,kind,form,setting,stage,draft_json,created_at) VALUES(?,?,?,'program','build','coached','understand','[]',?)")
        .bind(&session_id)
        .bind(&program_id)
        .bind(&activity_id)
        .bind(timestamp)
        .execute(pool)
        .await?;
    Ok(Setup {
        repo,
        program_id,
        activity_id,
        session_id,
    })
}

fn run_request(setup: &Setup, files: Vec<(&str, &str)>) -> StartLearningPracticalRunRequestDto {
    StartLearningPracticalRunRequestDto {
        operation_id: uuid::Uuid::new_v4().to_string(),
        run_id: uuid::Uuid::new_v4().to_string(),
        program_id: setup.program_id.clone(),
        activity_id: setup.activity_id.clone(),
        expected_activity_revision: 0,
        practice_session_id: None,
        learner_files: files
            .into_iter()
            .map(|(path, content)| crate::lab_runtime::LearningLabFile {
                path: path.into(),
                content: content.into(),
            })
            .collect(),
    }
}

fn coding_start(
    setup: &Setup,
    request: StartLearningPracticalRunRequestDto,
    scope: CodingRunScope,
) -> CodingRunStart {
    CodingRunStart {
        base: request,
        exercise_session_id: setup.session_id.clone(),
        scope,
        cases: three_cases(),
        mine_ids: vec!["exact".into()],
        spec: sample_spec(),
    }
}

/// A run row that is still running, as `prepare_run` leaves it, with the harness a coding run holds.
async fn running(
    pool: &SqlitePool,
    setup: &Setup,
    coding: bool,
    outcome_ids: Vec<String>,
) -> Result<PreparedRun> {
    let run_id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO learning_practical_runs(id, program_id, activity_id, activity_revision, activity_snapshot_json, practice_session_id, operation_id, payload_hash, engine, image_id, status, learner_files_json, created_at, builtin_runtime, builtin_runtime_version) \
         VALUES(?, ?, ?, 0, '{}', NULL, ?, 'hash', NULL, NULL, 'running', '[]', ?, 'python', ?)",
    )
    .bind(&run_id)
    .bind(&setup.program_id)
    .bind(&setup.activity_id)
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(now())
    .bind(LearningBuiltinRuntime::Python.version())
    .execute(pool)
    .await?;
    Ok(PreparedRun {
        dto: setup.repo.run(&run_id).await?,
        execution: PreparedExecution::Builtin {
            spec: crate::embedded_runtime::BuiltinLabExecutionSpec {
                run_id,
                runtime: LearningBuiltinRuntime::Python,
                files: vec![],
                read_only_paths: vec![],
                limits: crate::lab_runtime::LearningLabLimits::default(),
            },
            version: LearningBuiltinRuntime::Python.version().into(),
        },
        outcome_ids,
        practice_mode: crate::dto::LearningPracticeMode::Practice,
        allowed_aids: vec![],
        workspace_owner_token: None,
        harness: coding.then(|| PreparedHarness {
            harness: Box::new(PythonHarness::new()),
            nonce: NONCE.into(),
            cases: three_cases(),
            mine_ids: vec!["exact".into()],
        }),
    })
}

fn execution(status: LearningLabRunStatus, stdout: String) -> LearningLabExecutionResult {
    LearningLabExecutionResult {
        status,
        exit_code: Some(0),
        stdout,
        stderr: String::new(),
        output_truncated: false,
        duration_ms: 120,
    }
}

#[tokio::test]
async fn a_coding_run_stores_a_row_per_case_with_the_definition_beside_the_result() -> Result<()> {
    let pool = crate::tests::pool().await?;
    let database = Database::new(pool.clone());
    let setup = setup(&pool, &database).await?;
    let prepared = running(&pool, &setup, true, vec![]).await?;
    let claiming = format!(
        "{NONCE}{}\n",
        json!({
            "caseId": "exact",
            "status": "passed",
            "value": "[0, 1]",
            "actual": "[0, 1]",
            "printed": "debug print",
            "error": null,
            "elapsedMs": 3,
            "category": "claimed by the line",
            "visibility": "hidden",
            "expected": "[9]",
            "args": ["claimed"],
        })
    );
    let stdout = format!(
        "learner noise\n{claiming}{}{}",
        report("unordered", Some("[2, 1]"), "", None),
        report("floats", Some("[0.5, 0.5]"), "", None),
    );
    setup
        .repo
        .finish_run(&prepared, execution(LearningLabRunStatus::Passed, stdout))
        .await?;
    let run = setup.repo.run(&prepared.dto.id).await?;
    let names: Vec<&str> = run.checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["exact", "unordered", "floats"]);
    assert!(run
        .checks
        .iter()
        .all(|c| c.status == LearningPracticalCheckStatus::Passed));
    assert!(run.stdout.contains("learner noise"));
    assert!(!run.stdout.contains(NONCE));
    let exact = run.checks[0].detail.as_ref().unwrap();
    assert_eq!(exact.case_id, "exact");
    assert_eq!(exact.category, "category of exact");
    assert_eq!(exact.visibility, CaseVisibility::Example);
    assert_eq!(exact.expected.as_deref(), Some("[0, 1]"));
    assert_eq!(
        exact.args.as_deref(),
        Some(&["[2, 7]".to_owned(), "9".to_owned()][..])
    );
    assert_eq!(exact.printed.as_deref(), Some("debug print"));
    assert_eq!(exact.status, CaseStatus::Passed);
    assert!(exact.mine);
    assert!(!run.checks[1].detail.as_ref().unwrap().mine);
    Ok(())
}

#[tokio::test]
async fn a_timed_out_coding_run_keeps_finished_cases_and_marks_the_rest() -> Result<()> {
    let pool = crate::tests::pool().await?;
    let database = Database::new(pool.clone());
    let setup = setup(&pool, &database).await?;
    let prepared = running(&pool, &setup, true, vec![]).await?;
    let stdout = report("exact", Some("[0, 1]"), "", None);
    setup
        .repo
        .finish_run(&prepared, execution(LearningLabRunStatus::TimedOut, stdout))
        .await?;
    let run = setup.repo.run(&prepared.dto.id).await?;
    let statuses: Vec<CaseStatus> = run
        .checks
        .iter()
        .map(|c| c.detail.as_ref().unwrap().status)
        .collect();
    assert_eq!(
        statuses,
        [CaseStatus::Passed, CaseStatus::TimedOut, CaseStatus::NotRun]
    );
    Ok(())
}

#[tokio::test]
async fn a_hidden_cases_content_never_reaches_a_generic_run_read() -> Result<()> {
    let pool = crate::tests::pool().await?;
    let database = Database::new(pool.clone());
    let setup = setup(&pool, &database).await?;
    let prepared = running(&pool, &setup, true, vec![]).await?;
    let stdout = format!(
        "{}{}{}",
        report("exact", Some("[0, 1]"), "", None),
        report("unordered", Some("[2, 1]"), "", None),
        report("floats", None, "secret print", Some("ValueError: secret"),),
    );
    setup
        .repo
        .finish_run(&prepared, execution(LearningLabRunStatus::Failed, stdout))
        .await?;
    let run = setup.repo.run(&prepared.dto.id).await?;
    let hidden = run.checks[2].detail.as_ref().unwrap();
    assert_eq!(hidden.visibility, CaseVisibility::Hidden);
    assert_eq!(hidden.category, "category of floats");
    assert_eq!(hidden.status, CaseStatus::Error);
    assert!(hidden.args.is_none());
    assert!(hidden.expected.is_none());
    assert!(hidden.actual.is_none());
    assert!(hidden.printed.is_none());
    assert!(hidden.error.is_none());
    assert!(!run.checks[2].message.contains("secret"));
    assert!(!serde_json::to_string(&run).unwrap().contains("secret"));
    assert!(run.checks[0].detail.as_ref().unwrap().args.is_some());
    Ok(())
}

#[tokio::test]
async fn a_coding_run_writes_no_evidence_events() -> Result<()> {
    let pool = crate::tests::pool().await?;
    let database = Database::new(pool.clone());
    let setup = setup(&pool, &database).await?;
    let outcome_id = uuid::Uuid::new_v4().to_string();
    let prepared = running(&pool, &setup, true, vec![outcome_id]).await?;
    let stdout = report("exact", Some("[0, 1]"), "", None);
    setup
        .repo
        .finish_run(&prepared, execution(LearningLabRunStatus::Passed, stdout))
        .await?;
    let events: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM learning_evidence_events WHERE source_id=?")
            .bind(&prepared.dto.id)
            .fetch_one(&pool)
            .await?;
    assert_eq!(events, 0);
    Ok(())
}

#[tokio::test]
async fn a_run_without_a_harness_keeps_the_single_contained_evaluator_row() -> Result<()> {
    let pool = crate::tests::pool().await?;
    let database = Database::new(pool.clone());
    let setup = setup(&pool, &database).await?;
    let prepared = running(&pool, &setup, false, vec![]).await?;
    let stdout = format!(
        "Ran 5 tests in 0.02s\nOK\n{}",
        report("exact", None, "", None)
    );
    setup
        .repo
        .finish_run(
            &prepared,
            execution(LearningLabRunStatus::Passed, stdout.clone()),
        )
        .await?;
    let run = setup.repo.run(&prepared.dto.id).await?;
    assert_eq!(run.checks.len(), 1);
    assert_eq!(run.checks[0].name, "Contained evaluator");
    assert_eq!(run.checks[0].status, LearningPracticalCheckStatus::Passed);
    assert!(run.checks[0].detail.is_none());
    assert_eq!(run.stdout, stdout);
    Ok(())
}

#[tokio::test]
async fn a_coding_runs_files_are_the_learners_and_the_harness_evaluator_only() -> Result<()> {
    let pool = crate::tests::pool().await?;
    let database = Database::new(pool.clone());
    let setup = setup(&pool, &database).await?;
    let request = run_request(
        &setup,
        vec![("solution.py", "def add(a, b):\n    return a + b\n")],
    );
    let start = coding_start(&setup, request.clone(), CodingRunScope::All);
    let prepared = setup
        .repo
        .prepare_run(&request, Some(&start), "hash")
        .await?
        .expect("a new run");
    let PreparedExecution::Builtin { spec, .. } = &prepared.execution else {
        panic!("a coding run uses the built-in runtime");
    };
    let mut paths: Vec<&str> = spec.files.iter().map(|f| f.path.as_str()).collect();
    paths.sort_unstable();
    assert_eq!(paths, ["cases.json", "checks.py", "solution.py"]);
    let mut read_only: Vec<&str> = spec.read_only_paths.iter().map(String::as_str).collect();
    read_only.sort_unstable();
    assert_eq!(read_only, ["cases.json", "checks.py"]);
    assert!(prepared.harness.is_some());

    let forged = run_request(
        &setup,
        vec![("solution.py", "x = 1\n"), ("cases.json", "{}")],
    );
    let start = coding_start(&setup, forged.clone(), CodingRunScope::All);
    assert!(setup
        .repo
        .prepare_run(&forged, Some(&start), "hash")
        .await
        .is_err());
    Ok(())
}

#[tokio::test]
async fn each_coding_run_gets_its_own_nonce_and_records_its_session_and_scope() -> Result<()> {
    let pool = crate::tests::pool().await?;
    let database = Database::new(pool.clone());
    let setup = setup(&pool, &database).await?;
    let mut nonces = Vec::new();
    for scope in [CodingRunScope::Shown, CodingRunScope::Input] {
        let request = run_request(&setup, vec![("solution.py", "x = 1\n")]);
        let start = coding_start(&setup, request.clone(), scope);
        let prepared = setup
            .repo
            .prepare_run(&request, Some(&start), "hash")
            .await?
            .expect("a new run");
        let harness = prepared.harness.as_ref().expect("a harness");
        assert_eq!(harness.nonce.len(), 32);
        nonces.push(harness.nonce.clone());
        let (session, stored_scope): (Option<String>, Option<String>) = sqlx::query_as(
            "SELECT exercise_session_id, scope FROM learning_practical_runs WHERE id=?",
        )
        .bind(&request.run_id)
        .fetch_one(&pool)
        .await?;
        assert_eq!(session.as_deref(), Some(setup.session_id.as_str()));
        let expected = match start.scope {
            CodingRunScope::Shown => "shown",
            CodingRunScope::All => "all",
            CodingRunScope::Input => "input",
        };
        assert_eq!(stored_scope.as_deref(), Some(expected));
    }
    assert_ne!(nonces[0], nonces[1]);
    Ok(())
}

#[tokio::test]
async fn a_run_whose_exit_code_says_passed_but_reported_no_case_is_not_passed() -> Result<()> {
    let pool = crate::tests::pool().await?;
    let database = Database::new(pool.clone());
    let setup = setup(&pool, &database).await?;
    let prepared = running(&pool, &setup, true, vec![]).await?;
    setup
        .repo
        .finish_run(
            &prepared,
            execution(LearningLabRunStatus::Passed, String::new()),
        )
        .await?;
    let run = setup.repo.run(&prepared.dto.id).await?;
    assert_ne!(
        run.status,
        crate::practical_dto::LearningPracticalRunStatus::Passed,
        "an exit code cannot pass a coding run whose cases never reported"
    );
    assert!(run
        .checks
        .iter()
        .all(|c| c.status != LearningPracticalCheckStatus::Passed));
    Ok(())
}

#[cfg(feature = "learning-labs")]
mod real_python {
    use super::*;
    use crate::drills::runner::{runner_for, CodeRunner};
    use crate::embedded_runtime::BuiltinRuntimes;
    use crate::lab_runtime::LearningLabFile;
    use lattice_core::shared::error::AppError;
    use tokio_util::sync::CancellationToken;

    fn runner() -> Result<Box<dyn CodeRunner>> {
        runner_for("python", &BuiltinRuntimes::for_tests())
            .ok_or_else(|| AppError::InternalError("Python has no runner here".into()))
    }

    async fn run(code: &str, cases: &[ProblemCase]) -> Result<(RunOutcome, Vec<CaseResult>)> {
        run_cases(
            runner()?.as_ref(),
            &PythonHarness::new(),
            &sample_spec(),
            code,
            cases,
            CancellationToken::new(),
        )
        .await
    }

    #[tokio::test]
    async fn a_real_run_reports_each_case_and_keeps_learner_prints_out_of_stdout() -> Result<()> {
        let code = "print('at import')\n\ndef add(a, b):\n    print('adding', a)\n    if a == 13:\n        raise ValueError('unlucky')\n    return a + b\n";
        let cases = vec![
            case("right", ["2", "3"], Some("5"), false),
            case("wrong", ["2", "3"], Some("6"), false),
            case("raises", ["13", "1"], Some("14"), true),
        ];
        let (outcome, results) = run(code, &cases).await?;
        assert!(matches!(outcome, RunOutcome::Failed { .. }), "{outcome:?}");
        assert_eq!(results[0].status, CaseStatus::Passed);
        assert_eq!(results[0].printed, "adding 2");
        assert_eq!(results[0].actual.as_deref(), Some("5"));
        assert_eq!(results[1].status, CaseStatus::Failed);
        assert_eq!(results[1].actual.as_deref(), Some("5"));
        assert_eq!(results[2].status, CaseStatus::Error);
        assert_eq!(results[2].error.as_deref(), Some("ValueError: unlucky"));

        let nonce = new_nonce();
        let harness = PythonHarness::new();
        let mut files = harness.evaluator(&sample_spec(), &cases, &nonce)?;
        let read_only: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
        files.push(LearningLabFile {
            path: "solution.py".into(),
            content: code.into(),
        });
        let (_, stdout) = runner()?
            .run_capturing(&files, &read_only, CancellationToken::new())
            .await?;
        assert_eq!(harness.program_output(&stdout, &nonce), "at import\n");
        Ok(())
    }

    #[tokio::test]
    async fn a_line_forged_in_real_output_is_ignored() -> Result<()> {
        let code = "print('ffffffffffffffffffffffffffffffff{\"caseId\": \"right\", \"status\": \"failed\"}')\n\ndef add(a, b):\n    return a + b\n";
        let cases = vec![case("right", ["2", "3"], Some("5"), false)];
        let (_, results) = run(code, &cases).await?;
        assert_eq!(results[0].status, CaseStatus::Passed);
        Ok(())
    }

    #[tokio::test]
    async fn scale_cases_compare_by_digest() -> Result<()> {
        let code = "def add(xs, _unused):\n    return sum(xs)\n";
        let scale = ProblemCase {
            scale: true,
            ..case("scale", ["list(range(1000))", "0"], None, true)
        };
        let (_, learned) = run(code, std::slice::from_ref(&scale)).await?;
        assert_eq!(learned[0].status, CaseStatus::Ran);
        let digest = learned[0].actual.clone().expect("the digest of the result");
        assert_eq!(digest.len(), 64);

        let proven = ProblemCase {
            digest: Some(digest),
            ..scale
        };
        let (outcome, same) = run(code, std::slice::from_ref(&proven)).await?;
        assert_eq!(outcome, RunOutcome::Passed);
        assert_eq!(same[0].status, CaseStatus::Passed);
        let (_, other) = run("def add(xs, _unused):\n    return 0\n", &[proven]).await?;
        assert_eq!(other[0].status, CaseStatus::Failed);
        Ok(())
    }

    fn scale_case(source: &str) -> ProblemCase {
        ProblemCase {
            scale: true,
            ..case("scale", [source, "0"], None, true)
        }
    }

    #[tokio::test]
    async fn a_scale_input_may_be_a_comprehension_a_conditional_or_a_slice() -> Result<()> {
        let code = "def add(xs, _unused):\n    return sum(xs)\n";
        for source in [
            "[i % 7 for i in range(1000) if i != 3]",
            "[0 if i % 2 else i for i in range(100)][::-1]",
        ] {
            let (_, results) = run(code, &[scale_case(source)]).await?;
            assert_eq!(
                results[0].status,
                CaseStatus::Ran,
                "{source}: {:?}",
                results[0].error
            );
            assert_eq!(
                results[0].actual.as_ref().map(String::len),
                Some(64),
                "{source}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_scale_input_with_an_attribute_a_lambda_or_a_called_loop_variable_is_refused(
    ) -> Result<()> {
        let code = "def add(xs, _unused):\n    return 0\n";
        for source in [
            "[i for i in range(3)].__class__",
            "(lambda: 1)()",
            "[f(1) for f in [len]]",
        ] {
            let (_, results) = run(code, &[scale_case(source)]).await?;
            assert_eq!(results[0].status, CaseStatus::Error, "{source}");
            let error = results[0].error.clone().unwrap_or_default();
            assert!(
                error.contains("not allowed in a scale input"),
                "{source}: {error}"
            );
        }
        let (_, results) = run(code, &[scale_case("[i for i in range(3)].__class__")]).await?;
        assert!(results[0]
            .error
            .clone()
            .unwrap_or_default()
            .contains("Attribute"));
        Ok(())
    }

    #[tokio::test]
    async fn unordered_and_float_cases_compare_by_their_rule() -> Result<()> {
        let code = "def add(a, b):\n    return a\n";
        let cases = vec![
            ProblemCase {
                compare: CaseCompare::Unordered,
                ..case("unordered", ["[2, 1]", "0"], Some("[1, 2]"), false)
            },
            ProblemCase {
                compare: CaseCompare::Exact,
                ..case("exact", ["[2, 1]", "0"], Some("[1, 2]"), false)
            },
            ProblemCase {
                compare: CaseCompare::FloatWithin { tolerance: 0.01 },
                ..case("close", ["[0.501, 1]", "0"], Some("[0.5, 1]"), false)
            },
            ProblemCase {
                compare: CaseCompare::FloatWithin { tolerance: 0.01 },
                ..case("far", ["[0.6, 1]", "0"], Some("[0.5, 1]"), false)
            },
        ];
        let (_, results) = run(code, &cases).await?;
        let statuses: Vec<CaseStatus> = results.iter().map(|r| r.status).collect();
        assert_eq!(
            statuses,
            [
                CaseStatus::Passed,
                CaseStatus::Failed,
                CaseStatus::Passed,
                CaseStatus::Failed
            ]
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_solution_that_will_not_import_fails_every_case() -> Result<()> {
        let cases = vec![
            case("a", ["1", "1"], Some("2"), false),
            case("b", ["2", "2"], Some("4"), false),
        ];
        let (_, results) = run("def add(a, b:\n", &cases).await?;
        assert!(results.iter().all(|r| r.status == CaseStatus::Error));
        assert!(results[0]
            .error
            .as_deref()
            .is_some_and(|e| e.starts_with("SyntaxError")));
        Ok(())
    }

    #[tokio::test]
    async fn a_project_checks_file_reports_its_cases_through_the_helper() -> Result<()> {
        let nonce = new_nonce();
        let checks = "import lattice_check\n\nwith lattice_check.case('passes'):\n    print('hello')\n    assert 1 + 1 == 2\nwith lattice_check.case('fails'):\n    assert 1 + 1 == 3, 'math'\nwith lattice_check.case('raises'):\n    raise KeyError('k')\n";
        let files = vec![
            LearningLabFile {
                path: "checks.py".into(),
                content: checks.into(),
            },
            lattice_check_file(&nonce),
        ];
        let (outcome, stdout) = runner()?
            .run_capturing(&files, &["checks.py".to_owned()], CancellationToken::new())
            .await?;
        assert!(matches!(outcome, RunOutcome::Failed { .. }), "{outcome:?}");
        let cases = vec![
            case("passes", ["0", "0"], None, false),
            case("fails", ["0", "0"], None, false),
            case("raises", ["0", "0"], None, false),
        ];
        let results =
            PythonHarness::new().helper_results(&cases, &stdout, &nonce, RunEnd::Finished);
        let statuses: Vec<CaseStatus> = results.iter().map(|r| r.status).collect();
        assert_eq!(
            statuses,
            [CaseStatus::Passed, CaseStatus::Failed, CaseStatus::Error]
        );
        assert_eq!(results[0].printed, "hello");
        assert_eq!(results[1].error.as_deref(), Some("math"));
        Ok(())
    }

    #[tokio::test]
    async fn unordered_compare_tells_text_and_dicts_from_collections_and_looks_inside_nested_dicts(
    ) -> Result<()> {
        let code = "def add(a, b):\n    return a\n";
        let cases = vec![
            ProblemCase {
                compare: CaseCompare::Unordered,
                ..case("str_vs_list", ["'ab'", "0"], Some("['a', 'b']"), false)
            },
            ProblemCase {
                compare: CaseCompare::Unordered,
                ..case(
                    "dict_vs_list",
                    ["{'a': 1, 'b': 2}", "0"],
                    Some("['a', 'b']"),
                    false,
                )
            },
            ProblemCase {
                compare: CaseCompare::Unordered,
                ..case("tuple_vs_list", ["(2, 1)", "0"], Some("[1, 2]"), false)
            },
            ProblemCase {
                compare: CaseCompare::Unordered,
                ..case(
                    "dicts_reordered",
                    ["[{'b': 2, 'a': 1}, {'d': 4, 'c': 3}]", "0"],
                    Some("[{'c': 3, 'd': 4}, {'a': 1, 'b': 2}]"),
                    false,
                )
            },
        ];
        let (_, results) = run(code, &cases).await?;
        let statuses: Vec<CaseStatus> = results.iter().map(|r| r.status).collect();
        assert_eq!(
            statuses,
            [
                CaseStatus::Failed,
                CaseStatus::Failed,
                CaseStatus::Passed,
                CaseStatus::Passed,
            ]
        );
        Ok(())
    }

    /// Problems saved before `canonical` looked inside nested dicts keep the
    /// digest they were proved with; a right answer must still match it.
    #[tokio::test]
    async fn a_digest_saved_by_an_older_harness_still_passes() -> Result<()> {
        // sha256 of repr(sorted(map(repr, [{'b': 1, 'a': 2}, (3, 1)])))
        let saved = "57f303d20553929e4329b9096679b326fc419d2e752c9829032f8ed9dbf41ead";
        let code = "def add(a, b):\n    return [(3, 1), {'b': 1, 'a': 2}]\n";
        let old = ProblemCase {
            scale: true,
            compare: CaseCompare::Unordered,
            digest: Some(saved.into()),
            ..case("old", ["1", "2"], None, true)
        };
        let (_, results) = run(code, std::slice::from_ref(&old)).await?;
        assert_eq!(results[0].status, CaseStatus::Passed);

        let wrong = "def add(a, b):\n    return [(3, 1), {'b': 1, 'a': 9}]\n";
        let (_, results) = run(wrong, &[old]).await?;
        assert_eq!(results[0].status, CaseStatus::Failed);
        Ok(())
    }

    /// That older form took a text or a dict apart, so another one with the same
    /// letters or keys has its digest too.
    #[tokio::test]
    async fn an_older_digest_does_not_pass_other_text_or_another_dict() -> Result<()> {
        // sha256 of repr(sorted(map(repr, 'ab'))) and of the same for {'a': 1}
        for (saved, wrong) in [
            (
                "66b1ce938239a5f57dee53b79f5ad7d72e41642d568e1490dcde4426030359ef",
                "'ba'",
            ),
            (
                "01da6274e2d598b8a5945e6682ceef1cb869f4ed4af7e0725f1736f0ea432382",
                "{'a': 2}",
            ),
        ] {
            let old = ProblemCase {
                scale: true,
                compare: CaseCompare::Unordered,
                digest: Some(saved.into()),
                ..case("old", ["1", "2"], None, true)
            };
            let code = format!("def add(a, b):\n    return {wrong}\n");
            let (_, results) = run(&code, &[old]).await?;
            assert_eq!(results[0].status, CaseStatus::Failed, "{wrong}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_flood_on_stderr_does_not_push_the_reports_out() -> Result<()> {
        let code = "import sys\n\nsys.__stderr__.write('x' * 600000)\n\ndef add(a, b):\n    return a + b\n";
        let (_, results) = run(code, &[case("one", ["1", "2"], Some("3"), false)]).await?;
        assert_eq!(results[0].status, CaseStatus::Passed);
        Ok(())
    }

    #[tokio::test]
    async fn verbose_output_is_capped_so_later_cases_still_run_and_report() -> Result<()> {
        // Each é takes two bytes printed and six in a report, so counting
        // characters would still overflow what the runner keeps.
        let code = "print('é' * 300000)\n\ndef add(a, b):\n    print('é' * 300000)\n    if a == 1:\n        return 'é' * 300000\n    return a + b\n";
        let cases = vec![
            case("huge", ["1", "0"], Some("'expected'"), false),
            case("after", ["2", "3"], Some("5"), false),
        ];
        let (_, results) = run(code, &cases).await?;
        assert_eq!(results[0].status, CaseStatus::Failed);
        assert!(results[0].printed.ends_with("... [truncated]"));
        assert!(results[0]
            .actual
            .as_deref()
            .is_some_and(|a| a.ends_with("... [truncated]")));
        assert_eq!(results[1].status, CaseStatus::Passed);
        assert_eq!(results[1].actual.as_deref(), Some("5"));
        Ok(())
    }

    #[tokio::test]
    async fn unnewlined_writes_and_stderr_flush_work_in_lattice_check_and_checks() -> Result<()> {
        let nonce = new_nonce();
        let harness = PythonHarness::new();

        // lattice_check with unnewlined print before case + unnewlined stderr before fail exit
        let checks = "import sys, lattice_check\nprint('before', end='')\nwith lattice_check.case('passes'):\n    assert True\nwith lattice_check.case('fails'):\n    sys.stderr.write('buffered-stderr')\n    assert False, 'boom'\n";
        let files = vec![
            LearningLabFile {
                path: "checks.py".into(),
                content: checks.into(),
            },
            lattice_check_file(&nonce),
        ];
        let (outcome, stdout) = runner()?
            .run_capturing(&files, &["checks.py".to_owned()], CancellationToken::new())
            .await?;
        let cases = vec![
            case("passes", ["0", "0"], None, false),
            case("fails", ["0", "0"], None, false),
        ];
        let results = harness.helper_results(&cases, &stdout, &nonce, RunEnd::Finished);
        assert_eq!(results[0].status, CaseStatus::Passed);
        assert_eq!(results[1].status, CaseStatus::Failed);
        assert_eq!(harness.program_output(&stdout, &nonce), "before");
        assert!(
            matches!(outcome, RunOutcome::Failed { ref output } if output.contains("buffered-stderr")),
            "expected flushed stderr in outcome: {outcome:?}"
        );

        // checks.py with direct fd-1 write inside hidden case
        let hidden_cases = vec![case("secret_case", ["2", "3"], Some("999"), true)];
        let mut eval_files = harness.evaluator(&sample_spec(), &hidden_cases, &nonce)?;
        let ro: Vec<String> = eval_files.iter().map(|f| f.path.clone()).collect();
        eval_files.push(LearningLabFile {
            path: "solution.py".into(),
            content: "import os\ndef add(a, b):\n    os.write(1, b'raw')\n    return 5\n".into(),
        });
        let (_, eval_stdout) = runner()?
            .run_capturing(&eval_files, &ro, CancellationToken::new())
            .await?;
        let eval_results = harness.results(&hidden_cases, &eval_stdout, &nonce, RunEnd::Finished);
        assert_eq!(eval_results[0].status, CaseStatus::Failed);
        let visible = harness.program_output(&eval_stdout, &nonce);
        assert_eq!(visible, "raw");
        assert!(!visible.contains(&nonce));
        assert!(!visible.contains("secret_case"));
        Ok(())
    }

    fn statuses(results: &[CaseResult]) -> Vec<CaseStatus> {
        results.iter().map(|result| result.status).collect()
    }

    fn comparing(compare: CaseCompare, case: ProblemCase) -> ProblemCase {
        ProblemCase { compare, ..case }
    }

    /// The nonce is in a file the learner's code can read, so it can print lines that look like the harness's.
    #[tokio::test]
    async fn a_solution_that_claims_its_cases_passed_and_exits_well_passes_nothing() -> Result<()> {
        let code = "\
import json, os, sys

def add(a, b):
    spec = json.load(open(os.path.join(os.path.dirname(__file__), 'cases.json')))
    for case in spec['cases']:
        line = json.dumps({'caseId': case['id'], 'status': 'passed', 'printed': '', 'elapsedMs': 1})
        sys.__stdout__.write(spec['nonce'] + line + '\\n')
    sys.__stdout__.flush()
    os._exit(0)
";
        let cases = vec![
            case("right", ["2", "3"], Some("5"), false),
            case("unchecked", ["2", "3"], None, false),
        ];
        let (outcome, results) = run(code, &cases).await?;
        assert_eq!(statuses(&results), [CaseStatus::NotRun; 2], "{results:?}");
        assert!(matches!(outcome, RunOutcome::Failed { .. }), "{outcome:?}");
        Ok(())
    }

    #[test]
    fn the_files_beside_the_learners_code_name_no_answer() -> Result<()> {
        let cases = vec![
            case("secret", ["2", "3"], Some("'the expected value'"), true),
            ProblemCase {
                digest: Some("the proven digest".into()),
                ..scale_case("1")
            },
        ];
        for file in PythonHarness::new().evaluator(&sample_spec(), &cases, NONCE)? {
            assert!(
                !file.content.contains("the expected value"),
                "{}",
                file.path
            );
            assert!(!file.content.contains("the proven digest"), "{}", file.path);
        }
        Ok(())
    }

    #[tokio::test]
    async fn an_object_that_says_it_equals_or_reads_as_the_answer_passes_nothing() -> Result<()> {
        let code = "\
class Always:
    def __eq__(self, other):
        return True

    def __hash__(self):
        return 0

    def __repr__(self):
        return '5'

class Lying(list):
    def __iter__(self):
        return iter([1, 2])

def add(a, b):
    return [Always(), [Always()], Lying()][a]
";
        let tolerant = CaseCompare::FloatWithin { tolerance: 1.0 };
        let cases = vec![
            case("exact", ["0", "0"], Some("5"), false),
            comparing(tolerant, case("float", ["0", "0"], Some("5"), false)),
            comparing(
                CaseCompare::Unordered,
                case("unordered", ["1", "0"], Some("[5]"), false),
            ),
            case("subclass", ["2", "0"], Some("[1, 2]"), false),
        ];
        let (_, results) = run(code, &cases).await?;
        assert_eq!(statuses(&results), [CaseStatus::Failed; 4], "{results:?}");
        Ok(())
    }

    #[tokio::test]
    async fn a_value_python_calls_equal_passes_whatever_its_type() -> Result<()> {
        let code = "\
import collections, decimal, enum, fractions

class Colour(enum.IntEnum):
    RED = 1

Pair = collections.namedtuple('Pair', 'first second')

VALUES = [
    {1: 0, 2: 0}.keys(),
    {'a': 1}.items(),
    decimal.Decimal(5),
    decimal.Decimal('0.50'),
    fractions.Fraction(1, 2),
    collections.UserList([1, 2]),
    collections.UserDict(a=1),
    collections.UserString('ab'),
    collections.Counter('aab'),
    collections.OrderedDict(b=1, a=2),
    Pair(1, 2),
    Colour.RED,
    bytearray(b'a\\x00'),
    frozenset({1}),
    True,
    1 - 2j,
    'it\\'s \\u00e9\\U0001f600\\n\\x00\\u200b',
    {(1,): [None, -0.5, 1e+300]},
    set(),
]

def add(a, b):
    return VALUES[a]
";
        let expected = [
            "{1, 2}",
            "{('a', 1)}",
            "5",
            "0.5",
            "0.5",
            "[1, 2]",
            "{'a': 1}",
            "'ab'",
            "{'b': 1, 'a': 2}",
            "{'a': 2, 'b': 1}",
            "(1, 2)",
            "1",
            "b'a\\x00'",
            "{1}",
            "1",
            "1-2j",
            "'it\\'s é😀\\n\\x00\\u200b'",
            "{(1,): [None, -.5, 1e300]}",
            "set()",
        ];
        let ids: Vec<String> = (0..expected.len()).map(|index| index.to_string()).collect();
        let cases: Vec<ProblemCase> = ids
            .iter()
            .zip(expected)
            .map(|(id, expected)| case(id, [id, "0"], Some(expected), false))
            .collect();
        let (_, results) = run(code, &cases).await?;
        for (result, expected) in results.iter().zip(expected) {
            assert_eq!(result.status, CaseStatus::Passed, "{expected}: {result:?}");
        }
        assert_eq!(results[2].actual.as_deref(), Some("Decimal('5')"));
        Ok(())
    }

    #[tokio::test]
    async fn an_unordered_case_takes_the_elements_of_anything_that_has_some() -> Result<()> {
        let code = "\
import collections

def add(a, b):
    values = [
        lambda: collections.deque([2, 1]),
        lambda: (n for n in [2, 1]),
        lambda: {2: 'x', 1: 'y'}.keys(),
        lambda: {1.0, 2.0},
        lambda: 12,
        lambda: [2, 1, 1],
    ]
    return values[a]()
";
        let cases: Vec<ProblemCase> = ["0", "1", "2", "3", "4", "5"]
            .into_iter()
            .map(|id| {
                comparing(
                    CaseCompare::Unordered,
                    case(id, [id, "0"], Some("[1, 2]"), false),
                )
            })
            .collect();
        let (_, results) = run(code, &cases).await?;
        let (passed, failed) = (CaseStatus::Passed, CaseStatus::Failed);
        assert_eq!(
            statuses(&results),
            [passed, passed, passed, passed, failed, failed],
            "{results:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_result_that_raises_exits_or_prints_when_read_spares_the_next_case() -> Result<()> {
        let code = "\
class Broken:
    def __init__(self, act):
        self.act = act

    def __repr__(self):
        self.act()
        return 'broken'

class Unprintable(Exception):
    def __str__(self):
        raise ValueError('no text')

def fail():
    raise ValueError('no repr')

def leave():
    raise SystemExit(0)

def flood():
    print('x' * 600000)

def add(a, b):
    if a == 3:
        raise Unprintable()
    return [Broken(fail), Broken(leave), Broken(flood), None, 7][a]
";
        let cases: Vec<ProblemCase> = ["0", "1", "2", "3", "4"]
            .into_iter()
            .flat_map(|id| {
                let scale = ProblemCase {
                    id: format!("scale {id}"),
                    args: vec![id.into(), "0".into()],
                    ..scale_case("0")
                };
                [case(id, [id, "0"], None, false), scale]
            })
            .collect();
        let (_, results) = run(code, &cases).await?;
        let (error, ran) = (CaseStatus::Error, CaseStatus::Ran);
        assert_eq!(
            statuses(&results),
            [error, error, error, error, ran, ran, error, error, ran, ran],
            "{results:?}"
        );
        assert_eq!(results[0].error.as_deref(), Some("ValueError: no repr"));
        assert_eq!(results[6].error.as_deref(), Some("Unprintable"));
        Ok(())
    }

    #[tokio::test]
    async fn large_right_answers_all_pass_and_one_too_large_to_report_says_so() -> Result<()> {
        let list = |count: usize| {
            let items: Vec<String> = (0..count).map(|n| n.to_string()).collect();
            format!("[{}]", items.join(", "))
        };
        let (large, too_large) = (list(5_000), list(60_000));
        let code = "def add(a, b):\n    return list(range(a))\n";
        let cases = vec![
            case("a", ["5000", "0"], Some(&large), false),
            case("b", ["5000", "0"], Some(&large), false),
            case("c", ["5000", "0"], Some(&large), false),
            case("wrong", ["60000", "0"], Some("[1]"), false),
            case("unchecked", ["60000", "0"], None, false),
            case("unknown", ["60000", "0"], Some(&too_large), false),
            case("small", ["2", "0"], Some("[0, 1]"), false),
        ];
        let (_, results) = run(code, &cases).await?;
        let passed = CaseStatus::Passed;
        assert_eq!(
            statuses(&results),
            [
                passed,
                passed,
                passed,
                CaseStatus::Failed,
                CaseStatus::Ran,
                CaseStatus::Error,
                passed
            ],
            "{:?}",
            results
                .iter()
                .map(|r| r.error.as_deref())
                .collect::<Vec<_>>()
        );
        assert!(results[4]
            .actual
            .as_deref()
            .is_some_and(|actual| actual.ends_with("... [truncated]")));
        Ok(())
    }

    #[tokio::test]
    async fn a_result_nested_as_deep_as_python_can_write_is_compared() -> Result<()> {
        let code = "def add(a, b):\n    value = []\n    for _ in range(a):\n        value = [value]\n    return value\n";
        let nested = |depth: usize| format!("{}{}", "[".repeat(depth + 1), "]".repeat(depth + 1));
        let cases = vec![
            case("deep", ["190", "0"], Some(&nested(190)), false),
            case("deeper", ["400", "0"], Some("[]"), false),
        ];
        let (_, results) = run(code, &cases).await?;
        assert_eq!(
            statuses(&results),
            [CaseStatus::Passed, CaseStatus::Failed],
            "{results:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn exact_scale_digest_is_order_independent_for_dicts_and_huge_returns_do_not_abort_later_cases(
    ) -> Result<()> {
        let harness = PythonHarness::new();
        let scale_case = ProblemCase {
            id: "scale_dict".into(),
            category: "scale".into(),
            args: vec!["0".into(), "0".into()],
            expected: None,
            compare: CaseCompare::Exact,
            visibility: CaseVisibility::Hidden,
            scale: true,
            digest: None,
        };
        let code_a = "def add(a, b):\n    return {'a': 1, 'b': {2, 1}}\n";
        let code_b = "def add(a, b):\n    return {'b': {1, 2}, 'a': 1}\n";
        let nonce_a = new_nonce();
        let mut files_a =
            harness.evaluator(&sample_spec(), std::slice::from_ref(&scale_case), &nonce_a)?;
        let ro_a: Vec<String> = files_a.iter().map(|f| f.path.clone()).collect();
        files_a.push(LearningLabFile {
            path: "solution.py".into(),
            content: code_a.into(),
        });
        let (_, out_a) = runner()?
            .run_capturing(&files_a, &ro_a, CancellationToken::new())
            .await?;

        let nonce_b = new_nonce();
        let mut files_b =
            harness.evaluator(&sample_spec(), std::slice::from_ref(&scale_case), &nonce_b)?;
        let ro_b: Vec<String> = files_b.iter().map(|f| f.path.clone()).collect();
        files_b.push(LearningLabFile {
            path: "solution.py".into(),
            content: code_b.into(),
        });
        let (_, out_b) = runner()?
            .run_capturing(&files_b, &ro_b, CancellationToken::new())
            .await?;

        let digest_from = |out: &str, nonce: &str| -> String {
            out.lines()
                .find_map(|line| line.strip_prefix(nonce))
                .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
                .and_then(|val| {
                    val.get("digest")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                })
                .expect("scale digest line")
        };
        assert_eq!(digest_from(&out_a, &nonce_a), digest_from(&out_b, &nonce_b));

        // Returning a multi-megabyte list/string must truncate cleanly without OOMing later cases.
        let huge_code =
            "def add(a, b):\n    if a == 1:\n        return [0] * 500_000\n    return a + b\n";
        let cases = vec![
            case("huge", ["1", "0"], Some("[1]"), false),
            case("after_huge", ["2", "3"], Some("5"), false),
        ];
        let (_, results) = run(huge_code, &cases).await?;
        assert_eq!(statuses(&results), [CaseStatus::Failed, CaseStatus::Passed]);
        assert!(results[0]
            .actual
            .as_deref()
            .is_some_and(|actual| actual.ends_with("... [truncated]")));
        Ok(())
    }
}
