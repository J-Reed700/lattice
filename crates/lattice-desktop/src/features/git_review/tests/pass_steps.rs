//! Direct step-by-step exercises of [`PassRun`] without a background job queue.

use super::pass::{bind_chat, feat, files_asked, keep_all, review_of, reviewer, FakeModel, CHAT};
use super::support::{ids, Harness};
use crate::features::git_review::pass::run::{PassParams, PassRun};
use crate::features::git_review::pass::summary::{PassSummary, Stop};
use lattice_core::application::ports::LLMPort;
use lattice_core::domain::git_review::{CommitId, ReviewId, SnapshotId};
use lattice_core::shared::AppError;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

fn params(id: &ReviewId, snapshot: &str, paths: &[&str], verify: bool) -> PassParams {
    PassParams {
        review: id.clone(),
        snapshot: SnapshotId::parse(snapshot).unwrap(),
        conversation_id: CHAT.to_owned(),
        paths: paths.iter().map(|path| (*path).to_owned()).collect(),
        verify,
        lens: None,
    }
}

/// A pass over `count` files, ready to step, with its review and chat.
async fn stepping(
    count: usize,
    model: &Arc<FakeModel>,
    verify: bool,
    resumed: PassSummary,
) -> (Harness, ReviewId, PassRun) {
    let h = Harness::new().await;
    let review = review_of(&h, count).await;
    bind_chat(&h, &review).await;
    let (id, round) = ids(&review);
    let paths: Vec<String> = (0..count).map(|n| format!("f{n}.rs")).collect();
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let run = PassRun::open(
        Arc::clone(&h.service),
        Arc::clone(model) as Arc<dyn LLMPort>,
        params(&id, round.as_str(), &paths, verify),
        CancellationToken::new(),
        resumed,
    )
    .await
    .unwrap();
    (h, id, run)
}

#[tokio::test]
async fn a_pass_does_not_draft_what_the_review_already_has() {
    let model = FakeModel::new(reviewer(keep_all));
    let (h, id, mut run) = stepping(3, &model, false, PassSummary::default()).await;
    run.run_to_end().await.unwrap();
    assert_eq!(run.summary().drafted, 3);
    let review = h.service.get(&id).await.unwrap();
    let again = PassRun::open(
        Arc::clone(&h.service),
        Arc::clone(&model) as Arc<dyn LLMPort>,
        params(
            &id,
            &review.snapshot.id,
            &["f0.rs", "f1.rs", "f2.rs"],
            false,
        ),
        CancellationToken::new(),
        PassSummary::default(),
    )
    .await;
    let mut again = again.unwrap();

    again.run_to_end().await.unwrap();

    assert_eq!(
        (again.summary().drafted, again.summary().duplicates),
        (0, 3)
    );
    assert_eq!(h.service.discussions(&id, None).await.unwrap().len(), 3);
}

#[tokio::test]
async fn a_pass_stops_when_the_review_moves_to_a_new_round() {
    let model = FakeModel::new(reviewer(keep_all));
    let (h, id, mut run) = stepping(3, &model, false, PassSummary::default()).await;
    // The review moves on before the pass has asked anything.
    let head = h
        .service
        .get(&id)
        .await
        .unwrap()
        .snapshot
        .head_commit
        .unwrap();
    let head = CommitId::parse(&head).unwrap();
    let next = h.repo.add_commit(
        Some(&head),
        &[
            ("f0.rs", "fn f0() {\n    let x = 0;\n    let y = 1;\n}\n"),
            ("f1.rs", "fn f1() {\n    let x = 1;\n}\n"),
            ("f2.rs", "fn f2() {\n    let x = 2;\n}\n"),
        ],
    );
    h.repo.set_branch("feat", &next);
    h.service.refresh(&id).await.unwrap();

    let step = run.next_unit().await.unwrap().unwrap();

    assert!(step.finished.is_empty());
    assert_eq!(run.stop(), Some(Stop::RoundReplaced(2)));
    assert!(
        model.asked().is_empty(),
        "nothing was asked about a round that is gone"
    );
    assert!(run.next_unit().await.unwrap().is_none());
}

