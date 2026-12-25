//! A file's diff: both versions as the page gets them, what is reported
//! instead of hidden, the cache, and rounds that can no longer be read.

use super::support::{ids, Harness};
use lattice_core::application::contracts::git_review::{FileDiffDto, GitReviewDto, LineEndingDto};
use lattice_core::application::ports::git_repository::PathAttributes;
use lattice_core::domain::git_review::{
    ComparisonSpec, DiffOptions, Eol, RepoPath, RevSpec, Whitespace,
};
use lattice_core::shared::AppError;

fn path(text: &str) -> RepoPath {
    RepoPath::parse(text).unwrap()
}

async fn uncommitted(h: &Harness) -> GitReviewDto {
    h.service
        .create(
            &h.root,
            ComparisonSpec::Uncommitted { untracked: true },
            None,
        )
        .await
        .unwrap()
}

async fn diff_of(
    h: &Harness,
    review: &GitReviewDto,
    file: &str,
    options: DiffOptions,
    extended: bool,
) -> Result<FileDiffDto, AppError> {
    let (review, snapshot) = ids(review);
    h.service
        .file_diff(&review, &snapshot, &path(file), options, extended)
        .await
}

#[tokio::test]
async fn a_file_arrives_with_both_versions_in_unix_line_breaks() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "a\r\nb\r\nc\r\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("a.rs", "a\r\nB\r\nc\r\nd\r\n")]);
    let review = uncommitted(&h).await;

    let diff = diff_of(&h, &review, "a.rs", DiffOptions::default(), false)
        .await
        .unwrap();

    assert_eq!(diff.path, "a.rs");
    let (base, head) = (diff.base.unwrap(), diff.head.unwrap());
    assert_eq!(base.text.as_deref(), Some("a\nb\nc\n"));
    assert_eq!(head.text.as_deref(), Some("a\nB\nc\nd\n"));
    assert_eq!(head.line_ending, LineEndingDto::CrLf);
    assert_eq!((head.line_count, head.size), (4, 12));
    assert_eq!((diff.diff.added, diff.diff.removed), (2, 1));
    assert_eq!(diff.diff.changes.len(), 2);
    assert_eq!(diff.diff.changes[0].old.start, 2);
}

#[tokio::test]
async fn an_added_file_has_no_base_and_a_deleted_one_no_head() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("gone.rs", "bye\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("new.rs", "hi\n")]);
    let review = uncommitted(&h).await;

    let added = diff_of(&h, &review, "new.rs", DiffOptions::default(), false)
        .await
        .unwrap();
    assert!(added.base.is_none());
    assert_eq!(added.head.unwrap().text.as_deref(), Some("hi\n"));
    assert_eq!((added.diff.added, added.diff.removed), (1, 0));

    let deleted = diff_of(&h, &review, "gone.rs", DiffOptions::default(), false)
        .await
        .unwrap();
    assert!(deleted.head.is_none());
    assert_eq!(deleted.base.unwrap().text.as_deref(), Some("bye\n"));
    assert_eq!((deleted.diff.added, deleted.diff.removed), (0, 1));
}

#[tokio::test]
async fn a_binary_file_has_its_size_and_no_diff() {
    let h = Harness::new().await;
    h.repo.set_worktree(&[("logo.bin", "PNG\0data")]);
    let review = uncommitted(&h).await;

    let diff = diff_of(&h, &review, "logo.bin", DiffOptions::default(), false)
        .await
        .unwrap();

    let head = diff.head.unwrap();
    assert!(head.binary);
    assert!(head.text.is_none());
    assert_eq!(head.size, 8);
    assert!(diff.diff.changes.is_empty());
}

#[tokio::test]
async fn a_file_over_the_limit_says_so_until_the_person_loads_it_anyway() {
    let h = Harness::new().await;
    let big = format!("{}\n", "x".repeat(2 * 1024 * 1024 + 10));
    h.repo.set_worktree(&[("big.txt", big.as_str())]);
    let review = uncommitted(&h).await;

    let default = diff_of(&h, &review, "big.txt", DiffOptions::default(), false)
        .await
        .unwrap();
    let head = default.head.unwrap();
    assert!(head.too_large);
    assert!(head.text.is_none());
    assert!(default.diff.changes.is_empty());

    let loaded = diff_of(&h, &review, "big.txt", DiffOptions::default(), true)
        .await
        .unwrap();
    let head = loaded.head.unwrap();
    assert!(!head.too_large);
    assert_eq!(head.text.as_deref(), Some(big.as_str()));
    assert_eq!(loaded.diff.added, 1);
}

