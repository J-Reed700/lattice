//! Refreshing a review: the next round, where every discussion goes, and
//! staleness. Discussions come in through the repository's test helper, since
//! adding them is a later feature; what is under test is what a refresh does
//! to the ones that exist.

use super::support::{all_files, file, ids, Harness, RecordedThreads};
use crate::features::git_review::repository::{
    self, insert_test_discussion, StoredDiscussion, TestDiscussion,
};
use lattice_core::application::contracts::git_review::{
    ChangeKindDto, ComparisonSpecDto, GitReviewDto, StalenessDto,
};
use lattice_core::domain::git_review::anchor::capture;
use lattice_core::domain::git_review::{
    AnchorStatus, BlobId, CommitId, ComparisonSpec, LineSpan, RepoPath, RevSpec, ReviewId, Side,
    SnapshotId,
};
use lattice_core::shared::AppError;

fn rev(text: &str) -> RevSpec {
    RevSpec::parse(text).unwrap()
}

fn branch_review() -> ComparisonSpec {
    ComparisonSpec::Branch {
        head: rev("feat"),
        base: None,
    }
}

/// A discussion to anchor: `lines` of `path`'s head version, whose whole text
/// is `file`.
struct Note<'a> {
    id: &'a str,
    path: &'a str,
    lines: (u32, u32),
    file: &'a str,
    blob: Option<BlobId>,
}

async fn discuss(h: &Harness, review: &ReviewId, snapshot: &SnapshotId, note: Note<'_>) {
    let anchor = capture(
        snapshot.clone(),
        Side::Head,
        RepoPath::parse(note.path).unwrap(),
        LineSpan::lines(note.lines.0, note.lines.1).unwrap(),
        note.blob,
        note.file,
    )
    .unwrap();
    insert_test_discussion(
        &h.database,
        &TestDiscussion {
            id: note.id,
            review,
            anchor: &anchor,
            status: AnchorStatus::Current,
            resolved: false,
            comment: ("user", "posted"),
        },
    )
    .await
    .unwrap();
}

async fn stored(h: &Harness, review: &ReviewId) -> Vec<StoredDiscussion> {
    repository::review_discussions(&h.database, review)
        .await
        .unwrap()
}

fn find<'a>(all: &'a [StoredDiscussion], id: &str) -> &'a StoredDiscussion {
    all.iter().find(|d| d.id.as_str() == id).unwrap()
}

const BASE_A: &str = "alpha\nbeta\ngamma\ndelta\nepsilon\n";
const HEAD_A: &str = "alpha\nBETA\ngamma\ndelta\nepsilon\n";

/// The first round of `feat` against `main`: a.rs and b.rs and gone.rs all changed.
async fn first_round(h: &Harness) -> (GitReviewDto, CommitId) {
    let base = h.repo.add_commit(
        None,
        &[
            ("a.rs", BASE_A),
            ("b.rs", "b1\nb2\n"),
            ("gone.rs", "x\ny\n"),
        ],
    );
    let feat = h.repo.add_commit(
        Some(&base),
        &[
            ("a.rs", HEAD_A),
            ("b.rs", "b1\nb2\nb3\n"),
            ("gone.rs", "x\ny\nz\n"),
        ],
    );
    h.repo.set_branch("main", &base);
    h.repo.set_branch("feat", &feat);
    let review = h
        .service
        .create(&h.root, branch_review(), None)
        .await
        .unwrap();
    (review, feat)
}

