//! A round's files through a filter, and the "viewed" marks the filter reads.

use super::support::{all_files, file, ids, Harness};
use crate::features::git_review::repository::{insert_test_discussion, TestDiscussion};
use lattice_core::application::contracts::git_review::{
    ChangeKindDto, FileChangeListDto, GitReviewDto, ViewedDto,
};
use lattice_core::domain::git_review::anchor::capture;
use lattice_core::domain::git_review::filter::{Filter, GlobPattern};
use lattice_core::domain::git_review::{
    AnchorStatus, ChangeKind, ComparisonSpec, LineSpan, RepoPath, ReviewId, Side, SnapshotId,
};
use lattice_core::shared::AppError;
use std::collections::BTreeSet;

fn path(text: &str) -> RepoPath {
    RepoPath::parse(text).unwrap()
}

fn glob(text: &str) -> GlobPattern {
    GlobPattern::parse(text).unwrap()
}

/// Five new files in an unborn repository: two sources, a lockfile, a readme
/// and a doc.
async fn five_files(h: &Harness) -> GitReviewDto {
    h.repo.set_worktree(&[
        ("src/a.rs", "fn a() {}\n"),
        ("src/b.rs", "fn b() {}\n"),
        ("Cargo.lock", "# lock\n"),
        ("README.md", "# readme\n"),
        ("docs/x.md", "# doc\n"),
    ]);
    h.service
        .create(
            &h.root,
            ComparisonSpec::Uncommitted { untracked: true },
            None,
        )
        .await
        .unwrap()
}

async fn through(h: &Harness, review: &GitReviewDto, filter: &Filter) -> FileChangeListDto {
    let (review, snapshot) = ids(review);
    h.service.files(&review, &snapshot, filter).await.unwrap()
}

fn paths(list: &FileChangeListDto) -> Vec<&str> {
    list.files.iter().map(|file| file.path.as_str()).collect()
}

fn hidden(list: &FileChangeListDto) -> Vec<(&str, u32)> {
    list.hidden_by
        .iter()
        .map(|hidden| (hidden.reason.as_str(), hidden.count))
        .collect()
}

