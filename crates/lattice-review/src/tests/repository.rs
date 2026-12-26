//! What the repository module writes: each operation lands as one unit of
//! work, deleting cascades, and conversations survive the review they were
//! bound to.

use super::support::{Harness, RecordedThreads};
use crate::kept::{Keep, KeptBlob};
use crate::repository::{
    self, insert_test_discussion, AnchorUpdate, FileStats, ReviewRecord, SnapshotAppend,
    SnapshotRecord, TestDiscussion,
};
use lattice_core::domain::git_review::anchor::capture;
use lattice_core::domain::git_review::{
    AnchorStatus, BlobId, BlobRef, ChangeStatus, CommitId, ComparisonSpec, DiscussionId,
    FileChange, FileMode, GeneratedReason, HeadKind, LineSpan, LineStats, RepoPath, ReviewId,
    ReviewState, Side, SnapshotId,
};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::AppError;
use sqlx::SqlitePool;

fn review_id(text: &str) -> ReviewId {
    ReviewId::parse(text).unwrap()
}

fn snapshot_id(text: &str) -> SnapshotId {
    SnapshotId::parse(text).unwrap()
}

fn commit(seed: char) -> CommitId {
    CommitId::parse(&seed.to_string().repeat(40)).unwrap()
}

fn blob(seed: char) -> BlobId {
    BlobId::parse(&seed.to_string().repeat(40)).unwrap()
}

fn record(id: &str) -> ReviewRecord {
    ReviewRecord {
        id: review_id(id),
        root: Some("/work/lattice".to_owned()),
        title: "Uncommitted changes".to_owned(),
        comparison: ComparisonSpec::Uncommitted { untracked: true },
        lens: lattice_core::domain::git_review::ReviewLens::default(),
        state: ReviewState::Open,
        created_at: 10,
        updated_at: 10,
    }
}

fn round(id: &str, review: &str, sequence: u32) -> SnapshotRecord {
    SnapshotRecord {
        id: snapshot_id(id),
        review_id: review_id(review),
        sequence,
        base_commit: Some(commit('a')),
        merge_base: None,
        head_kind: HeadKind::Worktree,
        head_commit: Some(commit('a')),
        fingerprint: "v1 base=empty head=index head_commit=- index=- worktree=-".to_owned(),
        truncated: false,
        created_at: 10,
    }
}

fn side(seed: char, mode: FileMode, size: Option<u64>) -> Option<BlobRef> {
    Some(BlobRef {
        id: blob(seed),
        mode,
        size,
    })
}

fn modified(path: &str) -> FileChange {
    FileChange {
        path: RepoPath::parse(path).unwrap(),
        old_path: None,
        status: ChangeStatus::Modified,
        old: side('1', FileMode::Regular, Some(10)),
        new: side('2', FileMode::Regular, Some(12)),
        stats: Some(LineStats {
            added: 3,
            removed: 1,
        }),
        whitespace_only: Some(false),
        binary: false,
        generated: None,
        language: lattice_core::shared::fs::language::language_for(path),
    }
}

fn renamed() -> FileChange {
    FileChange {
        path: RepoPath::parse("src/new.rs").unwrap(),
        old_path: Some(RepoPath::parse("src/old.rs").unwrap()),
        status: ChangeStatus::Renamed { similarity: 87 },
        old: side('3', FileMode::Regular, None),
        new: side('4', FileMode::Executable, Some(40)),
        stats: None,
        whitespace_only: None,
        binary: false,
        generated: Some(GeneratedReason::Lockfile),
        language: Some("rust".to_owned()),
    }
}

async fn database() -> (Database, SqlitePool) {
    let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap();
    (Database::new(pool.clone()), pool)
}