#[tokio::test]
async fn a_refresh_moves_what_survived_marks_what_changed_and_notes_what_left() {
    let h = Harness::new().await;
    let (review, feat) = first_round(&h).await;
    let (review_id, round_one) = ids(&review);
    let list = all_files(&h, &review).await;
    let a_blob = BlobId::parse(file(&list, "a.rs").new_blob.as_deref().unwrap()).unwrap();
    let b_blob = BlobId::parse(file(&list, "b.rs").new_blob.as_deref().unwrap()).unwrap();
    discuss(
        &h,
        &review_id,
        &round_one,
        Note {
            id: "d-moves",
            path: "a.rs",
            lines: (3, 4),
            file: HEAD_A,
            blob: Some(a_blob.clone()),
        },
    )
    .await;
    discuss(
        &h,
        &review_id,
        &round_one,
        Note {
            id: "d-changed",
            path: "a.rs",
            lines: (2, 2),
            file: HEAD_A,
            blob: Some(a_blob),
        },
    )
    .await;
    discuss(
        &h,
        &review_id,
        &round_one,
        Note {
            id: "d-left",
            path: "gone.rs",
            lines: (3, 3),
            file: "x\ny\nz\n",
            blob: None,
        },
    )
    .await;
    discuss(
        &h,
        &review_id,
        &round_one,
        Note {
            id: "d-same",
            path: "b.rs",
            lines: (2, 2),
            file: "b1\nb2\nb3\n",
            blob: Some(b_blob),
        },
    )
    .await;

    // A line goes in above gamma, BETA is rewritten, and gone.rs is put back
    // the way main has it, so it is no longer a change.
    let next = h.repo.add_commit(
        Some(&feat),
        &[
            ("a.rs", "alpha\nintro\nBETA2\ngamma\ndelta\nepsilon\n"),
            ("b.rs", "b1\nb2\nb3\n"),
            ("gone.rs", "x\ny\n"),
        ],
    );
    h.repo.set_branch("feat", &next);
    let stale = h.service.get(&review_id).await.unwrap();
    assert!(stale.staleness.stale && stale.staleness.head_moved);
    assert!(!stale.staleness.files_changed);
    assert_eq!(stale.staleness.new_commits, Some(1));

    let outcome = h.service.refresh(&review_id).await.unwrap();

    assert_eq!(
        (outcome.moved, outcome.outdated, outcome.file_gone),
        (1, 1, 1)
    );
    assert_eq!(outcome.review.latest_sequence, 2);
    assert_eq!(outcome.review.staleness, StalenessDto::FRESH);
    let round_two = SnapshotId::parse(&outcome.review.snapshot.id).unwrap();
    let all = stored(&h, &review_id).await;

    let moved = find(&all, "d-moves");
    assert_eq!(moved.status, AnchorStatus::Moved);
    assert_eq!(
        (moved.anchor.lines.start(), moved.anchor.lines.count()),
        (4, 2)
    );
    assert_eq!(moved.anchor.snapshot_id, round_two);
    assert_eq!(
        moved.anchor.text,
        vec!["gamma".to_owned(), "delta".to_owned()]
    );

    let changed = find(&all, "d-changed");
    assert_eq!(changed.status, AnchorStatus::Outdated);
    assert_eq!(
        changed.anchor.lines.start(),
        2,
        "an outdated anchor is kept as it was"
    );
    assert_eq!(changed.anchor.snapshot_id, round_one);
    assert_eq!(changed.anchor.text, vec!["BETA".to_owned()]);

    let left = find(&all, "d-left");
    assert_eq!(left.status, AnchorStatus::FileGone);
    assert_eq!(left.anchor.snapshot_id, round_one);

    let same = find(&all, "d-same");
    assert_eq!(same.status, AnchorStatus::Current);
    assert_eq!(
        same.anchor.snapshot_id, round_two,
        "an untouched file's anchors follow the round"
    );
    assert_eq!(same.anchor.lines.start(), 2);
}

/// The first round's `a.rs` as a feature commit sees it in a later round: the
/// same files as `first_round` but for `a`.
fn with_a(a: &str) -> [(&str, &str); 3] {
    [
        ("a.rs", a),
        ("b.rs", "b1\nb2\nb3\n"),
        ("gone.rs", "x\ny\nz\n"),
    ]
}

async fn anchor_on_a(h: &Harness, review: &GitReviewDto, id: &str, lines: (u32, u32)) {
    let (review_id, round_one) = ids(review);
    let list = all_files(h, review).await;
    let blob = BlobId::parse(file(&list, "a.rs").new_blob.as_deref().unwrap()).unwrap();
    discuss(
        h,
        &review_id,
        &round_one,
        Note {
            id,
            path: "a.rs",
            lines,
            file: HEAD_A,
            blob: Some(blob),
        },
    )
    .await;
}

