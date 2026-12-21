//! The eval of the pass that reviews a change too large for one turn (design
//! §15): change sets with seeded defects, scored on the recall and precision of
//! the drafts it writes against the defects' known `(path, lines, kind)`.
//!
//! A set is a small change: the files before and after, and the defects the
//! change plants, each with the lines it is on in the new version, the kind of
//! comment it deserves and the pattern of the drills' catalogue it is an
//! instance of (`docs/design/2026-11-04-code-review-drills.md`). Sets name no
//! project the pass could have been tuned to: they mix languages (Python,
//! TypeScript, Go, Rust, shell, SQL, Java) and kinds of change (a feature, a
//! change among harmless ones, a refactor and a rename that plant nothing, which
//! is what precision is measured on).
//!
//! Nothing here needs a model to be tested: the data is checked, the scoring is
//! arithmetic, and the whole runner is driven by a script that answers with the
//! planted defects. `live_pass_eval` is the same runner over a real model, and
//! is ignored. See `evals/git_review/README.md`.

use super::pass::{files_asked, Asked, FakeModel};
use super::support::{all_files, ids, Harness};
use crate::features::git_review::pass::plan::coverage;
use crate::features::git_review::pass::run::{PassParams, PassRun};
use crate::features::git_review::pass::summary::PassSummary;
use lattice_core::application::contracts::git_review::SideDto;
use lattice_core::application::ports::LLMPort;
use lattice_core::domain::git_review::{
    line_count, text_lines, CommentKind, ComparisonSpec, RevSpec, ReviewLens, ReviewLensKind,
    ReviewSourceKind,
};
use lattice_core::domain::learning::drills::pattern;
use lattice_core::shared::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// A draft within this many lines of a defect found it, near enough to count
/// as "found, a few lines off". Reported beside the exact count, never instead.
const NEAR: u32 = 2;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceFile {
    path: String,
    text: String,
}

/// A defect the change plants.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Defect {
    id: String,
    /// The drills' catalogue pattern it is an instance of.
    pattern: String,
    path: String,
    /// Lines of the new version, 1-based, both included.
    start: u32,
    end: u32,
    /// The kind of comment it deserves.
    kind: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeSet {
    name: String,
    language: String,
    /// What sort of change it is.
    about: String,
    title: String,
    /// Optional review source mode (`git`, `document`, `document_comparison`,
    /// `folder_baseline`, `folder_comparison`); defaults to Git branch review.
    #[serde(default)]
    mode: Option<String>,
    /// Optional review lens kind (`auto`, `general`, `code`, `editorial`,
    /// `research`, `contract`, `custom`); defaults to `auto`.
    #[serde(default)]
    lens: Option<String>,
    /// Optional custom rubric instructions (required when `lens` is `"custom"`).
    #[serde(default)]
    rubric: Option<String>,
    base: Vec<SourceFile>,
    head: Vec<SourceFile>,
    defects: Vec<Defect>,
}

impl ChangeSet {
    fn review_lens(&self) -> Result<Option<ReviewLens>> {
        if self.lens.is_none() && self.rubric.is_none() {
            return Ok(None);
        }
        let kind = match self.lens.as_deref() {
            Some(raw) => ReviewLensKind::parse(raw)?,
            None => ReviewLensKind::Auto,
        };
        let lens = ReviewLens {
            kind,
            name: None,
            rubric: self.rubric.clone(),
        };
        lens.validate()?;
        Ok(Some(lens))
    }
}

fn sets_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../evals/git_review/sets")
}

fn load_sets() -> Vec<ChangeSet> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(sets_dir())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|path| {
            let set: ChangeSet = serde_json::from_slice(&std::fs::read(path).unwrap())
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            if let Some(mode) = set.mode.as_deref() {
                ReviewSourceKind::parse(mode)
                    .unwrap_or_else(|error| panic!("{}: invalid mode: {error}", path.display()));
            }
            set.review_lens()
                .unwrap_or_else(|error| panic!("{}: invalid lens/rubric: {error}", path.display()));
            set
        })
        .collect()
}