#[tokio::test]
async fn the_options_decide_what_counts_as_a_change() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.py", "if x:\n    y\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("a.py", "if x:\n\ty\n")]);
    let review = uncommitted(&h).await;

    let default = diff_of(&h, &review, "a.py", DiffOptions::default(), false)
        .await
        .unwrap();
    assert_eq!(default.diff.changes.len(), 1);
    assert!(default.diff.whitespace_only);

    let ignoring = DiffOptions {
        whitespace: Whitespace::IgnoreAll,
        eol: Eol::Normalize,
    };
    let ignored = diff_of(&h, &review, "a.py", ignoring, false).await.unwrap();
    assert!(ignored.diff.changes.is_empty());
}

#[tokio::test]
async fn a_file_tracked_by_lfs_says_it_is_a_pointer() {
    let h = Harness::new().await;
    h.repo
        .set_worktree(&[("model.bin", "version https://git-lfs.github.com/spec/v1\n")]);
    h.repo.set_attributes(
        "model.bin",
        PathAttributes {
            generated: None,
            diff: true,
            lfs: true,
        },
    );
    let review = uncommitted(&h).await;

    let diff = diff_of(&h, &review, "model.bin", DiffOptions::default(), false)
        .await
        .unwrap();

    assert!(diff.head.unwrap().lfs);
}

#[tokio::test]
async fn a_path_the_round_does_not_list_is_not_found() {
    let h = Harness::new().await;
    h.repo.set_worktree(&[("a.rs", "a\n")]);
    let review = uncommitted(&h).await;

    let missing = diff_of(&h, &review, "b.rs", DiffOptions::default(), false).await;

    assert!(matches!(missing, Err(AppError::NotFound(_))), "{missing:?}");
}

#[tokio::test]
async fn a_committed_round_is_read_once_and_a_working_folder_is_read_every_time() {
    let h = Harness::new().await;
    let base = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    let feat = h.repo.add_commit(Some(&base), &[("a.rs", "1\n2\n")]);
    h.repo.set_branch("main", &base);
    h.repo.set_branch("feat", &feat);
    let committed = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Branch {
                head: RevSpec::parse("feat").unwrap(),
                base: None,
            },
            None,
        )
        .await
        .unwrap();
    let before = h.repo.reads();
    let first = diff_of(&h, &committed, "a.rs", DiffOptions::default(), false)
        .await
        .unwrap();
    let after_first = h.repo.reads();
    let second = diff_of(&h, &committed, "a.rs", DiffOptions::default(), false)
        .await
        .unwrap();

    assert_eq!(first, second);
    assert_eq!(
        h.repo.reads() - before,
        after_first - before,
        "the second look read nothing"
    );
    assert_eq!(after_first - before, 2);
    // Another set of options is another entry.
    let exact = DiffOptions {
        whitespace: Whitespace::Exact,
        eol: Eol::Exact,
    };
    diff_of(&h, &committed, "a.rs", exact, false).await.unwrap();
    assert_eq!(h.repo.reads(), after_first + 2);

    h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);
    let working = uncommitted(&h).await;
    let before = h.repo.reads();
    diff_of(&h, &working, "a.rs", DiffOptions::default(), false)
        .await
        .unwrap();
    diff_of(&h, &working, "a.rs", DiffOptions::default(), false)
        .await
        .unwrap();
    assert_eq!(
        h.repo.reads() - before,
        2,
        "files on disk can change, so they are not cached: the base is read each time, the head from the review's copy"
    );
}