#[tokio::test]
async fn an_outdated_discussion_is_counted_once_and_follows_its_file_out() {
    let h = Harness::new().await;
    let (review, feat) = first_round(&h).await;
    let (review_id, round_one) = ids(&review);
    anchor_on_a(&h, &review, "d-changed", (2, 2)).await;

    // Round 2 rewrites the anchored line: outdated, once.
    let two = h.repo.add_commit(
        Some(&feat),
        &with_a("alpha\nBETA2\ngamma\ndelta\nepsilon\n"),
    );
    h.repo.set_branch("feat", &two);
    let second = h.service.refresh(&review_id).await.unwrap();
    assert_eq!((second.moved, second.outdated, second.file_gone), (0, 1, 0));

    // Round 3 changes another line of the file: still outdated, not counted again,
    // and the quote is exactly as it was.
    let three = h
        .repo
        .add_commit(Some(&two), &with_a("alpha\nBETA2\ngamma\ndelta\nEPSILON\n"));
    h.repo.set_branch("feat", &three);
    let third = h.service.refresh(&review_id).await.unwrap();
    assert_eq!((third.moved, third.outdated, third.file_gone), (0, 0, 0));
    assert_eq!(third.review.latest_sequence, 3);
    let all = stored(&h, &review_id).await;
    assert_eq!(find(&all, "d-changed").status, AnchorStatus::Outdated);
    assert_eq!(find(&all, "d-changed").anchor.snapshot_id, round_one);
    assert_eq!(find(&all, "d-changed").anchor.text, vec!["BETA".to_owned()]);

    // Round 4 deletes the file: the discussion is in a file that is gone.
    let four = h.repo.add_commit(
        Some(&three),
        &[("b.rs", "b1\nb2\nb3\n"), ("gone.rs", "x\ny\nz\n")],
    );
    h.repo.set_branch("feat", &four);
    let fourth = h.service.refresh(&review_id).await.unwrap();
    assert_eq!((fourth.moved, fourth.outdated, fourth.file_gone), (0, 0, 1));
    let all = stored(&h, &review_id).await;
    assert_eq!(find(&all, "d-changed").status, AnchorStatus::FileGone);
}

#[tokio::test]
async fn an_outdated_discussion_whose_lines_come_back_attaches_again_by_the_version_it_quotes() {
    let h = Harness::new().await;
    let (review, feat) = first_round(&h).await;
    let (review_id, round_one) = ids(&review);
    anchor_on_a(&h, &review, "d-lines", (3, 4)).await;

    // Round 2 rewrites gamma, round 3 rewrites it again: the version before
    // round 4 has neither the lines nor a map to them.
    let two = h
        .repo
        .add_commit(Some(&feat), &with_a("alpha\nBETA\nGAMMA\ndelta\nepsilon\n"));
    h.repo.set_branch("feat", &two);
    let second = h.service.refresh(&review_id).await.unwrap();
    assert_eq!(second.outdated, 1);
    let three = h
        .repo
        .add_commit(Some(&two), &with_a("alpha\nBETA\nGAMMA2\ndelta\nepsilon\n"));
    h.repo.set_branch("feat", &three);
    h.service.refresh(&review_id).await.unwrap();

    // Round 4 has the original lines back, one line further down.
    let four = h.repo.add_commit(
        Some(&three),
        &with_a("alpha\nintro\nBETA\ngamma\ndelta\nepsilon\n"),
    );
    h.repo.set_branch("feat", &four);
    let fourth = h.service.refresh(&review_id).await.unwrap();

    assert_eq!((fourth.moved, fourth.outdated, fourth.file_gone), (1, 0, 0));
    let all = stored(&h, &review_id).await;
    let back = find(&all, "d-lines");
    assert_eq!(back.status, AnchorStatus::Moved);
    assert_eq!(
        (back.anchor.lines.start(), back.anchor.lines.count()),
        (4, 2)
    );
    assert_eq!(back.anchor.snapshot_id.as_str(), fourth.review.snapshot.id);
    assert_ne!(back.anchor.snapshot_id, round_one);
    assert_eq!(
        back.anchor
            .blob
            .as_ref()
            .map(|blob| blob.as_str().to_owned()),
        file(&all_files(&h, &fourth.review).await, "a.rs")
            .new_blob
            .clone(),
        "it is anchored to the new version now"
    );
}