#[tokio::test]
async fn a_resumed_pass_continues_past_four_hundred_earlier_calls_without_an_arbitrary_ceiling() {
    let model = FakeModel::new(reviewer(keep_all));
    let resumed = PassSummary {
        calls: 450,
        ..PassSummary::default()
    };
    let (_h, _id, mut run) = stepping(3, &model, true, resumed).await;

    run.run_to_end().await.unwrap();

    assert_eq!(run.stop(), None);
    assert_eq!(run.summary().reviewed, 3);
    assert_eq!(run.summary().drafted, 3);
    assert_eq!(run.summary().calls, 452);
}

#[tokio::test]
async fn a_file_that_cannot_be_read_is_counted_and_the_rest_are_still_reviewed() {
    let model = FakeModel::new(reviewer(keep_all));
    let (h, id, _) = stepping(2, &model, false, PassSummary::default()).await;
    let review = h.service.get(&id).await.unwrap();
    let mut run = PassRun::open(
        Arc::clone(&h.service),
        Arc::clone(&model) as Arc<dyn LLMPort>,
        params(&id, &review.snapshot.id, &["gone.rs", "f0.rs"], false),
        CancellationToken::new(),
        PassSummary::default(),
    )
    .await
    .unwrap();

    run.run_to_end().await.unwrap();
    let rest = run.rest();

    assert_eq!(run.summary().unreadable_files, 1);
    assert_eq!(run.summary().reviewed, 1);
    assert_eq!(run.summary().drafted, 1);
    assert!(
        rest.finished.is_empty(),
        "everything was reported by a step"
    );
}

#[tokio::test]
async fn a_comment_on_a_file_that_was_not_in_the_call_is_refused() {
    let model = FakeModel::new(|_| {
        r#"[{"path": "elsewhere.rs", "start_line": 2, "comment": "Over there."},
            {"start_line": 2, "comment": "Which file?"}]"#
            .to_owned()
    });
    let (_h, _id, mut run) = stepping(2, &model, false, PassSummary::default()).await;

    run.run_to_end().await.unwrap();

    let summary = run.summary();
    assert_eq!((summary.drafted, summary.refused), (0, 2));
    assert!(
        summary
            .refusals
            .iter()
            .any(|why| why.contains("elsewhere.rs")),
        "{:?}",
        summary.refusals
    );
    assert!(
        summary
            .refusals
            .iter()
            .any(|why| why.contains("did not say which file")),
        "{:?}",
        summary.refusals
    );
}

/// A review of one file, `big.rs`, whose changes are too many for one call: 600
/// lines with every tenth changed, which the pass reads in two pieces.
async fn a_file_read_in_pieces(model: &Arc<FakeModel>) -> (Harness, PassRun) {
    let line =
        |n: usize, changed: bool| format!("let value_{n} = {};\n", if changed { n + 1 } else { n });
    let base: String = (0..600).map(|n| line(n, false)).collect();
    let head: String = (0..600).map(|n| line(n, n % 10 == 0)).collect();
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("big.rs", base.as_str())]);
    let c2 = h.repo.add_commit(Some(&c1), &[("big.rs", head.as_str())]);
    h.repo.set_branch("main", &c1);
    h.repo.set_branch("feat", &c2);
    let review = h.service.create(&h.root, feat(), None).await.unwrap();
    bind_chat(&h, &review).await;
    let (id, round) = ids(&review);
    let run = PassRun::open(
        Arc::clone(&h.service),
        Arc::clone(model) as Arc<dyn LLMPort>,
        params(&id, round.as_str(), &["big.rs"], false),
        CancellationToken::new(),
        PassSummary::default(),
    )
    .await
    .unwrap();
    (h, run)
}

