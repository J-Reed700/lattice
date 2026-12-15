//! The versions of files that git does not keep: what a round keeps of the
//! staged files and the files on disk, what a review drops when it holds too
//! much, and what a discussion on an edited file owes to them.

use super::support::{all_files, ids, Harness, LcsDiff, RecordedThreads};
use crate::features::git_review::discussions::Writer;
use crate::features::git_review::kept::KeptLimits;
use crate::features::git_review::service::GitReviewService;
use lattice_core::application::contracts::git_review::{AnchorDto, AnchorStatusDto, SideDto};
use lattice_core::application::ports::git_repository::{GitOpenerPort, PathAttributes};
use lattice_core::domain::git_review::{
    CommentBody, CommentKind, ComparisonSpec, ReviewId, SnapshotId,
};
use sqlx::Row;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

fn on_disk() -> ComparisonSpec {
    ComparisonSpec::Uncommitted { untracked: true }
}

/// The texts the review kept.
async fn kept(h: &Harness) -> BTreeSet<String> {
    sqlx::query("SELECT text FROM git_review_kept_blobs")
        .fetch_all(&h.pool)
        .await
        .unwrap()
        .iter()
        .map(|row| row.get::<String, _>("text"))
        .collect()
}

fn texts(of: &[&str]) -> BTreeSet<String> {
    of.iter().map(|text| (*text).to_owned()).collect()
}

/// A service over the harness's database and repository with other bounds on
/// what it keeps, and a clock that only moves forward.
fn keeping(h: &Harness, limits: KeptLimits) -> Arc<GitReviewService> {
    let ticks = Arc::new(AtomicI64::new(1_000));
    Arc::new(
        GitReviewService::new(
            h.database.clone(),
            Arc::clone(&h.opener) as Arc<dyn GitOpenerPort>,
            Arc::new(LcsDiff),
        )
        .with_clock(Arc::new(move || ticks.fetch_add(1, Ordering::SeqCst)))
        .with_kept_limits(limits),
    )
}

async fn anchor_on(
    service: &GitReviewService,
    review: &ReviewId,
    round: &SnapshotId,
    path: &str,
    line: u32,
) {
    service
        .add_discussion(
            review,
            AnchorDto {
                snapshot_id: round.as_str().to_owned(),
                side: SideDto::Head,
                path: path.to_owned(),
                start_line: line,
                line_count: 1,
            },
            CommentKind::Comment,
            CommentBody::parse("Look at this.").unwrap(),
            None,
            Writer::User,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn a_round_made_from_the_files_on_disk_keeps_the_versions_it_read() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n"), ("b.rs", "b\n")]);
    h.repo.set_branch("main", &c1);
    h.repo
        .set_worktree(&[("a.rs", "1\n2\n"), ("b.rs", "b\nc\n"), ("n.rs", "n\n")]);

    let review = h.service.create(&h.root, on_disk(), None).await.unwrap();

    // The head side only: the base is a commit, which git keeps.
    assert_eq!(kept(&h).await, texts(&["1\n2\n", "b\nc\n", "n\n"]));
    let blobs: BTreeSet<String> = all_files(&h, &review)
        .await
        .files
        .iter()
        .filter_map(|file| file.new_blob.clone())
        .collect();
    let stored: BTreeSet<String> = sqlx::query("SELECT blob FROM git_review_kept_blobs")
        .fetch_all(&h.pool)
        .await
        .unwrap()
        .iter()
        .map(|row| row.get::<String, _>("blob"))
        .collect();
    assert_eq!(
        stored, blobs,
        "each is kept under the id the round recorded for it"
    );
}

#[tokio::test]
async fn a_round_made_from_commits_keeps_nothing() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    let c2 = h.repo.add_commit(Some(&c1), &[("a.rs", "1\n2\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_branch("feat", &c2);

    h.service
        .create(
            &h.root,
            ComparisonSpec::Branch {
                head: lattice_core::domain::git_review::RevSpec::parse("feat").unwrap(),
                base: None,
            },
            None,
        )
        .await
        .unwrap();

    assert!(kept(&h).await.is_empty());
}

#[tokio::test]
async fn binary_generated_and_oversize_versions_are_not_kept() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("keep.rs", "k\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_attributes(
        "gen.lock",
        PathAttributes {
            generated: Some(true),
            diff: true,
            lfs: false,
        },
    );
    h.repo.set_attributes(
        "bin.dat",
        PathAttributes {
            generated: None,
            diff: false,
            lfs: false,
        },
    );
    h.repo.set_worktree(&[
        ("keep.rs", "k\n"),
        ("gen.lock", "locked\n"),
        ("bin.dat", "data\n"),
        ("small.rs", "12345\n"),
        ("large.rs", "123456789\n"),
    ]);
    let service = keeping(
        &h,
        KeptLimits {
            blob_bytes: 8,
            ..KeptLimits::default()
        },
    );

    service.create(&h.root, on_disk(), None).await.unwrap();

    assert_eq!(kept(&h).await, texts(&["12345\n"]));
}

#[tokio::test]
async fn a_refresh_keeps_the_new_rounds_versions_and_the_earlier_ones_stay_while_they_can_be_compared(
) {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("a.rs", "1\n2\n")]);
    let review = h.service.create(&h.root, on_disk(), None).await.unwrap();
    let (id, _) = ids(&review);

    h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);
    h.service.refresh(&id).await.unwrap();

    assert_eq!(kept(&h).await, texts(&["1\n2\n", "1\n2\n3\n"]));
}