async fn discuss(h: &Harness, review: &GitReviewDto, id: &str, file: &str, resolved: bool) {
    let (review_id, snapshot) = ids(review);
    let anchor = capture(
        snapshot,
        Side::Head,
        path(file),
        LineSpan::lines(1, 1).unwrap(),
        None,
        "fn x() {}\n",
    )
    .unwrap();
    insert_test_discussion(
        &h.database,
        &TestDiscussion {
            id,
            review: &review_id,
            anchor: &anchor,
            status: AnchorStatus::Current,
            resolved,
            comment: ("user", "posted"),
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn shown_and_hidden_add_up_and_every_hidden_file_says_why() {
    let h = Harness::new().await;
    let review = five_files(&h).await;
    let (review_id, _) = ids(&review);
    h.service
        .set_viewed(&review_id, &path("src/b.rs"), true)
        .await
        .unwrap();

    let list = through(
        &h,
        &review,
        &Filter {
            hide_generated: true,
            hide_viewed: true,
            exclude: vec![glob("docs/**")],
            ..Filter::default()
        },
    )
    .await;

    assert_eq!(paths(&list), vec!["README.md", "src/a.rs"]);
    assert_eq!(
        hidden(&list),
        vec![("path", 1), ("generated", 1), ("viewed", 1)]
    );
    let hidden_total: u32 = list.hidden_by.iter().map(|hidden| hidden.count).sum();
    assert_eq!(list.files.len() as u32 + hidden_total, list.total);
    assert_eq!(list.total, 5);
    assert!(!list.truncated);
}

#[tokio::test]
async fn a_filter_can_pick_by_language_text_status_and_glob() {
    let h = Harness::new().await;
    let review = five_files(&h).await;

    let rust = through(
        &h,
        &review,
        &Filter {
            languages: Some(BTreeSet::from(["rust".to_owned()])),
            ..Filter::default()
        },
    )
    .await;
    assert_eq!(paths(&rust), vec!["src/a.rs", "src/b.rs"]);
    assert_eq!(hidden(&rust), vec![("language", 3)]);

    let text = through(
        &h,
        &review,
        &Filter {
            path_text: Some("  readme ".to_owned()),
            ..Filter::default()
        },
    )
    .await;
    assert_eq!(paths(&text), vec!["README.md"]);

    let source = through(
        &h,
        &review,
        &Filter {
            include: vec![glob("src/**")],
            ..Filter::default()
        },
    )
    .await;
    assert_eq!(paths(&source), vec!["src/a.rs", "src/b.rs"]);

    let nothing_deleted = through(
        &h,
        &review,
        &Filter {
            statuses: Some(BTreeSet::from([ChangeKind::Deleted])),
            ..Filter::default()
        },
    )
    .await;
    assert!(nothing_deleted.files.is_empty());
    assert_eq!(hidden(&nothing_deleted), vec![("status", 5)]);
}

#[tokio::test]
async fn the_filter_reads_the_discussions_of_each_file() {
    let h = Harness::new().await;
    let review = five_files(&h).await;
    discuss(&h, &review, "open-one", "src/a.rs", false).await;
    discuss(&h, &review, "settled-one", "src/b.rs", true).await;

    let with = through(
        &h,
        &review,
        &Filter {
            with_discussions_only: true,
            ..Filter::default()
        },
    )
    .await;
    assert_eq!(paths(&with), vec!["src/a.rs", "src/b.rs"]);
    assert_eq!(hidden(&with), vec![("noDiscussions", 3)]);
    assert_eq!(file(&with, "src/a.rs").open_discussions, 1);
    assert_eq!(file(&with, "src/b.rs").open_discussions, 0);

    let open = through(
        &h,
        &review,
        &Filter {
            with_unresolved_only: true,
            ..Filter::default()
        },
    )
    .await;
    assert_eq!(paths(&open), vec!["src/a.rs"]);
    assert_eq!(hidden(&open), vec![("noUnresolved", 4)]);
}

#[tokio::test]
async fn a_pattern_that_is_not_a_glob_is_refused_and_named() {
    let h = Harness::new().await;
    let review = five_files(&h).await;
    let (review_id, snapshot) = ids(&review);

    let refused = h
        .service
        .files(
            &review_id,
            &snapshot,
            &Filter {
                exclude: vec![glob("[z-a]")],
                ..Filter::default()
            },
        )
        .await;

    match refused {
        Err(AppError::InvalidInput(message)) => assert!(message.contains("[z-a]"), "{message}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn a_round_of_another_review_is_not_found() {
    let h = Harness::new().await;
    let review = five_files(&h).await;
    let other = h
        .service
        .create(&h.root, ComparisonSpec::Staged, None)
        .await
        .unwrap();
    let (review_id, _) = ids(&review);
    let (_, other_round) = ids(&other);

    let result = h
        .service
        .files(&review_id, &other_round, &Filter::default())
        .await;
    assert!(matches!(result, Err(AppError::NotFound(_))));
    let gone = SnapshotId::parse("no-such-round").unwrap();
    let result = h.service.files(&review_id, &gone, &Filter::default()).await;
    assert!(matches!(result, Err(AppError::NotFound(_))));
}

#[tokio::test]
async fn viewed_means_this_version_a_change_since_shows_as_changed() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("a.rs", "1\n2\n")]);
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Uncommitted { untracked: true },
            None,
        )
        .await
        .unwrap();
    let (review_id, _) = ids(&review);
    assert_eq!(
        file(&all_files(&h, &review).await, "a.rs").viewed,
        ViewedDto::No
    );

    h.service
        .set_viewed(&review_id, &path("a.rs"), true)
        .await
        .unwrap();
    assert_eq!(
        file(&all_files(&h, &review).await, "a.rs").viewed,
        ViewedDto::Yes
    );

    h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);
    let outcome = h.service.refresh(&review_id).await.unwrap();
    let list = all_files(&h, &outcome.review).await;
    assert_eq!(file(&list, "a.rs").viewed, ViewedDto::ChangedSince);
    let hide_viewed = through(
        &h,
        &outcome.review,
        &Filter {
            hide_viewed: true,
            ..Filter::default()
        },
    )
    .await;
    assert_eq!(
        paths(&hide_viewed),
        vec!["a.rs"],
        "a file changed since viewed is not hidden"
    );

    h.service
        .set_viewed(&review_id, &path("a.rs"), true)
        .await
        .unwrap();
    assert_eq!(
        file(&all_files(&h, &outcome.review).await, "a.rs").viewed,
        ViewedDto::Yes
    );
    h.service
        .set_viewed(&review_id, &path("a.rs"), false)
        .await
        .unwrap();
    assert_eq!(
        file(&all_files(&h, &outcome.review).await, "a.rs").viewed,
        ViewedDto::No
    );
}

#[tokio::test]
async fn a_deleted_file_is_viewed_at_the_version_it_had() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("old.rs", "1\n")]);
    h.repo.set_branch("main", &c1);
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Uncommitted { untracked: true },
            None,
        )
        .await
        .unwrap();
    let (review_id, _) = ids(&review);

    h.service
        .set_viewed(&review_id, &path("old.rs"), true)
        .await
        .unwrap();

    let list = all_files(&h, &review).await;
    assert_eq!(file(&list, "old.rs").status, ChangeKindDto::Deleted);
    assert_eq!(file(&list, "old.rs").viewed, ViewedDto::Yes);
}

#[tokio::test]
async fn only_a_file_of_the_latest_round_can_be_marked() {
    let h = Harness::new().await;
    let review = five_files(&h).await;
    let (review_id, _) = ids(&review);

    let missing = h
        .service
        .set_viewed(&review_id, &path("src/nowhere.rs"), true)
        .await;

    assert!(matches!(missing, Err(AppError::NotFound(_))), "{missing:?}");
    let unknown = ReviewId::parse("no-such-review").unwrap();
    let missing = h
        .service
        .set_viewed(&unknown, &path("src/a.rs"), true)
        .await;
    assert!(matches!(missing, Err(AppError::NotFound(_))));
}

#[tokio::test]
async fn marks_belong_to_their_review() {
    let h = Harness::new().await;
    let first = five_files(&h).await;
    let second = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Uncommitted { untracked: true },
            None,
        )
        .await
        .unwrap();
    let (first_id, _) = ids(&first);

    h.service
        .set_viewed(&first_id, &path("src/a.rs"), true)
        .await
        .unwrap();

    assert_eq!(
        file(&all_files(&h, &first).await, "src/a.rs").viewed,
        ViewedDto::Yes
    );
    assert_eq!(
        file(&all_files(&h, &second).await, "src/a.rs").viewed,
        ViewedDto::No
    );
}