#[tokio::test]
async fn a_discussion_whose_file_comes_back_is_found_again() {
    let h = Harness::new().await;
    let (review, feat) = first_round(&h).await;
    let (review_id, round_one) = ids(&review);
    discuss(
        &h,
        &review_id,
        &round_one,
        Note {
            id: "d-left",
            path: "gone.rs",
            lines: (3, 3),
            file: "x\ny\nz\n",
            blob: None,
        },
    )
    .await;
    let reverted = h.repo.add_commit(
        Some(&feat),
        &[
            ("a.rs", HEAD_A),
            ("b.rs", "b1\nb2\nb3\n"),
            ("gone.rs", "x\ny\n"),
        ],
    );
    h.repo.set_branch("feat", &reverted);
    let first = h.service.refresh(&review_id).await.unwrap();
    assert_eq!(first.file_gone, 1);

    let again = h.repo.add_commit(
        Some(&reverted),
        &[
            ("a.rs", HEAD_A),
            ("b.rs", "b1\nb2\nb3\n"),
            ("gone.rs", "x\ny\nz\n"),
        ],
    );
    h.repo.set_branch("feat", &again);
    let second = h.service.refresh(&review_id).await.unwrap();

    assert_eq!(
        second.file_gone, 0,
        "a file already gone is not counted again, and this one is back"
    );
    // Found again at the line it was on: the file changed around it, the lines
    // did not move, so none is counted as moved.
    assert_eq!(second.moved, 0);
    let all = stored(&h, &review_id).await;
    assert_eq!(find(&all, "d-left").status, AnchorStatus::Current);
    assert_eq!(find(&all, "d-left").anchor.lines.start(), 3);
}

#[tokio::test]
async fn a_discussion_on_a_version_the_next_round_deletes_is_in_a_file_that_is_gone() {
    let h = Harness::new().await;
    let (review, feat) = first_round(&h).await;
    let (review_id, round_one) = ids(&review);
    let list = all_files(&h, &review).await;
    let b_blob = BlobId::parse(file(&list, "b.rs").new_blob.as_deref().unwrap()).unwrap();
    discuss(
        &h,
        &review_id,
        &round_one,
        Note {
            id: "d-deleted",
            path: "b.rs",
            lines: (2, 2),
            file: "b1\nb2\nb3\n",
            blob: Some(b_blob),
        },
    )
    .await;
    // The branch deletes b.rs, which main has: b.rs is still a change (a
    // deleted file), but it has no head version for the discussion to be on.
    let deleted = h
        .repo
        .add_commit(Some(&feat), &[("a.rs", HEAD_A), ("gone.rs", "x\ny\nz\n")]);
    h.repo.set_branch("feat", &deleted);

    let outcome = h.service.refresh(&review_id).await.unwrap();

    let round_two = all_files(&h, &outcome.review).await;
    assert_eq!(file(&round_two, "b.rs").status, ChangeKindDto::Deleted);
    assert_eq!(
        (outcome.moved, outcome.outdated, outcome.file_gone),
        (0, 0, 1)
    );
    let all = stored(&h, &review_id).await;
    let gone = find(&all, "d-deleted");
    assert_eq!(gone.status, AnchorStatus::FileGone);
    assert_eq!(
        gone.anchor.snapshot_id, round_one,
        "kept as it was, as a quote"
    );
    assert_eq!(gone.anchor.lines.start(), 2);
}

#[tokio::test]
async fn a_discussion_follows_its_file_to_a_new_name_and_is_found_by_its_text() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n2\n3\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("a.rs", "1\nTWO\n3\n")]);
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Uncommitted { untracked: true },
            None,
        )
        .await
        .unwrap();
    let (review_id, round_one) = ids(&review);
    // The version on disk is one git does not keep, so the anchor has no blob.
    discuss(
        &h,
        &review_id,
        &round_one,
        Note {
            id: "d-renamed",
            path: "a.rs",
            lines: (3, 3),
            file: "1\nTWO\n3\n",
            blob: None,
        },
    )
    .await;

    // a.rs is renamed to b.rs, whose text is what a.rs was in main.
    h.repo.set_worktree(&[("b.rs", "1\n2\n3\n")]);
    let outcome = h.service.refresh(&review_id).await.unwrap();

    // The lines kept their numbers in the renamed file, so nothing moved.
    assert_eq!(
        (outcome.moved, outcome.outdated, outcome.file_gone),
        (0, 0, 0)
    );
    let all = stored(&h, &review_id).await;
    let renamed = find(&all, "d-renamed");
    assert_eq!(renamed.status, AnchorStatus::Current);
    assert_eq!(renamed.anchor.path.as_str(), "b.rs");
    assert_eq!(renamed.anchor.lines.start(), 3);
}