#[tokio::test]
async fn versions_of_a_file_that_left_the_change_set_are_dropped_unless_a_discussion_holds_them() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n"), ("b.rs", "b\n")]);
    h.repo.set_branch("main", &c1);
    h.repo
        .set_worktree(&[("a.rs", "1\n2\n"), ("b.rs", "b\nc\n")]);
    let review = h.service.create(&h.root, on_disk(), None).await.unwrap();
    let (id, _) = ids(&review);
    assert_eq!(kept(&h).await, texts(&["1\n2\n", "b\nc\n"]));

    // b.rs goes back to what the base has, so the next round does not list it.
    h.repo
        .set_worktree(&[("a.rs", "1\n2\n3\n"), ("b.rs", "b\n")]);
    h.service.refresh(&id).await.unwrap();
    assert_eq!(
        kept(&h).await,
        texts(&["1\n2\n", "1\n2\n3\n"]),
        "nothing can compare b.rs with round 1 now, and nothing is anchored to it"
    );

    // The same again with a discussion on b.rs's version in round 1.
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n"), ("b.rs", "b\n")]);
    h.repo.set_branch("main", &c1);
    h.repo
        .set_worktree(&[("a.rs", "1\n2\n"), ("b.rs", "b\nc\n")]);
    let review = h.service.create(&h.root, on_disk(), None).await.unwrap();
    let (id, round_one) = ids(&review);
    anchor_on(&h.service, &id, &round_one, "b.rs", 2).await;
    h.repo
        .set_worktree(&[("a.rs", "1\n2\n3\n"), ("b.rs", "b\n")]);
    h.service.refresh(&id).await.unwrap();
    assert_eq!(
        kept(&h).await,
        texts(&["1\n2\n", "1\n2\n3\n", "b\nc\n"]),
        "the version a discussion is anchored to stays"
    );
}

#[tokio::test]
async fn past_the_reviews_room_the_oldest_versions_go_first() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "x\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("a.rs", "aaaaaaaa\n")]);
    // Room for one earlier-round 9-byte version alongside the protected latest round, not two.
    let service = keeping(
        &h,
        KeptLimits {
            review_bytes: 15,
            ..KeptLimits::default()
        },
    );
    let review = service.create(&h.root, on_disk(), None).await.unwrap();
    let (id, _) = ids(&review);

    h.repo.set_worktree(&[("a.rs", "bbbbbbbb\n")]);
    service.refresh(&id).await.unwrap();
    assert_eq!(kept(&h).await, texts(&["aaaaaaaa\n", "bbbbbbbb\n"]));
    h.repo.set_worktree(&[("a.rs", "cccccccc\n")]);
    service.refresh(&id).await.unwrap();

    assert_eq!(kept(&h).await, texts(&["bbbbbbbb\n", "cccccccc\n"]));
}