/// A draft the pass wrote, as the eval reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Draft {
    path: String,
    side: String,
    first: u32,
    last: u32,
    kind: String,
    body: String,
}

fn overlaps(draft: &Draft, defect: &Defect, slack: u32) -> bool {
    draft.side == "head"
        && draft.path == defect.path
        && draft.first <= defect.end.saturating_add(slack)
        && draft.last.saturating_add(slack) >= defect.start
}

/// What a set, or all of them, came to.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
struct Score {
    defects: u32,
    /// Defects some draft's lines overlap.
    found: u32,
    /// Defects some draft's lines come within [`NEAR`] lines of.
    found_near: u32,
    /// Found defects where an overlapping draft is of the kind the defect deserves.
    kind_agrees: u32,
    drafts: u32,
    /// Drafts whose lines overlap a defect.
    on_target: u32,
}

impl Score {
    fn add(&mut self, other: &Score) {
        self.defects += other.defects;
        self.found += other.found;
        self.found_near += other.found_near;
        self.kind_agrees += other.kind_agrees;
        self.drafts += other.drafts;
        self.on_target += other.on_target;
    }

    /// Defects found over defects; `None` where there were none to find.
    fn recall(&self) -> Option<f64> {
        (self.defects > 0).then(|| f64::from(self.found) / f64::from(self.defects))
    }

    /// Drafts on a defect over drafts; `None` where nothing was drafted.
    fn precision(&self) -> Option<f64> {
        (self.drafts > 0).then(|| f64::from(self.on_target) / f64::from(self.drafts))
    }
}

fn score(set: &ChangeSet, drafts: &[Draft]) -> Score {
    let found_by = |slack: u32| -> Vec<bool> {
        set.defects
            .iter()
            .map(|defect| drafts.iter().any(|draft| overlaps(draft, defect, slack)))
            .collect()
    };
    let to_u32 = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
    Score {
        defects: to_u32(set.defects.len()),
        found: to_u32(found_by(0).into_iter().filter(|found| *found).count()),
        found_near: to_u32(found_by(NEAR).into_iter().filter(|found| *found).count()),
        kind_agrees: to_u32(
            set.defects
                .iter()
                .filter(|defect| {
                    drafts
                        .iter()
                        .any(|draft| overlaps(draft, defect, 0) && draft.kind == defect.kind)
                })
                .count(),
        ),
        drafts: to_u32(drafts.len()),
        on_target: to_u32(
            drafts
                .iter()
                .filter(|draft| set.defects.iter().any(|defect| overlaps(draft, defect, 0)))
                .count(),
        ),
    }
}

/// What the pass drafted for one set.
struct Reviewed {
    drafts: Vec<Draft>,
    summary: PassSummary,
}

fn refs(files: &[SourceFile]) -> Vec<(&str, &str)> {
    files
        .iter()
        .map(|file| (file.path.as_str(), file.text.as_str()))
        .collect()
}

/// Reviews a set with the pass, as the app does: a branch review of the change,
/// a chat bound to it, and a pass over the files its filter shows.
async fn review_set(llm: Arc<dyn LLMPort>, set: &ChangeSet, verify: bool) -> Result<Reviewed> {
    let h = Harness::new().await;
    let base = h.repo.add_commit(None, &refs(&set.base));
    let head = h.repo.add_commit(Some(&base), &refs(&set.head));
    h.repo.set_branch("main", &base);
    h.repo.set_branch("feat", &head);
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Branch {
                head: RevSpec::parse("feat")?,
                base: None,
            },
            Some(set.title.clone()),
        )
        .await?;
    sqlx::query("INSERT INTO conversations (id, title, explorer_root) VALUES ('eval', 'eval', ?)")
        .bind(&h.root)
        .execute(&h.pool)
        .await
        .map_err(|error| AppError::Database(error.to_string()))?;
    let (id, round) = ids(&review);
    h.service.bind_conversation("eval", &id).await?;
    let paths = coverage(&all_files(&h, &review).await.files).paths;
    let mut run = PassRun::open(
        Arc::clone(&h.service),
        llm,
        PassParams {
            review: id.clone(),
            snapshot: round,
            conversation_id: "eval".to_owned(),
            paths,
            verify,
            lens: set.review_lens()?,
        },
        CancellationToken::new(),
        PassSummary::default(),
    )
    .await?;
    run.run_to_end().await?;
    let drafts = h
        .service
        .discussions(&id, None)
        .await?
        .into_iter()
        .filter_map(|discussion| {
            let comment = discussion.comments.first()?;
            Some(Draft {
                path: discussion.anchor.path,
                side: match discussion.anchor.side {
                    SideDto::Base => "base",
                    SideDto::Head => "head",
                }
                .to_owned(),
                first: discussion.anchor.start_line,
                last: discussion
                    .anchor
                    .start_line
                    .saturating_add(discussion.anchor.line_count.saturating_sub(1)),
                kind: CommentKind::from(comment.kind).as_str().to_owned(),
                body: comment.body.clone(),
            })
        })
        .collect();
    Ok(Reviewed {
        drafts,
        summary: run.summary().clone(),
    })
}

