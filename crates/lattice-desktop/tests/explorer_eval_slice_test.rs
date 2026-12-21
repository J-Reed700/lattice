//! Vertical-slice integration tests exercising Explorer's real filesystem tools,
//! file-reference resolution, path-traversal boundaries, and per-folder hybrid
//! index against the committed `evals/explorer/corpus/` fixture and `tasks-v1.json`.

use anyhow::{bail, ensure, Context, Result};
use lattice::features::explorer::file_refs::{self, FileNames};
use lattice::features::explorer::fs;
use lattice::features::explorer::index::dto::{FolderIndexState, FolderIndexStatusDto};
use lattice::features::explorer::index::manager::{FolderIndexManager, ManagerConfig};
use lattice::features::explorer::index::run::Limits;
use lattice::features::explorer::index::{tool as folder_index_tool, FOLDER_INDEX};
use lattice::features::explorer::tools;
use lattice::features::search::trait_def::HybridSearchUseCaseFactory;
use lattice::infrastructure::passage_index::testing::{FakeEmbedder, FixedEmbedders};
use lattice_core::application::contracts::tools::explorer::{
    TOOL_FIND_FILES, TOOL_LIST_DIRECTORY, TOOL_READ_FILE, TOOL_SEARCH_FILES, TOOL_SEARCH_FOLDER,
};
use lattice_core::application::contracts::tools::FunctionCall;
use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::application::services::model_contract::reply::{
    self, Lines, Markers, Piece, Place, Reference,
};
use lattice_core::application::services::model_contract::shown::Kind;
use lattice_core::application::services::tool_handles::FolderFile;
use lattice_core::shared::fs::scope::Scope;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::JobRuntime;
use lattice_core::shared::testing::sqlite::migrated_in_memory;
use lattice_core::shared::AppError;
use serde::Deserialize;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Deserialize)]
struct EvalDataset {
    tasks: Vec<EvalTask>,
}

#[derive(Debug, Deserialize)]
struct EvalTask {
    id: String,
    category: String,
    #[serde(default)]
    must_abstain: bool,
    #[serde(default)]
    evidence: Vec<EvidenceSpan>,
}

#[derive(Debug, Deserialize)]
struct EvidenceSpan {
    path: String,
    start_line: u32,
    end_line: u32,
    snippet: String,
}

fn eval_dir() -> Result<PathBuf> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .context("CARGO_MANIFEST_DIR should sit two levels below workspace root")?;
    Ok(repo_root.join("evals").join("explorer"))
}

fn load_eval_fixture() -> Result<(EvalDataset, Scope)> {
    let dir = eval_dir()?;
    let dataset_path = dir.join("tasks-v1.json");
    let raw = std::fs::read_to_string(&dataset_path)
        .with_context(|| format!("failed to read {}", dataset_path.display()))?;
    let dataset: EvalDataset = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse {}", dataset_path.display()))?;
    let corpus_dir = dir.join("corpus");
    let scope = Scope::open_path(&corpus_dir)
        .with_context(|| format!("failed to open corpus scope {}", corpus_dir.display()))?;
    Ok((dataset, scope))
}