async fn count(pool: &SqlitePool, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn made(db: &Database, id: &str, files: &[FileChange]) {
    repository::create_review(
        db,
        &record(id),
        &round(&format!("{id}-1"), id, 1),
        files,
        &Keep::NOTHING,
    )
    .await
    .unwrap();
}

fn anchor(snapshot: &str, path: &str) -> lattice_core::domain::git_review::Anchor {
    capture(
        snapshot_id(snapshot),
        Side::Head,
        RepoPath::parse(path).unwrap(),
        LineSpan::lines(1, 1).unwrap(),
        Some(blob('2')),
        "one\ntwo\n",
    )
    .unwrap()
}

async fn discuss(
    db: &Database,
    review: &str,
    round: &str,
    id: &str,
    author: &str,
    status: &str,
    resolved: bool,
) {
    insert_test_discussion(
        db,
        &TestDiscussion {
            id,
            review: &review_id(review),
            anchor: &anchor(round, "a.rs"),
            status: AnchorStatus::Current,
            resolved,
            comment: (author, status),
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_review_its_first_round_and_its_files_are_stored_and_read_back_as_they_were() {
    let (db, _) = database().await;
    let files = vec![modified("a.rs"), renamed(), modified("b.rs")];

    made(&db, "r1", &files).await;

    let listing = repository::snapshot_listing(&db, &review_id("r1"), &snapshot_id("r1-1"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(listing.files, files, "tree order, every field");
    assert_eq!(listing.context.review, record("r1"));
    assert_eq!(listing.context.snapshot, round("r1-1", "r1", 1));
    assert_eq!(listing.context.latest_sequence, 1);
}

#[tokio::test]
async fn a_file_is_found_by_the_path_it_has_on_a_side_and_a_renamed_one_by_each_name() {
    let (db, _) = database().await;
    made(&db, "r1", &[modified("a.rs"), renamed()]).await;
    let round = snapshot_id("r1-1");
    let find = |path: &str, side: Side| {
        let (db, round, path) = (db.clone(), round.clone(), RepoPath::parse(path).unwrap());
        async move {
            repository::snapshot_file_on(&db, &round, &path, side)
                .await
                .unwrap()
                .map(|file| file.path.as_str().to_owned())
        }
    };

    assert_eq!(find("a.rs", Side::Head).await.as_deref(), Some("a.rs"));
    assert_eq!(find("a.rs", Side::Base).await.as_deref(), Some("a.rs"));
    assert_eq!(
        find("src/new.rs", Side::Head).await.as_deref(),
        Some("src/new.rs")
    );
    assert_eq!(
        find("src/old.rs", Side::Base).await.as_deref(),
        Some("src/new.rs")
    );
    assert_eq!(
        find("src/old.rs", Side::Head).await,
        None,
        "the old name is the base's"
    );
    assert_eq!(
        find("src/new.rs", Side::Base).await,
        None,
        "and the new name is the head's"
    );
}

#[tokio::test]
async fn a_file_the_database_refuses_leaves_no_review_behind() {
    let (db, pool) = database().await;
    // The same path twice breaks the round's primary key after the review and
    // the round are already in.
    let files = vec![modified("a.rs"), modified("a.rs")];

    let refused = repository::create_review(
        &db,
        &record("r1"),
        &round("s1", "r1", 1),
        &files,
        &Keep::NOTHING,
    )
    .await;

    assert!(matches!(refused, Err(AppError::Database(_))), "{refused:?}");
    for table in ["git_reviews", "git_review_snapshots", "git_review_files"] {
        assert_eq!(count(&pool, table).await, 0, "{table} must be empty");
    }
    assert!(repository::review_record(&db, &review_id("r1"))
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn an_appended_round_brings_its_files_and_the_anchors_it_moved_in_one_write() {
    let (db, pool) = database().await;
    made(&db, "r1", &[modified("a.rs")]).await;
    discuss(&db, "r1", "r1-1", "d1", "user", "posted", false).await;
    let moved = AnchorUpdate {
        discussion: DiscussionId::parse("d1").unwrap(),
        anchor: anchor("r1-2", "b.rs"),
        status: AnchorStatus::Moved,
    };

    repository::append_snapshot(
        &db,
        &SnapshotAppend {
            review: &review_id("r1"),
            snapshot: &round("r1-2", "r1", 2),
            files: &[modified("b.rs")],
            comparison: Some(&ComparisonSpec::Staged),
            root: None,
            title: Some("Staged changes"),
            anchors: std::slice::from_ref(&moved),
            discussions_read: &[DiscussionId::parse("d1").unwrap()],
            keep: &Keep::NOTHING,
            now: 99,
        },
    )
    .await
    .unwrap();

    let stored = repository::review_discussions(&db, &review_id("r1"))
        .await
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].anchor, moved.anchor);
    assert_eq!(stored[0].status, AnchorStatus::Moved);
    let (review, latest) = repository::review_with_latest(&db, &review_id("r1"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(latest.sequence, 2);
    assert_eq!(review.updated_at, 99);
    assert_eq!(review.comparison, ComparisonSpec::Staged);
    assert_eq!(review.title, "Staged changes");
    assert_eq!(
        count(&pool, "git_review_files").await,
        2,
        "round 1 stays readable"
    );
    let path: String = sqlx::query_scalar("SELECT path FROM git_review_discussions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(path, "b.rs", "the columns follow the anchor");
}

#[tokio::test]
async fn a_round_that_is_not_the_next_one_is_refused_and_nothing_is_written() {
    let (db, pool) = database().await;
    made(&db, "r1", &[modified("a.rs")]).await;

    let skipped = repository::append_snapshot(
        &db,
        &SnapshotAppend {
            review: &review_id("r1"),
            snapshot: &round("r1-3", "r1", 3),
            files: &[modified("b.rs")],
            comparison: None,
            root: None,
            title: None,
            anchors: &[],
            discussions_read: &[],
            keep: &Keep::NOTHING,
            now: 99,
        },
    )
    .await;
    let repeated = repository::append_snapshot(
        &db,
        &SnapshotAppend {
            review: &review_id("r1"),
            snapshot: &round("r1-again", "r1", 1),
            files: &[],
            comparison: None,
            root: None,
            title: None,
            anchors: &[],
            discussions_read: &[],
            keep: &Keep::NOTHING,
            now: 99,
        },
    )
    .await;

    assert!(matches!(skipped, Err(AppError::Conflict(_))), "{skipped:?}");
    assert!(
        matches!(repeated, Err(AppError::Conflict(_))),
        "{repeated:?}"
    );
    assert_eq!(count(&pool, "git_review_snapshots").await, 1);
    assert_eq!(count(&pool, "git_review_files").await, 1);
}

#[tokio::test]
async fn a_refresh_that_never_saw_a_discussion_cannot_be_written() {
    let (db, pool) = database().await;
    made(&db, "r1", &[modified("a.rs")]).await;
    discuss(
        &db,
        "r1",
        "r1-1",
        "added-meanwhile",
        "user",
        "posted",
        false,
    )
    .await;

    let refused = repository::append_snapshot(
        &db,
        &SnapshotAppend {
            review: &review_id("r1"),
            snapshot: &round("r1-2", "r1", 2),
            files: &[modified("b.rs")],
            comparison: None,
            root: None,
            title: None,
            anchors: &[],
            discussions_read: &[],
            keep: &Keep::NOTHING,
            now: 99,
        },
    )
    .await;

    assert!(matches!(refused, Err(AppError::Conflict(_))), "{refused:?}");
    assert_eq!(count(&pool, "git_review_snapshots").await, 1);
}

#[tokio::test]
async fn stats_are_written_to_the_round_they_came_from_and_a_binary_file_stays_binary() {
    let (db, _) = database().await;
    let mut pending = modified("a.rs");
    pending.stats = None;
    pending.whitespace_only = None;
    made(&db, "r1", &[pending, modified("b.png")]).await;

    repository::update_stats(
        &db,
        &snapshot_id("r1-1"),
        &[
            FileStats {
                path: RepoPath::parse("a.rs").unwrap(),
                stats: Some(LineStats {
                    added: 7,
                    removed: 2,
                }),
                whitespace_only: Some(true),
                binary: false,
            },
            FileStats {
                path: RepoPath::parse("b.png").unwrap(),
                stats: None,
                whitespace_only: None,
                binary: true,
            },
        ],
    )
    .await
    .unwrap();

    let files = repository::snapshot_files(&db, &snapshot_id("r1-1"))
        .await
        .unwrap();
    assert_eq!(
        files[0].stats,
        Some(LineStats {
            added: 7,
            removed: 2
        })
    );
    assert_eq!(files[0].whitespace_only, Some(true));
    assert!(!files[0].binary);
    assert!(files[1].binary);
    assert_eq!(files[1].stats, None);
    let summary = repository::review_summary(&db, &review_id("r1"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (summary.added, summary.removed, summary.stats_pending),
        (7, 2, 0)
    );

    // Duplicate paths in a single batched call apply last-wins counts while
    // preserving MAX(binary, ...) monotonically (including existing binary = 1).
    repository::update_stats(
        &db,
        &snapshot_id("r1-1"),
        &[
            FileStats {
                path: RepoPath::parse("a.rs").unwrap(),
                stats: Some(LineStats {
                    added: 3,
                    removed: 1,
                }),
                whitespace_only: Some(false),
                binary: true,
            },
            FileStats {
                path: RepoPath::parse("a.rs").unwrap(),
                stats: Some(LineStats {
                    added: 9,
                    removed: 4,
                }),
                whitespace_only: Some(false),
                binary: false,
            },
            FileStats {
                path: RepoPath::parse("b.png").unwrap(),
                stats: None,
                whitespace_only: None,
                binary: false,
            },
        ],
    )
    .await
    .unwrap();
    let updated = repository::snapshot_files(&db, &snapshot_id("r1-1"))
        .await
        .unwrap();
    assert_eq!(
        updated[0].stats,
        Some(LineStats {
            added: 9,
            removed: 4
        })
    );
    assert_eq!(updated[0].whitespace_only, Some(false));
    assert!(updated[0].binary);
    assert!(updated[1].binary);
}

#[tokio::test]
async fn a_summary_counts_open_discussions_drafts_and_what_has_not_been_sent() {
    let (db, _) = database().await;
    made(&db, "r1", &[modified("a.rs")]).await;
    discuss(&db, "r1", "r1-1", "d-open", "user", "posted", false).await;
    discuss(&db, "r1", "r1-1", "d-draft", "assistant", "draft", false).await;
    discuss(&db, "r1", "r1-1", "d-settled", "user", "posted", true).await;
    discuss(&db, "r1", "r1-1", "d-forge", "forge", "posted", false).await;

    let summary = repository::review_summary(&db, &review_id("r1"))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(summary.open_discussions, 3);
    assert_eq!(summary.draft_comments, 1);
    // Posted comments of the user's own that no handoff carried yet; a forge's
    // comment is the forge's, and a draft is not posted.
    assert_eq!(summary.unsent_comments, 2);
}

#[tokio::test]
async fn viewed_marks_are_replaced_and_cleared() {
    let (db, _) = database().await;
    made(&db, "r1", &[modified("a.rs")]).await;
    let path = RepoPath::parse("a.rs").unwrap();

    repository::set_viewed(&db, &review_id("r1"), &path, true, 20)
        .await
        .unwrap();
    repository::set_viewed(&db, &review_id("r1"), &path, true, 30)
        .await
        .unwrap();
    let listing = repository::snapshot_listing(&db, &review_id("r1"), &snapshot_id("r1-1"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(listing.marks.len(), 1);
    assert_eq!(
        listing.marks[0].blob,
        blob('2'),
        "the version the round shows"
    );
    assert_eq!(listing.marks[0].viewed_at, 30);

    repository::set_viewed(&db, &review_id("r1"), &path, false, 40)
        .await
        .unwrap();
    let listing = repository::snapshot_listing(&db, &review_id("r1"), &snapshot_id("r1-1"))
        .await
        .unwrap()
        .unwrap();
    assert!(listing.marks.is_empty());
}

#[tokio::test]
async fn deleting_a_review_removes_everything_that_hangs_on_it_and_nothing_else() {
    let (db, pool) = database().await;
    made(&db, "r1", &[modified("a.rs")]).await;
    made(&db, "r2", &[modified("a.rs")]).await;
    discuss(&db, "r1", "r1-1", "d1", "user", "posted", false).await;
    discuss(&db, "r2", "r2-1", "d2", "user", "posted", false).await;
    repository::set_viewed(
        &db,
        &review_id("r1"),
        &RepoPath::parse("a.rs").unwrap(),
        true,
        1,
    )
    .await
    .unwrap();

    repository::delete_review(&db, &review_id("r1"))
        .await
        .unwrap();

    assert_eq!(count(&pool, "git_reviews").await, 1);
    assert_eq!(count(&pool, "git_review_snapshots").await, 1);
    assert_eq!(count(&pool, "git_review_files").await, 1);
    assert_eq!(count(&pool, "git_review_discussions").await, 1);
    assert_eq!(count(&pool, "git_review_comments").await, 1);
    assert_eq!(count(&pool, "git_review_marks").await, 0);
    // A review already gone is not an error.
    repository::delete_review(&db, &review_id("r1"))
        .await
        .unwrap();
}

async fn bound_conversation(pool: &SqlitePool, id: &str, review: &str, tangent_of: Option<&str>) {
    sqlx::query(
        "INSERT INTO conversations (id, title, review_id, tangent_parent_id)
         VALUES (?, 'Chat', ?, ?)",
    )
    .bind(id)
    .bind(review)
    .bind(tangent_of)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn a_conversation_bound_to_a_deleted_review_stays_as_an_ordinary_thread() {
    let h = Harness::new().await;
    h.repo.set_worktree(&[("a.rs", "a\n")]);
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Uncommitted { untracked: true },
            None,
        )
        .await
        .unwrap();
    bound_conversation(&h.pool, "chat-1", &review.id, None).await;
    let threads = RecordedThreads::default();

    h.service
        .delete(&threads, &review_id(&review.id), false)
        .await
        .unwrap();

    let left: Option<String> =
        sqlx::query_scalar("SELECT review_id FROM conversations WHERE id = 'chat-1'")
            .fetch_one(&h.pool)
            .await
            .unwrap();
    assert_eq!(left, None);
    assert!(
        threads.deleted.lock().is_empty(),
        "no conversation was asked to go"
    );
    assert!(h.service.list(None).await.unwrap().is_empty());
}

#[tokio::test]
async fn deleting_with_conversations_hands_each_top_level_thread_to_the_conversation_delete() {
    let h = Harness::new().await;
    h.repo.set_worktree(&[("a.rs", "a\n")]);
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Uncommitted { untracked: true },
            None,
        )
        .await
        .unwrap();
    bound_conversation(&h.pool, "chat-1", &review.id, None).await;
    // A tangent goes with its parent, so it is not deleted twice.
    bound_conversation(&h.pool, "tangent-1", &review.id, Some("chat-1")).await;
    let threads = RecordedThreads::default();

    h.service
        .delete(&threads, &review_id(&review.id), true)
        .await
        .unwrap();

    assert_eq!(*threads.deleted.lock(), vec!["chat-1".to_owned()]);
    assert!(h.service.list(None).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_failing_conversation_delete_keeps_the_review() {
    struct Refuses;
    #[async_trait::async_trait]
    impl crate::service::ReviewThreads for Refuses {
        async fn delete_thread(&self, _: &str) -> lattice_core::shared::Result<()> {
            Err(AppError::Other("refused".to_owned()))
        }
    }
    let h = Harness::new().await;
    h.repo.set_worktree(&[("a.rs", "a\n")]);
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Uncommitted { untracked: true },
            None,
        )
        .await
        .unwrap();
    bound_conversation(&h.pool, "chat-1", &review.id, None).await;

    let result = h
        .service
        .delete(&Refuses, &review_id(&review.id), true)
        .await;

    assert!(result.is_err());
    assert_eq!(h.service.list(None).await.unwrap().len(), 1);
}

fn kept(seed: char, text: &str) -> KeptBlob {
    KeptBlob {
        id: blob(seed),
        text: text.to_owned(),
    }
}

async fn kept_ids(pool: &SqlitePool) -> Vec<String> {
    sqlx::query_scalar("SELECT blob FROM git_review_kept_blobs ORDER BY blob")
        .fetch_all(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn the_versions_a_round_kept_are_written_with_it_and_only_those_a_round_lists_stay() {
    let (db, pool) = database().await;
    // `2` is the version of a.rs the round lists; `9` is no file's version.
    let blobs = [kept('2', "two\n"), kept('9', "nine\n")];

    repository::create_review(
        &db,
        &record("r1"),
        &round("r1-1", "r1", 1),
        &[modified("a.rs")],
        &Keep {
            blobs: &blobs,
            review_bytes: 100,
        },
    )
    .await
    .unwrap();

    assert_eq!(kept_ids(&pool).await, [blob('2').as_str()]);
    let read = repository::kept_texts(&db, &review_id("r1"), &[blob('2'), blob('9')])
        .await
        .unwrap();
    assert_eq!(read.text(&blob('2')), Some("two\n"));
    assert_eq!(read.text(&blob('9')), None);
    // Another review's versions are its own.
    let other = repository::kept_texts(&db, &review_id("r2"), &[blob('2')])
        .await
        .unwrap();
    assert!(other.is_empty());
}

#[tokio::test]
async fn a_round_that_is_refused_takes_the_versions_it_kept_with_it() {
    let (db, pool) = database().await;
    let blobs = [kept('2', "two\n")];
    let keep = Keep {
        blobs: &blobs,
        review_bytes: 100,
    };

    // A review whose files the database refuses.
    let refused = repository::create_review(
        &db,
        &record("r1"),
        &round("s1", "r1", 1),
        &[modified("a.rs"), modified("a.rs")],
        &keep,
    )
    .await;
    assert!(refused.is_err());
    assert_eq!(count(&pool, "git_review_kept_blobs").await, 0);

    // A round that is not the next one.
    made(&db, "r2", &[modified("a.rs")]).await;
    let skipped = repository::append_snapshot(
        &db,
        &SnapshotAppend {
            review: &review_id("r2"),
            snapshot: &round("r2-3", "r2", 3),
            files: &[modified("a.rs")],
            comparison: None,
            root: None,
            title: None,
            anchors: &[],
            discussions_read: &[],
            keep: &keep,
            now: 99,
        },
    )
    .await;
    assert!(matches!(skipped, Err(AppError::Conflict(_))), "{skipped:?}");
    assert_eq!(count(&pool, "git_review_kept_blobs").await, 0);
}

#[tokio::test]
async fn the_reviews_room_is_made_in_the_write_that_needs_it() {
    let (db, pool) = database().await;
    let first = [kept('2', "aaaa")];
    repository::create_review(
        &db,
        &record("r1"),
        &round("r1-1", "r1", 1),
        &[modified("a.rs")],
        &Keep {
            blobs: &first,
            review_bytes: 3,
        },
    )
    .await
    .unwrap();
    assert_eq!(kept_ids(&pool).await, [blob('2').as_str()]);
    // The second round's a.rs is another version (latest, protected); 3 bytes
    // leave no room for the 4-byte earlier unanchored version.
    let second = [kept('5', "bbbb")];
    let newer = FileChange {
        new: side('5', FileMode::Regular, Some(4)),
        ..modified("a.rs")
    };

    repository::append_snapshot(
        &db,
        &SnapshotAppend {
            review: &review_id("r1"),
            snapshot: &round("r1-2", "r1", 2),
            files: &[newer],
            comparison: None,
            root: None,
            title: None,
            anchors: &[],
            discussions_read: &[],
            keep: &Keep {
                blobs: &second,
                review_bytes: 3,
            },
            now: 99,
        },
    )
    .await
    .unwrap();

    assert_eq!(
        kept_ids(&pool).await,
        [blob('5').as_str()],
        "the older version went in the write that kept the newer"
    );
}