#[tokio::test]
async fn an_earlier_round_of_the_working_folder_is_read_from_what_the_review_kept_of_it() {
    let h = Harness::new().await;
    let base = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    let feat = h.repo.add_commit(Some(&base), &[("a.rs", "1\n2\n")]);
    h.repo.set_branch("main", &base);
    h.repo.set_branch("feat", &feat);
    let committed = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Branch {
                head: RevSpec::parse("feat").unwrap(),
                base: None,
            },
            None,
        )
        .await
        .unwrap();
    h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);
    let working = uncommitted(&h).await;
    let (working_id, _) = ids(&working);
    h.repo.set_worktree(&[("a.rs", "1\n2\n3\n4\n")]);
    h.service.refresh(&working_id).await.unwrap();

    // Round 1 of the working-folder review is no longer the latest, and the
    // file has moved on, but the review kept what the round read.
    let earlier = diff_of(&h, &working, "a.rs", DiffOptions::default(), false)
        .await
        .unwrap();
    assert_eq!(earlier.head.unwrap().text.as_deref(), Some("1\n2\n3\n"));

    // Without that copy the file on disk is not the round's version.
    sqlx::query("DELETE FROM git_review_kept_blobs")
        .execute(&h.pool)
        .await
        .unwrap();
    let refused = diff_of(&h, &working, "a.rs", DiffOptions::default(), false).await;
    assert!(
        matches!(refused, Err(AppError::InvalidState(_))),
        "{refused:?}"
    );

    // A committed round reads again whatever has happened since.
    let (committed_id, _) = ids(&committed);
    let feat_two = h.repo.add_commit(Some(&feat), &[("a.rs", "1\n2\n3\n")]);
    h.repo.set_branch("feat", &feat_two);
    h.service.refresh(&committed_id).await.unwrap();
    let reread = diff_of(&h, &committed, "a.rs", DiffOptions::default(), false)
        .await
        .unwrap();
    assert_eq!(reread.head.unwrap().text.as_deref(), Some("1\n2\n"));
}

#[tokio::test]
async fn a_file_is_read_at_any_commit_the_repository_knows() {
    let h = Harness::new().await;
    let first = h
        .repo
        .add_commit(None, &[("a.rs", "one\n"), ("big/x.rs", "x\n")]);
    let second = h.repo.add_commit(Some(&first), &[("a.rs", "one\ntwo\n")]);
    h.repo.set_branch("main", &second);
    h.repo.set_worktree(&[("a.rs", "one\ntwo\nthree\n")]);
    let review = uncommitted(&h).await;
    let (review_id, _) = ids(&review);

    let then = h
        .service
        .file_at(
            &review_id,
            path("a.rs"),
            RevSpec::parse(first.as_str()).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(then.text.as_deref(), Some("one\n"));

    let by_name = h
        .service
        .file_at(&review_id, path("a.rs"), RevSpec::parse("main").unwrap())
        .await
        .unwrap();
    assert_eq!(by_name.text.as_deref(), Some("one\ntwo\n"));

    let absent = h
        .service
        .file_at(
            &review_id,
            path("later.rs"),
            RevSpec::parse(first.as_str()).unwrap(),
        )
        .await;
    assert!(matches!(absent, Err(AppError::NotFound(_))), "{absent:?}");
    let unknown = h
        .service
        .file_at(
            &review_id,
            path("a.rs"),
            RevSpec::parse("no-such-ref").unwrap(),
        )
        .await;
    assert!(unknown.is_err());
}

#[tokio::test]
async fn a_file_at_a_commit_is_found_by_its_path_without_walking_the_tree() {
    let h = Harness::new().await;
    let first = h.repo.add_commit(
        None,
        &[("a.rs", "a\n"), ("b.rs", "b\n"), ("dir/c.rs", "c\n")],
    );
    h.repo.set_branch("main", &first);
    h.repo.set_worktree(&[("a.rs", "a\n2\n")]);
    let review = uncommitted(&h).await;
    let (review_id, _) = ids(&review);
    // Were the tree walked, this bound would cut it before `dir/c.rs`.
    h.repo.truncate_changes_at(Some(1));
    let at = |file: &str| {
        h.service.file_at(
            &review_id,
            path(file),
            RevSpec::parse(first.as_str()).unwrap(),
        )
    };

    assert_eq!(at("dir/c.rs").await.unwrap().text.as_deref(), Some("c\n"));
    assert_eq!(at("b.rs").await.unwrap().text.as_deref(), Some("b\n"));
    // A folder is not a file, so there is nothing to show at it.
    assert!(matches!(at("dir").await, Err(AppError::NotFound(_))));
}

#[tokio::test]
async fn a_working_folder_file_edited_after_the_round_is_shown_as_the_round_kept_it() {
    // No stats at creation, so a diff that taught them would show.
    let h = Harness::with_stats_budget(std::time::Duration::ZERO).await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("a.rs", "1\n2\n")]);
    let review = uncommitted(&h).await;
    let (review_id, _) = ids(&review);

    h.repo.set_worktree(&[("a.rs", "1\nsomething else\n")]);
    let shown = diff_of(&h, &review, "a.rs", DiffOptions::default(), false)
        .await
        .unwrap();

    assert_eq!(
        shown.head.unwrap().text.as_deref(),
        Some("1\n2\n"),
        "the round's version, not what is on disk now"
    );
    assert!(h.service.get(&review_id).await.unwrap().stats_complete);
}