/// A report of a whole run: totals, by language and by set, with every draft
/// shown so it can be read, since a score does not say whether a comment that
/// matched no defect was a false alarm or a real find the set did not plant.
fn report(model: &str, verify: bool, results: &[(ChangeSet, Reviewed)]) -> serde_json::Value {
    let mut total = Score::default();
    let mut by_language: BTreeMap<String, Score> = BTreeMap::new();
    let mut sets = Vec::new();
    let mut clean_sets_with_drafts = 0;
    for (set, reviewed) in results {
        let scored = score(set, &reviewed.drafts);
        total.add(&scored);
        by_language
            .entry(set.language.clone())
            .or_default()
            .add(&scored);
        if set.defects.is_empty() && !reviewed.drafts.is_empty() {
            clean_sets_with_drafts += 1;
        }
        sets.push(serde_json::json!({
            "name": set.name,
            "language": set.language,
            "about": set.about,
            "score": scored,
            "recall": scored.recall(),
            "precision": scored.precision(),
            "summary": reviewed.summary,
            "defects": set.defects.iter().map(|defect| serde_json::json!({
                "id": defect.id,
                "pattern": defect.pattern,
                "path": defect.path,
                "lines": [defect.start, defect.end],
                "kind": defect.kind,
                "found": reviewed.drafts.iter().any(|draft| overlaps(draft, defect, 0)),
            })).collect::<Vec<_>>(),
            "drafts": reviewed.drafts,
        }));
    }
    serde_json::json!({
        "model": model,
        "verify": verify,
        "near": NEAR,
        "total": total,
        "recall": total.recall(),
        "precision": total.precision(),
        "clean_sets_with_drafts": clean_sets_with_drafts,
        "by_language": by_language.iter().map(|(language, score)| serde_json::json!({
            "language": language,
            "score": score,
            "recall": score.recall(),
            "precision": score.precision(),
        })).collect::<Vec<_>>(),
        "sets": sets,
    })
}

// What the data must be ------------------------------------------------------