#[tokio::test]
async fn a_file_read_in_pieces_is_unanswered_when_any_piece_was() {
    let answers = Arc::new(AtomicUsize::new(0));
    let model = FakeModel::new({
        let answers = Arc::clone(&answers);
        // The first piece's answer cannot be read, even asked again; the second's can.
        move |_| {
            if answers.fetch_add(1, Ordering::SeqCst) < 2 {
                "I could not say.".to_owned()
            } else {
                "[]".to_owned()
            }
        }
    });
    let (_h, mut run) = a_file_read_in_pieces(&model).await;

    run.run_to_end().await.unwrap();

    let summary = run.summary();
    assert_eq!(model.reads(), 3, "the first piece twice, the second once");
    assert_eq!((summary.reviewed, summary.unanswered_files), (0, 1));
}

#[tokio::test]
async fn a_finished_file_is_not_held_by_the_run() {
    let model = FakeModel::new(|_| "[]".to_owned());
    let (_h, mut run) = a_file_read_in_pieces(&model).await;

    let first = run.next_unit().await.unwrap().unwrap();
    assert!(first.finished.is_empty(), "the file has a piece to come");
    assert_eq!(run.held(), 1);
    run.run_to_end().await.unwrap();

    assert_eq!(run.summary().reviewed, 1);
    assert_eq!(run.held(), 0);
}

#[tokio::test]
async fn a_finding_the_model_lists_twice_is_drafted_once() {
    let model = FakeModel::new(|ask| {
        let path = files_asked(&ask.question).remove(0);
        let one = format!(
            r#"{{"path": "{path}", "side": "head", "start_line": 2, "end_line": 2, "kind": "must_fix", "comment": "`let x = 0;` is never used."}}"#
        );
        format!("[{one},{one}]")
    });
    let (h, id, mut run) = stepping(1, &model, false, PassSummary::default()).await;

    run.run_to_end().await.unwrap();

    assert_eq!((run.summary().drafted, run.summary().duplicates), (1, 1));
    assert_eq!(h.service.discussions(&id, None).await.unwrap().len(), 1);
}

#[tokio::test]
async fn many_drafts_are_checked_a_few_at_a_time() {
    let model = FakeModel::new(|ask| {
        if ask.is_a_check() {
            let drafts = ask.question.matches("\n[").count();
            let verdicts: Vec<String> = (1..=drafts)
                .map(|n| format!(r#"{{"n": {n}, "keep": true}}"#))
                .collect();
            format!("[{}]", verdicts.join(","))
        } else {
            let comments: Vec<String> = (0..10)
                .map(|n| {
                    format!(
                        r#"{{"path": "f0.rs", "side": "head", "start_line": 2, "end_line": 2, "comment": "`let x = 0;` is never used ({n})."}}"#
                    )
                })
                .collect();
            format!("[{}]", comments.join(","))
        }
    });
    let (_h, _id, mut run) = stepping(1, &model, true, PassSummary::default()).await;

    run.run_to_end().await.unwrap();

    assert_eq!(run.summary().drafted, 10);
    assert_eq!(model.checks(), 2, "eight drafts, then the two left");
}

#[tokio::test]
async fn a_cancelled_run_takes_no_further_step() {
    let model = FakeModel::new(reviewer(keep_all));
    let (h, id, _) = stepping(2, &model, false, PassSummary::default()).await;
    let review = h.service.get(&id).await.unwrap();
    let cancel = CancellationToken::new();
    let mut run = PassRun::open(
        Arc::clone(&h.service),
        Arc::clone(&model) as Arc<dyn LLMPort>,
        params(&id, &review.snapshot.id, &["f0.rs", "f1.rs"], false),
        cancel.clone(),
        PassSummary::default(),
    )
    .await
    .unwrap();
    cancel.cancel();

    let stopped = run.next_unit().await;

    assert!(
        matches!(stopped, Err(AppError::Cancelled(_))),
        "{stopped:?}"
    );
    assert!(model.asked().is_empty());
}