#[tokio::test]
async fn a_refresh_is_one_unit_of_work_all_of_it_or_none() {
    let h = Harness::new().await;
    let (review, feat) = first_round(&h).await;
    let (review_id, round_one) = ids(&review);
    let list = all_files(&h, &review).await;
    let a_blob = BlobId::parse(file(&list, "a.rs").new_blob.as_deref().unwrap()).unwrap();
    discuss(
        &h,
        &review_id,
        &round_one,
        Note {
            id: "d-moves",
            path: "a.rs",
            lines: (3, 4),
            file: HEAD_A,
            blob: Some(a_blob),
        },
    )
    .await;
    let next = h.repo.add_commit(
        Some(&feat),
        &[
            ("a.rs", "alpha\nintro\nBETA\ngamma\ndelta\nepsilon\n"),
            ("b.rs", "b1\nb2\nb3\n"),
            ("gone.rs", "x\ny\nz\n"),
        ],
    );
    h.repo.set_branch("feat", &next);
    let before = h.service.get(&review_id).await.unwrap();
    sqlx::query(
        "CREATE TRIGGER refuse_move BEFORE UPDATE ON git_review_discussions
         BEGIN SELECT RAISE(ABORT, 'injected'); END",
    )
    .execute(&h.pool)
    .await
    .unwrap();

    let refused = h.service.refresh(&review_id).await;

    assert!(refused.is_err());
    let after = h.service.get(&review_id).await.unwrap();
    assert_eq!(after.latest_sequence, 1, "no round was written");
    assert_eq!(after.updated_at, before.updated_at);
    let rounds: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM git_review_snapshots")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(rounds, 1);
    let all = stored(&h, &review_id).await;
    assert_eq!(find(&all, "d-moves").anchor.snapshot_id, round_one);
    assert_eq!(find(&all, "d-moves").anchor.lines.start(), 3);

    sqlx::query("DROP TRIGGER refuse_move")
        .execute(&h.pool)
        .await
        .unwrap();
    let retried = h.service.refresh(&review_id).await.unwrap();
    assert_eq!(retried.moved, 1);
    assert_eq!(retried.review.latest_sequence, 2);
}

#[tokio::test]
async fn a_refresh_with_nothing_new_makes_no_round() {
    let h = Harness::new().await;
    let (review, _) = first_round(&h).await;
    let (review_id, _) = ids(&review);

    let outcome = h.service.refresh(&review_id).await.unwrap();

    assert_eq!(outcome.review.latest_sequence, 1);
    assert_eq!(
        (outcome.moved, outcome.outdated, outcome.file_gone),
        (0, 0, 0)
    );
    let rounds: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM git_review_snapshots")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(rounds, 1);
}

#[tokio::test]
async fn an_edit_on_disk_makes_a_worktree_review_stale_and_a_refresh_catches_up() {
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
    assert!(!h.service.get(&review_id).await.unwrap().staleness.stale);

    h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);
    let stale = h.service.get(&review_id).await.unwrap();
    assert!(stale.staleness.stale);
    assert!(stale.staleness.files_changed);
    assert!(!stale.staleness.head_moved);
    assert_eq!(stale.staleness.new_commits, None);

    let outcome = h.service.refresh(&review_id).await.unwrap();
    assert_eq!(outcome.review.latest_sequence, 2);
    assert_eq!((outcome.review.added, outcome.review.removed), (2, 0));
    assert!(!h.service.get(&review_id).await.unwrap().staleness.stale);
}

#[tokio::test]
async fn a_change_that_leaves_the_round_as_it_was_stops_being_stale_without_making_a_round() {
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

    // Staging something changes the index, not what this review shows.
    h.repo.set_index(&[("other.rs", "x\n")]);
    let stale = h.service.get(&review_id).await.unwrap();
    assert!(stale.staleness.stale && stale.staleness.files_changed);

    let outcome = h.service.refresh(&review_id).await.unwrap();

    assert_eq!(outcome.review.latest_sequence, 1, "the round stands");
    assert!(!h.service.get(&review_id).await.unwrap().staleness.stale);
}

#[tokio::test]
async fn a_deleted_branch_leaves_the_review_readable_and_stale() {
    let h = Harness::new().await;
    let (review, _) = first_round(&h).await;
    let (review_id, _) = ids(&review);
    h.repo.delete_branch("feat");

    let read = h.service.get(&review_id).await.unwrap();

    assert!(
        read.staleness.stale,
        "it can't be compared any more, so it can't be current"
    );
    assert_eq!(
        read.files_changed, 3,
        "what the round showed is still there"
    );
    let refresh = h.service.refresh(&review_id).await;
    assert!(refresh.is_err(), "and refreshing says why it can't");
}