#[tokio::test]
async fn a_working_folder_file_edited_after_the_round_is_not_shown_as_the_rounds_when_it_was_not_kept(
) {
    // No stats at creation, so a diff that taught them would show.
    let h = Harness::with_stats_budget(std::time::Duration::ZERO).await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("a.rs", "1\n2\n")]);
    let review = uncommitted(&h).await;
    let (review_id, _) = ids(&review);
    sqlx::query("DELETE FROM git_review_kept_blobs")
        .execute(&h.pool)
        .await
        .unwrap();

    h.repo.set_worktree(&[("a.rs", "1\nsomething else\n")]);
    let refused = diff_of(&h, &review, "a.rs", DiffOptions::default(), false).await;

    match refused {
        Err(AppError::InvalidState(message)) => {
            assert_eq!(
                message,
                "a.rs changed after this round. Refresh to see it as it is now."
            );
        }
        other => panic!("an edited file is not the round's: {other:?}"),
    }
    let read = h.service.get(&review_id).await.unwrap();
    assert!(
        !read.stats_complete,
        "nothing was learned from the edited file"
    );

    // Put back as it was, it is the round's again, and teaches its counts.
    h.repo.set_worktree(&[("a.rs", "1\n2\n")]);
    let shown = diff_of(&h, &review, "a.rs", DiffOptions::default(), false)
        .await
        .unwrap();
    assert_eq!(shown.head.unwrap().text.as_deref(), Some("1\n2\n"));
    assert!(h.service.get(&review_id).await.unwrap().stats_complete);
}

#[tokio::test]
async fn a_staged_file_changed_after_the_round_is_shown_as_the_round_kept_it() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_index(&[("a.rs", "1\nstaged\n")]);
    let review = h
        .service
        .create(&h.root, ComparisonSpec::Staged, None)
        .await
        .unwrap();

    h.repo.set_index(&[("a.rs", "1\nstaged again\n")]);
    let shown = diff_of(&h, &review, "a.rs", DiffOptions::default(), false)
        .await
        .unwrap();

    assert_eq!(shown.head.unwrap().text.as_deref(), Some("1\nstaged\n"));
}

#[tokio::test]
async fn a_working_folder_file_between_one_and_two_mib_is_kept_with_its_round() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("medium.txt", "start\n")]);
    h.repo.set_branch("main", &c1);
    let round_text = format!("start\n{}\n", "x".repeat(1_500_000));
    h.repo.set_worktree(&[("medium.txt", round_text.as_str())]);
    let review = uncommitted(&h).await;

    h.repo.set_worktree(&[("medium.txt", "edited later\n")]);
    let shown = diff_of(&h, &review, "medium.txt", DiffOptions::default(), false)
        .await
        .unwrap();

    assert_eq!(
        shown.head.unwrap().text.as_deref(),
        Some(round_text.as_str())
    );
}

#[tokio::test]
async fn a_file_that_gitattributes_say_is_not_text_shows_sizes_only_whatever_its_bytes_look_like() {
    let h = Harness::new().await;
    let base = h.repo.add_commit(None, &[("keep.rs", "k\n")]);
    // Two files with the same text, so the same blobs; one is `-diff`.
    let feat = h.repo.add_commit(
        Some(&base),
        &[
            ("keep.rs", "k\n"),
            ("data.txt", "hello\nworld\n"),
            ("plain.txt", "hello\nworld\n"),
        ],
    );
    h.repo.set_branch("main", &base);
    h.repo.set_branch("feat", &feat);
    h.repo.set_attributes(
        "data.txt",
        PathAttributes {
            generated: None,
            diff: false,
            lfs: false,
        },
    );
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Branch {
                head: RevSpec::parse("feat").unwrap(),
                base: None,
            },
            None,
        )
        .await
        .unwrap();

    let data = diff_of(&h, &review, "data.txt", DiffOptions::default(), false)
        .await
        .unwrap();
    let head = data.head.unwrap();
    assert!(head.binary, "the column agrees with the list");
    assert!(head.text.is_none());
    assert_eq!(head.size, 12);
    assert!(data.diff.changes.is_empty());

    // The same bytes under a path that is text are still text: the cache does
    // not hand one the other's answer.
    let plain = diff_of(&h, &review, "plain.txt", DiffOptions::default(), false)
        .await
        .unwrap();
    let head = plain.head.unwrap();
    assert!(!head.binary);
    assert_eq!(head.text.as_deref(), Some("hello\nworld\n"));
    assert_eq!(plain.diff.added, 2);
}