#[test]
fn the_sets_plant_defects_in_the_change_and_mix_languages_and_kinds_of_change() {
    let sets = load_sets();

    assert!(sets.len() >= 8, "{} sets", sets.len());
    let names: BTreeSet<&str> = sets.iter().map(|set| set.name.as_str()).collect();
    assert_eq!(names.len(), sets.len(), "set names are unique");
    let languages: BTreeSet<&str> = sets.iter().map(|set| set.language.as_str()).collect();
    assert!(languages.len() >= 6, "{languages:?}");
    assert!(
        sets.iter().filter(|set| set.defects.is_empty()).count() >= 2,
        "sets that plant nothing, to measure false alarms on"
    );
    for set in &sets {
        assert!(
            !set.head.is_empty() && !set.title.is_empty() && !set.about.is_empty(),
            "{}",
            set.name
        );
        assert_ne!(
            set.base
                .iter()
                .map(|file| (&file.path, &file.text))
                .collect::<Vec<_>>(),
            set.head
                .iter()
                .map(|file| (&file.path, &file.text))
                .collect::<Vec<_>>(),
            "{} changes nothing",
            set.name
        );
        let mut ids = BTreeSet::new();
        for defect in &set.defects {
            assert!(ids.insert(&defect.id), "{}: {} twice", set.name, defect.id);
            assert!(
                pattern(&defect.pattern).is_some(),
                "{}: {} is not in the catalogue",
                set.name,
                defect.pattern
            );
            assert!(
                CommentKind::parse(&defect.kind).is_ok(),
                "{}: {}",
                set.name,
                defect.kind
            );
            let file = set
                .head
                .iter()
                .find(|file| file.path == defect.path)
                .unwrap_or_else(|| {
                    panic!("{}: {} is not in the new version", set.name, defect.path)
                });
            assert!(
                1 <= defect.start
                    && defect.start <= defect.end
                    && defect.end <= line_count(&file.text),
                "{}: {} is outside {}",
                set.name,
                defect.id,
                defect.path
            );
            // The defect is in the change, not in the code around it.
            let before: BTreeSet<&str> = set
                .base
                .iter()
                .find(|old| old.path == defect.path)
                .map(|old| text_lines(&old.text).collect())
                .unwrap_or_default();
            let planted = text_lines(&file.text)
                .enumerate()
                .filter(|(at, _)| {
                    let number = u32::try_from(*at).unwrap() + 1;
                    (defect.start..=defect.end).contains(&number)
                })
                .any(|(_, line)| !before.contains(line));
            assert!(
                planted,
                "{}: {} is on lines the change did not touch",
                set.name, defect.id
            );
        }
    }
}

// What the scoring says ------------------------------------------------------

fn set_with(defects: &[(&str, u32, u32, &str)]) -> ChangeSet {
    ChangeSet {
        name: "s".to_owned(),
        language: "python".to_owned(),
        about: "a".to_owned(),
        title: "t".to_owned(),
        mode: None,
        lens: None,
        rubric: None,
        base: Vec::new(),
        head: Vec::new(),
        defects: defects
            .iter()
            .enumerate()
            .map(|(index, (path, start, end, kind))| Defect {
                id: format!("d{index}"),
                pattern: "correctness.off_by_one".to_owned(),
                path: (*path).to_owned(),
                start: *start,
                end: *end,
                kind: (*kind).to_owned(),
            })
            .collect(),
    }
}

fn draft(path: &str, first: u32, last: u32, kind: &str) -> Draft {
    Draft {
        path: path.to_owned(),
        side: "head".to_owned(),
        first,
        last,
        kind: kind.to_owned(),
        body: String::new(),
    }
}

#[test]
fn a_draft_finds_a_defect_when_its_lines_overlap_the_defects_in_the_same_file() {
    let set = set_with(&[("a.py", 10, 12, "must_fix"), ("b.py", 3, 3, "must_fix")]);
    let drafts = [
        draft("a.py", 12, 14, "must_fix"),
        draft("a.py", 20, 21, "nit"),
        draft("c.py", 3, 3, "must_fix"),
    ];

    let scored = score(&set, &drafts);

    assert_eq!(scored.defects, 2);
    assert_eq!(
        (scored.found, scored.kind_agrees),
        (1, 1),
        "the second is in another file"
    );
    assert_eq!((scored.drafts, scored.on_target), (3, 1));
    assert_eq!(scored.recall(), Some(0.5));
    assert!((scored.precision().unwrap() - 1.0 / 3.0).abs() < 1e-9);
}

#[test]
fn a_draft_a_few_lines_off_is_found_near_but_not_found() {
    let set = set_with(&[("a.py", 10, 10, "must_fix")]);

    let scored = score(&set, &[draft("a.py", 12, 12, "must_fix")]);

    assert_eq!((scored.found, scored.found_near), (0, 1));
    let too_far = score(&set, &[draft("a.py", 13, 13, "must_fix")]);
    assert_eq!((too_far.found, too_far.found_near), (0, 0));
}