#[tokio::test]
async fn a_new_comparison_makes_a_round_and_is_remembered() {
    let h = Harness::new().await;
    let (review, _) = first_round(&h).await;
    let (review_id, _) = ids(&review);
    h.repo.set_worktree(&[("a.rs", "alpha\n")]);

    let outcome = h
        .service
        .set_comparison(&review_id, ComparisonSpec::Uncommitted { untracked: true })
        .await
        .unwrap();

    assert_eq!(outcome.review.latest_sequence, 2);
    assert_eq!(
        outcome.review.comparison,
        ComparisonSpecDto::Uncommitted { untracked: true }
    );
    let read = h.service.get(&review_id).await.unwrap();
    assert_eq!(read.comparison, outcome.review.comparison);

    // Asking for the same comparison again is a refresh: nothing new, no round.
    let same = h
        .service
        .set_comparison(&review_id, ComparisonSpec::Uncommitted { untracked: true })
        .await
        .unwrap();
    assert_eq!(same.review.latest_sequence, 2);
}

#[tokio::test]
async fn a_review_still_named_after_its_comparison_is_retitled_when_the_comparison_changes() {
    let h = Harness::new().await;
    let (review, _) = first_round(&h).await;
    let (review_id, _) = ids(&review);
    assert_eq!(review.title, "feat against main");
    h.repo.set_worktree(&[("a.rs", "alpha\n")]);

    let outcome = h
        .service
        .set_comparison(&review_id, ComparisonSpec::Uncommitted { untracked: true })
        .await
        .unwrap();

    assert_eq!(outcome.review.title, "Uncommitted changes");
    assert_eq!(
        h.service.get(&review_id).await.unwrap().title,
        "Uncommitted changes"
    );
}

#[tokio::test]
async fn a_review_the_person_renamed_keeps_its_name_when_the_comparison_changes() {
    let h = Harness::new().await;
    let (review, _) = first_round(&h).await;
    let (review_id, _) = ids(&review);
    h.service
        .rename(&review_id, "Agent's rewrite of a.rs")
        .await
        .unwrap();
    h.repo.set_worktree(&[("a.rs", "alpha\n")]);

    let outcome = h
        .service
        .set_comparison(&review_id, ComparisonSpec::Uncommitted { untracked: true })
        .await
        .unwrap();

    assert_eq!(outcome.review.latest_sequence, 2);
    assert_eq!(outcome.review.title, "Agent's rewrite of a.rs");
}

#[tokio::test]
async fn a_review_whose_folder_is_gone_still_opens_and_says_it_is_stale() {
    let h = Harness::new().await;
    let (review, _) = first_round(&h).await;
    let (review_id, _) = ids(&review);
    std::fs::remove_dir_all(&h.root).unwrap();
    // The app starts afresh: nothing is open, and the folder is not there.
    let cold = h.cold_service();

    let read = cold.get(&review_id).await.unwrap();

    assert!(
        read.staleness.stale,
        "it can't be compared, so it can't be current"
    );
    assert_eq!(read.files_changed, 3, "what it stored is still there");
    assert_eq!(read.title, review.title);
    // And it can still be deleted, which needs no folder either.
    cold.delete(&RecordedThreads::default(), &review_id, false)
        .await
        .unwrap();
    assert!(cold.list(None).await.unwrap().is_empty());
}

/// What git is asked to read while the next round of a review with one
/// discussion on the file `b.rs` (which the round does not touch) is made.
async fn reads_to_refresh(with_discussion: bool) -> usize {
    let h = Harness::new().await;
    let (review, feat) = first_round(&h).await;
    let (review_id, round_one) = ids(&review);
    if with_discussion {
        let list = all_files(&h, &review).await;
        let blob = BlobId::parse(file(&list, "b.rs").new_blob.as_deref().unwrap()).unwrap();
        discuss(
            &h,
            &review_id,
            &round_one,
            Note {
                id: "d-same",
                path: "b.rs",
                lines: (2, 2),
                file: "b1\nb2\nb3\n",
                blob: Some(blob),
            },
        )
        .await;
    }
    let next = h
        .repo
        .add_commit(Some(&feat), &with_a("alpha\nBETA\ngamma\ndelta\nEPSILON\n"));
    h.repo.set_branch("feat", &next);
    let before = h.repo.reads();
    h.service.refresh(&review_id).await.unwrap();
    h.repo.reads() - before
}