async fn wait_for_index_ready(
    manager: &FolderIndexManager,
    jobs: &JobRuntime,
    root: &str,
) -> Result<FolderIndexStatusDto> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = manager.status(root).await?;
        let live = jobs.store().live(FOLDER_INDEX).await?;
        let moving = matches!(
            status.state,
            FolderIndexState::Scanning | FolderIndexState::Indexing
        );
        if live.is_empty() && !moving {
            return Ok(status);
        }
        if Instant::now() > deadline {
            bail!(
                "folder index did not settle within 30s (state={:?}, live_jobs={})",
                status.state,
                live.len()
            );
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

#[tokio::test]
async fn explorer_tools_discover_and_read_every_eval_evidence_span() -> Result<()> {
    let (dataset, scope) = load_eval_fixture()?;
    ensure!(
        dataset.tasks.len() >= 20,
        "expected at least 20 eval tasks, got {}",
        dataset.tasks.len()
    );

    let turn_names = Arc::new(TurnNames::unstored());
    let names = FileNames::new(Arc::clone(&turn_names));

    // Root directory listing exposes all top-level corpus folders and README.
    let listing = tools::run(&scope, &names, TOOL_LIST_DIRECTORY, &json!({}), 16_000)?;
    for expected_entry in ["config/", "db/", "docs/", "src/", "web/", "README.md"] {
        ensure!(
            listing.contains(expected_entry),
            "root listing missing {expected_entry}: {listing}"
        );
    }

    // `find_files` discovers both mod.rs files and both SQL files.
    let mod_files = tools::run(
        &scope,
        &names,
        TOOL_FIND_FILES,
        &json!({ "pattern": "*mod.rs" }),
        16_000,
    )?;
    ensure!(
        mod_files.contains("src/billing/mod.rs") && mod_files.contains("src/ledger/mod.rs"),
        "expected both mod.rs files in find_files output: {mod_files}"
    );

    let sql_files = tools::run(
        &scope,
        &names,
        TOOL_FIND_FILES,
        &json!({ "pattern": "*.sql" }),
        16_000,
    )?;
    ensure!(
        sql_files.contains("db/schema.sql") && sql_files.contains("db/queries.sql"),
        "expected both SQL files in find_files output: {sql_files}"
    );

    // Path disambiguation via `locate_file`: bare `mod.rs` yields both, directory-qualified resolves uniquely.
    let bare_mods = fs::locate_file(&scope, "mod.rs")?;
    assert_eq!(bare_mods, vec!["src/ledger/mod.rs", "src/billing/mod.rs"]);
    assert_eq!(
        fs::locate_file(&scope, "billing/mod.rs")?,
        vec!["src/billing/mod.rs"]
    );
    assert_eq!(
        fs::locate_file(&scope, "ledger/mod.rs")?,
        vec!["src/ledger/mod.rs"]
    );

    let markers = Markers::new().of_lines::<FolderFile>(Place::Inline);
    let mut verified_spans = 0usize;

    for task in &dataset.tasks {
        if task.must_abstain || task.category == "abstain" {
            ensure!(
                task.evidence.is_empty(),
                "abstain task {} should not carry required evidence",
                task.id
            );
            continue;
        }
        ensure!(
            !task.evidence.is_empty(),
            "answerable task {} must define at least one evidence span",
            task.id
        );

        for ev in &task.evidence {
            // 1. Exact path resolution through Explorer's locator.
            let located = fs::locate_file(&scope, &ev.path)?;
            assert_eq!(
                located,
                vec![ev.path.clone()],
                "task {} evidence path {} failed unique locate",
                task.id,
                ev.path
            );

            // 2. `read_file` at the exact declared line window returns the verbatim snippet.
            let read_out = tools::run(
                &scope,
                &names,
                TOOL_READ_FILE,
                &json!({
                    "path": ev.path,
                    "start_line": ev.start_line,
                    "end_line": ev.end_line,
                }),
                16_000,
            )?;
            ensure!(
                read_out.contains(&ev.path) && read_out.contains(&ev.snippet),
                "task {} read_file {}:{}-{} missing snippet {:?}\noutput:\n{}",
                task.id,
                ev.path,
                ev.start_line,
                ev.end_line,
                ev.snippet,
                read_out
            );

            // 3. `search_files` finds the exact verbatim snippet inside the declared file.
            let search_out = tools::run(
                &scope,
                &names,
                TOOL_SEARCH_FILES,
                &json!({
                    "query": ev.snippet,
                    "path": ev.path,
                }),
                16_000,
            )?;
            ensure!(
                !search_out.starts_with("No matches")
                    && search_out.contains(&ev.path)
                    && search_out.contains(&ev.snippet),
                "task {} search_files for {:?} in {} missed:\n{}",
                task.id,
                ev.snippet,
                ev.path,
                search_out
            );

            // 4. `file_refs` rewrites `path:start-end` into `[fN:start-end]` and resolves lines back from disk.
            let citation = format!("See `{}:{}-{}`.", ev.path, ev.start_line, ev.end_line);
            let rewritten = file_refs::rewrite_old_references(&citation, &names)?;
            let refs: Vec<Reference> = turn_names
                .with(|shown| reply::split(shown, markers.clone(), &rewritten))
                .into_iter()
                .filter_map(|piece| match piece {
                    Piece::Reference(reference) => Some(reference),
                    Piece::Text(_) => None,
                })
                .collect();
            let first_ref = refs
                .first()
                .with_context(|| format!("expected resolved marker for {rewritten}"))?;
            let resolved = file_refs::lines_of(&scope, first_ref)?
                .with_context(|| format!("expected line contents for {rewritten}"))?;
            assert_eq!(resolved.path, ev.path);
            assert_eq!(
                resolved.lines,
                Lines {
                    first: ev.start_line,
                    last: ev.end_line,
                }
            );
            ensure!(
                resolved.text.contains(&ev.snippet),
                "task {} file_refs::lines_of {}:{}-{} missing snippet {:?}",
                task.id,
                ev.path,
                ev.start_line,
                ev.end_line,
                ev.snippet
            );

            verified_spans += 1;
        }
    }

    ensure!(
        verified_spans >= 25,
        "expected broad evidence coverage across tasks-v1.json, verified {verified_spans}"
    );

    // Out-of-bounds line reads are refused by both `read_file` and `file_refs::lines_of`.
    let oob_read = tools::run(
        &scope,
        &names,
        TOOL_READ_FILE,
        &json!({ "path": "config/defaults.toml", "start_line": 500 }),
        4_000,
    );
    ensure!(
        oob_read.is_err(),
        "expected start_line past EOF to return error"
    );

    let oob_ref = Reference {
        prefix: FolderFile::PREFIX,
        number: 1,
        reference: json!("config/defaults.toml"),
        drawn: FolderFile::DRAWN,
        lines: Some(Lines {
            first: 1,
            last: 500,
        }),
    };
    ensure!(
        file_refs::lines_of(&scope, &oob_ref).is_err(),
        "expected out-of-bounds file_refs::lines_of to return error"
    );

    Ok(())
}

#[tokio::test]
async fn explorer_folder_index_and_search_folder_retrieve_eval_corpus() -> Result<()> {
    let (_dataset, scope) = load_eval_fixture()?;
    let temp = tempfile::tempdir()?;
    let base_dir = std::fs::canonicalize(temp.path())?.join("folder-index");

    let config = ManagerConfig {
        base_dir,
        home: None,
        limits: Limits {
            batch_size: 8,
            save_every: 16,
        },
        debounce: Duration::from_millis(100),
    };

    let pool = migrated_in_memory().await?;
    let jobs = JobRuntime::with_poll_interval(Database::new(pool), Duration::from_millis(25));
    let embedder = FakeEmbedder::new("explorer-eval-deterministic-v1");
    let manager = FolderIndexManager::new(
        config,
        FixedEmbedders::new(Some(embedder)),
        Arc::new(HybridSearchUseCaseFactory),
        Arc::clone(&jobs),
        Arc::default(),
        Arc::default(),
    );
    let failures = jobs.register_all(vec![manager.job_kind()]).await;
    ensure!(
        failures.is_empty(),
        "job registration failures: {failures:?}"
    );

    let corpus_root_str = scope.root_string();
    manager.open(&corpus_root_str).await?;
    let status = wait_for_index_ready(&manager, &jobs, &corpus_root_str).await?;
    assert_eq!(
        status.state,
        FolderIndexState::Ready,
        "index status: {status:?}"
    );
    ensure!(
        status.files_total >= 10,
        "expected all 10 corpus files indexed, got {}",
        status.files_total
    );
    assert_eq!(status.files_indexed, status.files_total);
    ensure!(
        status.passages_embedded > 0,
        "expected embedded passages > 0"
    );

    let search = manager
        .search_for(scope.root())
        .await
        .context("expected FolderSearch to be ready after indexing")?;

    // Turn tool registration exposes all five Explorer tools once the index has passages.
    let mut turn_tools = Vec::new();
    tools::add_to_turn(&mut turn_tools, true);
    let tool_names: Vec<&str> = turn_tools.iter().map(|t| t.name.as_str()).collect();
    for expected in [
        TOOL_LIST_DIRECTORY,
        TOOL_READ_FILE,
        TOOL_SEARCH_FILES,
        TOOL_FIND_FILES,
        TOOL_SEARCH_FOLDER,
    ] {
        ensure!(
            tool_names.contains(&expected),
            "turn tools missing {expected}: {tool_names:?}"
        );
    }

    let names = FileNames::new(Arc::new(TurnNames::unstored()));
    let probes = [
        (
            "effective_grace_period_days ENTERPRISE_GRACE_PERIOD_DAYS",
            "src/config.rs",
        ),
        (
            "is_overdue schedule_dunning compute_invoice_total_cents",
            "src/billing/mod.rs",
        ),
        (
            "is_before_payout_cutoff post_settlement reverse_entry",
            "src/ledger/mod.rs",
        ),
        (
            "should_dead_letter MAX_DEAD_LETTER_REASON_BYTES",
            "src/scheduler/retry.rs",
        ),
        (
            "claim_next_dunning_job ledger_trial_balance",
            "db/queries.sql",
        ),
        (
            "MeridianClient formatCents IDEMPOTENCY_HEADER",
            "web/client.ts",
        ),
        (
            "X-Meridian-Signature-256 timestamp_tolerance_secs",
            "docs/webhooks.json",
        ),
    ];

    for (query, expected_path) in probes {
        let hits = search.search(query, None, 5).await?;
        ensure!(
            hits.iter().any(|hit| hit.path == expected_path),
            "hybrid FolderSearch for {query:?} did not return {expected_path}; got {:?}",
            hits.iter().map(|h| h.path.as_str()).collect::<Vec<_>>()
        );

        let rendered =
            folder_index_tool::run(&search, &names, &json!({ "query": query }), 16_000).await?;
        ensure!(
            rendered.contains(expected_path),
            "search_folder tool output for {query:?} missing {expected_path}:\n{rendered}"
        );
    }

    // Path-prefixed hybrid search stays confined to `src/ledger/` (does not bleed `src/billing/mod.rs`).
    let ledger_only = search
        .search("post_settlement currency", Some("src/ledger"), 5)
        .await?;
    ensure!(
        !ledger_only.is_empty(),
        "expected hits under src/ledger prefix"
    );
    for hit in &ledger_only {
        ensure!(
            Path::new(&hit.path).starts_with("src/ledger"),
            "prefix-scoped hit escaped src/ledger: {}",
            hit.path
        );
    }

    manager.shutdown().await;
    jobs.close();
    jobs.drain().await;
    Ok(())
}

#[tokio::test]
async fn explorer_rejects_path_traversal_outside_eval_corpus() -> Result<()> {
    let (_dataset, scope) = load_eval_fixture()?;
    let names = FileNames::new(Arc::new(TurnNames::unstored()));

    for escaped in [
        "../tasks-v1.json",
        "../../README.md",
        "src/../../tasks-v1.json",
        "/etc/passwd",
    ] {
        ensure!(
            fs::read_file(&scope, escaped).is_err(),
            "fs::read_file must reject {escaped}"
        );

        let read_res = tools::execute(
            &scope,
            &names,
            FunctionCall::new("traverse-read", TOOL_READ_FILE, json!({ "path": escaped })),
            8_000,
        )
        .await?;
        ensure!(
            !read_res.success && read_res.error_code.as_deref() == Some("explorer_error"),
            "tools::execute(read_file, {escaped}) must return explorer_error, got {read_res:?}"
        );
    }

    for parent_ref in ["../tasks-v1.json", "src/../../tasks-v1.json"] {
        let located = fs::locate_file(&scope, parent_ref);
        ensure!(
            matches!(located, Err(AppError::PermissionDenied(_))),
            "fs::locate_file({parent_ref}) must return PermissionDenied, got {located:?}"
        );
    }

    ensure!(
        fs::list_dir(&scope, "..").is_err(),
        "fs::list_dir must reject parent directory"
    );

    let list_res = tools::execute(
        &scope,
        &names,
        FunctionCall::new(
            "traverse-list",
            TOOL_LIST_DIRECTORY,
            json!({ "path": ".." }),
        ),
        8_000,
    )
    .await?;
    ensure!(
        !list_res.success,
        "tools::execute(list_directory, ..) must fail"
    );

    let search_res = tools::execute(
        &scope,
        &names,
        FunctionCall::new(
            "traverse-search",
            TOOL_SEARCH_FILES,
            json!({ "query": "exp-direct-01", "path": ".." }),
        ),
        8_000,
    )
    .await?;
    ensure!(
        !search_res.success,
        "tools::execute(search_files, path=..) must fail"
    );

    let forged_ref = Reference {
        prefix: FolderFile::PREFIX,
        number: 99,
        reference: json!("../tasks-v1.json"),
        drawn: FolderFile::DRAWN,
        lines: Some(Lines { first: 1, last: 5 }),
    };
    ensure!(
        file_refs::lines_of(&scope, &forged_ref).is_err(),
        "file_refs::lines_of must reject traversal reference"
    );

    Ok(())
}