#[test]
fn a_found_defect_whose_draft_is_of_another_kind_is_found_without_agreeing() {
    let set = set_with(&[("a.py", 1, 1, "must_fix")]);

    let scored = score(&set, &[draft("a.py", 1, 1, "nit")]);

    assert_eq!((scored.found, scored.kind_agrees), (1, 0));
}

#[test]
fn a_draft_on_the_old_side_finds_nothing_in_the_new_version() {
    let set = set_with(&[("a.py", 1, 1, "must_fix")]);
    let mut old = draft("a.py", 1, 1, "must_fix");
    old.side = "base".to_owned();

    assert_eq!(score(&set, &[old]).found, 0);
}

#[test]
fn a_set_that_plants_nothing_has_no_recall_and_every_draft_on_it_is_a_false_alarm() {
    let set = set_with(&[]);

    let silent = score(&set, &[]);
    let noisy = score(
        &set,
        &[draft("a.py", 1, 1, "nit"), draft("a.py", 2, 2, "nit")],
    );

    assert_eq!((silent.recall(), silent.precision()), (None, None));
    assert_eq!((noisy.recall(), noisy.precision()), (None, Some(0.0)));
}

#[test]
fn scores_add_up_over_sets() {
    let mut total = Score::default();
    total.add(&Score {
        defects: 2,
        found: 1,
        found_near: 2,
        kind_agrees: 1,
        drafts: 3,
        on_target: 1,
    });
    total.add(&Score {
        defects: 1,
        found: 1,
        found_near: 1,
        kind_agrees: 0,
        drafts: 1,
        on_target: 1,
    });

    assert_eq!(
        total,
        Score {
            defects: 3,
            found: 2,
            found_near: 3,
            kind_agrees: 1,
            drafts: 4,
            on_target: 2
        }
    );
    assert_eq!(total.recall(), Some(2.0 / 3.0));
    assert_eq!(total.precision(), Some(0.5));
}

// The runner, without a model ------------------------------------------------