#[tokio::test]
async fn past_the_room_a_version_a_discussion_holds_outlasts_newer_ones_nobody_does() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "x\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("a.rs", "aaaaaaaa\n")]);
    // Smaller than one 9-byte earlier unanchored version, so only protected
    // (latest + anchored) versions survive past round 3.
    let service = keeping(
        &h,
        KeptLimits {
            review_bytes: 5,
            ..KeptLimits::default()
        },
    );
    let review = service.create(&h.root, on_disk(), None).await.unwrap();
    let (id, round_one) = ids(&review);
    anchor_on(&service, &id, &round_one, "a.rs", 1).await;

    h.repo.set_worktree(&[("a.rs", "bbbbbbbb\n")]);
    service.refresh(&id).await.unwrap();
    h.repo.set_worktree(&[("a.rs", "cccccccc\n")]);
    service.refresh(&id).await.unwrap();

    assert_eq!(
        kept(&h).await,
        texts(&["aaaaaaaa\n", "cccccccc\n"]),
        "round 2's version went, the oldest but anchored one did not"
    );
}

#[tokio::test]
async fn deleting_a_review_deletes_what_it_kept() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("a.rs", "1\n2\n")]);
    let review = h.service.create(&h.root, on_disk(), None).await.unwrap();
    let (id, _) = ids(&review);
    assert_eq!(kept(&h).await.len(), 1);

    h.service
        .delete(&RecordedThreads::default(), &id, false)
        .await
        .unwrap();

    assert!(kept(&h).await.is_empty());
}

/// A review whose one file has `old` as its base and, on disk, three lines
/// that read the same in two places once it grows.
async fn a_worktree_discussion(h: &Harness) -> (ReviewId, SnapshotId) {
    let c1 = h.repo.add_commit(None, &[("a.rs", "base\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("a.rs", "a\nb\nc\n")]);
    let review = h.service.create(&h.root, on_disk(), None).await.unwrap();
    let (id, round) = ids(&review);
    anchor_on(&h.service, &id, &round, "a.rs", 2).await;
    // The file now holds those lines twice, so only the exact line map can say
    // which of the two the discussion's line became.
    h.repo.set_worktree(&[("a.rs", "z\na\nb\nc\na\nb\nc\n")]);
    (id, round)
}

#[tokio::test]
async fn a_discussion_on_an_edited_file_is_placed_through_the_version_it_was_made_on() {
    let h = Harness::new().await;
    let (id, _) = a_worktree_discussion(&h).await;

    let outcome = h.service.refresh(&id).await.unwrap();

    assert_eq!((outcome.moved, outcome.outdated), (1, 0));
    let found = h.service.discussions(&id, None).await.unwrap();
    assert_eq!(found[0].anchor_status, AnchorStatusDto::Moved);
    assert_eq!(
        found[0].anchor.start_line, 3,
        "b followed the first a, not the second"
    );
    assert_eq!(found[0].quoted, ["b"]);
}

#[tokio::test]
async fn without_the_kept_version_the_same_discussion_cannot_be_told_from_the_copy_and_is_outdated()
{
    let h = Harness::new().await;
    let (id, _) = a_worktree_discussion(&h).await;
    sqlx::query("DELETE FROM git_review_kept_blobs")
        .execute(&h.pool)
        .await
        .unwrap();

    let outcome = h.service.refresh(&id).await.unwrap();

    assert_eq!((outcome.moved, outcome.outdated), (0, 1));
    let found = h.service.discussions(&id, None).await.unwrap();
    assert_eq!(found[0].anchor_status, AnchorStatusDto::Outdated);
}

#[tokio::test]
async fn a_refresh_that_finds_nothing_new_keeps_nothing_new() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("a.rs", "1\n2\n")]);
    let review = h.service.create(&h.root, on_disk(), None).await.unwrap();
    let (id, _) = ids(&review);
    let before = kept(&h).await;

    let outcome = h.service.refresh(&id).await.unwrap();

    assert_eq!(outcome.review.latest_sequence, 1, "no new round");
    assert_eq!(kept(&h).await, before);
}