#[tokio::test]
async fn a_discussion_in_a_version_that_did_not_change_costs_no_reads() {
    // The blob it was made on is the blob there is: nothing to read or diff.
    assert_eq!(reads_to_refresh(true).await, reads_to_refresh(false).await);
}

#[tokio::test]
async fn a_new_comparison_that_cannot_be_made_changes_nothing() {
    let h = Harness::new().await;
    let (review, _) = first_round(&h).await;
    let (review_id, _) = ids(&review);

    let refused = h
        .service
        .set_comparison(
            &review_id,
            ComparisonSpec::Commit {
                commit: rev("no-such-commit"),
            },
        )
        .await;

    assert!(refused.is_err());
    let read = h.service.get(&review_id).await.unwrap();
    assert_eq!(read.latest_sequence, 1);
    assert_eq!(read.comparison, review.comparison);
    let code_host = h
        .service
        .set_comparison(
            &review_id,
            ComparisonSpec::try_from(ComparisonSpecDto::ChangeRequest {
                host: "github.com".to_owned(),
                project: "o/r".to_owned(),
                number: 1,
            })
            .unwrap(),
        )
        .await;
    assert!(matches!(code_host, Err(AppError::InvalidInput(_))));
}

/// A branch review of `feat` against `main` whose `a.rs` is `text` in the
/// first round, with a discussion on `lines` of it.
async fn review_of_a(h: &Harness, first: &str, lines: (u32, u32)) -> (CommitId, ReviewId) {
    let base = h.repo.add_commit(None, &[("a.rs", "0\n")]);
    let feat = h.repo.add_commit(Some(&base), &[("a.rs", first)]);
    h.repo.set_branch("main", &base);
    h.repo.set_branch("feat", &feat);
    let review = h
        .service
        .create(&h.root, branch_review(), None)
        .await
        .unwrap();
    let (review_id, round_one) = ids(&review);
    let list = all_files(h, &review).await;
    let blob = BlobId::parse(file(&list, "a.rs").new_blob.as_deref().unwrap()).unwrap();
    discuss(
        h,
        &review_id,
        &round_one,
        Note {
            id: "d-line",
            path: "a.rs",
            lines,
            file: first,
            blob: Some(blob),
        },
    )
    .await;
    (feat, review_id)
}

#[tokio::test]
async fn a_file_gaining_its_final_newline_keeps_its_last_line_anchored() {
    let h = Harness::new().await;
    let (feat, review_id) = review_of_a(&h, "1\n2\nlast", (3, 3)).await;
    let terminated = h.repo.add_commit(Some(&feat), &[("a.rs", "1\n2\nlast\n")]);
    h.repo.set_branch("feat", &terminated);

    let outcome = h.service.refresh(&review_id).await.unwrap();

    assert_eq!(outcome.review.latest_sequence, 2);
    assert_eq!(
        (outcome.moved, outcome.outdated, outcome.file_gone),
        (0, 0, 0)
    );
    let all = stored(&h, &review_id).await;
    assert_eq!(find(&all, "d-line").status, AnchorStatus::Current);
    assert_eq!(find(&all, "d-line").anchor.lines.start(), 3);
}

#[tokio::test]
async fn a_file_converted_from_crlf_to_lf_keeps_its_lines_anchored() {
    let h = Harness::new().await;
    let (feat, review_id) = review_of_a(&h, "1\r\n2\r\n3\r\n", (2, 2)).await;
    let converted = h.repo.add_commit(Some(&feat), &[("a.rs", "1\n2\n3\n")]);
    h.repo.set_branch("feat", &converted);

    let outcome = h.service.refresh(&review_id).await.unwrap();

    assert_eq!(outcome.review.latest_sequence, 2);
    assert_eq!(
        (outcome.moved, outcome.outdated, outcome.file_gone),
        (0, 0, 0)
    );
    let all = stored(&h, &review_id).await;
    assert_eq!(find(&all, "d-line").status, AnchorStatus::Current);
    assert_eq!(find(&all, "d-line").anchor.text, vec!["2".to_owned()]);
}