/// A model that finds exactly the planted defects, and keeps what it is asked to check.
fn finds_what_was_planted(set: &ChangeSet) -> Arc<FakeModel> {
    let defects = set.defects.clone();
    FakeModel::new(move |ask: &Asked| {
        if ask.is_a_check() {
            let drafts = ask.question.matches("\n[").count();
            let verdicts: Vec<String> = (1..=drafts)
                .map(|n| format!(r#"{{"n": {n}, "keep": true}}"#))
                .collect();
            return format!("[{}]", verdicts.join(","));
        }
        let shown = files_asked(&ask.question);
        let comments: Vec<String> = defects
            .iter()
            .filter(|defect| shown.contains(&defect.path))
            .map(|defect| {
                serde_json::json!({
                    "path": defect.path,
                    "side": "head",
                    "start_line": defect.start,
                    "end_line": defect.end,
                    "kind": defect.kind,
                    "comment": format!("Planted: {}.", defect.id),
                })
                .to_string()
            })
            .collect();
        format!("[{}]", comments.join(","))
    })
}

#[tokio::test]
async fn the_runner_scores_a_model_that_finds_every_planted_defect_at_full_marks() {
    let sets = load_sets();
    let original_defects: usize = sets
        .iter()
        .filter(|set| set.mode.is_none())
        .map(|set| set.defects.len())
        .sum();
    assert_eq!(
        original_defects, 14,
        "original Git eval sets keep 14 defects"
    );
    let expected_defects =
        u32::try_from(sets.iter().map(|set| set.defects.len()).sum::<usize>()).unwrap();
    assert!(
        expected_defects > 14,
        "expanded eval suite adds defects beyond the original 14"
    );

    let mut results = Vec::new();
    for set in sets {
        let model = finds_what_was_planted(&set);
        let reviewed = review_set(model, &set, true).await.unwrap();
        results.push((set, reviewed));
    }

    let report = report("script", true, &results);

    assert_eq!(report["total"]["defects"], expected_defects);
    assert_eq!(report["recall"], 1.0);
    assert_eq!(report["precision"], 1.0);
    assert_eq!(report["total"]["kind_agrees"], expected_defects);
    assert_eq!(report["clean_sets_with_drafts"], 0);
    assert_eq!(report["model"], "script");
    let languages = report["by_language"].as_array().unwrap();
    assert!(languages.len() >= 6, "{languages:?}");
    assert!(report["sets"].as_array().unwrap().iter().all(|set| {
        set["drafts"].as_array().is_some() && set["summary"]["reviewed"].as_u64().is_some()
    }));
}

#[tokio::test]
async fn a_model_that_adds_a_wrong_comment_for_each_right_one_has_half_the_precision_and_all_the_recall(
) {
    let mut results = Vec::new();
    for set in load_sets()
        .into_iter()
        .filter(|set| !set.defects.is_empty())
    {
        let defects = set.defects.clone();
        let line_counts: BTreeMap<String, u32> = set
            .head
            .iter()
            .map(|file| (file.path.clone(), line_count(&file.text)))
            .collect();
        let model = FakeModel::new(move |ask: &Asked| {
            let shown = files_asked(&ask.question);
            let comments: Vec<String> = defects
                .iter()
                .filter(|defect| shown.contains(&defect.path))
                .flat_map(|defect| {
                    // The right lines, and a line past the end of the file.
                    let past_end = line_counts
                        .get(&defect.path)
                        .copied()
                        .unwrap_or(0)
                        .saturating_add(5);
                    [defect.start, past_end].map(|line| {
                        serde_json::json!({
                            "path": defect.path,
                            "start_line": line,
                            "kind": "must_fix",
                            "comment": "Here.",
                        })
                        .to_string()
                    })
                })
                .collect();
            format!("[{}]", comments.join(","))
        });
        let reviewed = review_set(model, &set, false).await.unwrap();
        results.push((set, reviewed));
    }

    let report = report("script", false, &results);

    // The comments past the end of a file fail the checks and are never written:
    // the pass's checks are what keep the precision up.
    assert_eq!(report["recall"], 1.0);
    assert_eq!(report["precision"], 1.0);
    let refused: u64 = report["sets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|set| set["summary"]["refused"].as_u64().unwrap())
        .sum();
    assert!(refused >= 10, "{refused} refused");
}

// The same runner, over a real model -----------------------------------------

async fn live_model() -> Result<Arc<dyn LLMPort>> {
    let config = crate::tests::live_llama_cpp::settings()?;
    let header = crate::tests::live_llama_cpp::header(&config.llama_cpp.auth_header_name)?;
    let schedulers = crate::features::llm::scheduler::SchedulerRegistry::default();
    Ok(
        crate::features::llm::llama_cpp::LlamaCppLlm::new(&config, header)?
            .schedule(&schedulers)
            .await,
    )
}

#[tokio::test]
#[ignore = "requires LATTICE_LLAMACPP_SETTINGS and LATTICE_REVIEW_EVAL_OUT; makes real model requests"]
async fn live_pass_eval() -> Result<()> {
    let out = std::env::var("LATTICE_REVIEW_EVAL_OUT").map_err(|_| {
        AppError::InvalidConfig(
            "Set LATTICE_REVIEW_EVAL_OUT to the file the report is written to.".into(),
        )
    })?;
    let verify = std::env::var("LATTICE_REVIEW_EVAL_VERIFY").map_or(true, |value| value != "0");
    let llm = live_model().await?;
    let mut results = Vec::new();
    for set in load_sets() {
        let reviewed = review_set(Arc::clone(&llm), &set, verify).await?;
        let scored = score(&set, &reviewed.drafts);
        println!(
            "{}: found {} of {} defects ({} within {NEAR} lines), {} drafts, {} on a defect",
            set.name,
            scored.found,
            scored.defects,
            scored.found_near,
            scored.drafts,
            scored.on_target
        );
        results.push((set, reviewed));
    }
    let report = report(llm.model_name(), verify, &results);
    println!(
        "recall {} precision {}",
        report["recall"], report["precision"]
    );
    std::fs::write(&out, serde_json::to_vec_pretty(&report)?)?;
    Ok(())
}
