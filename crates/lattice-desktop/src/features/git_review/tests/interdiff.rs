//! Comparing a file between two rounds: the version at the head of an earlier
//! round against the version at the head of the latest.

use super::support::{ids, Harness};
use lattice_core::application::contracts::git_review::{FileDiffDto, FileSideDto};
use lattice_core::domain::git_review::{
    ComparisonSpec, DiffOptions, RepoPath, RevSpec, ReviewId, Whitespace,
};
use lattice_core::shared::AppError;

fn path(text: &str) -> RepoPath {
    RepoPath::parse(text).unwrap()
}

fn feat() -> ComparisonSpec {
    ComparisonSpec::Branch {
        head: RevSpec::parse("feat").unwrap(),
        base: None,
    }
}

/// Two rounds of `feat` against `main`. Round 1 ends at a commit with `a.rs`
/// edited, `r.rs`, `u.rs` and `w.rs` added. Round 2 ends at one that edits
/// `a.rs` again, moves `r.rs` to `s.rs`, leaves `u.rs` alone, reflows `w.rs`
/// and adds `n.rs`.
async fn two_rounds() -> (Harness, ReviewId) {
    let h = Harness::new().await;
    let base = h
        .repo
        .add_commit(None, &[("a.rs", "1\n2\n3\n"), ("keep.rs", "k\n")]);
    let first = h.repo.add_commit(
        Some(&base),
        &[
            ("a.rs", "1\nTWO\n3\n"),
            ("keep.rs", "k\n"),
            ("r.rs", "r1\nr2\n"),
            ("u.rs", "u\n"),
            ("w.rs", "a  b\n"),
        ],
    );
    h.repo.set_branch("main", &base);
    h.repo.set_branch("feat", &first);
    let review = h.service.create(&h.root, feat(), None).await.unwrap();
    let (id, _) = ids(&review);
    let second = h.repo.add_commit(
        Some(&first),
        &[
            ("a.rs", "1\nTWO\n3\nFOUR\n"),
            ("keep.rs", "k\n"),
            ("s.rs", "r1\nr2\n"),
            ("u.rs", "u\n"),
            ("w.rs", "a b\n"),
            ("n.rs", "n\n"),
        ],
    );
    h.repo.set_branch("feat", &second);
    let refreshed = h.service.refresh(&id).await.unwrap();
    assert_eq!(refreshed.review.latest_sequence, 2);
    (h, id)
}

async fn between(h: &Harness, id: &ReviewId, file: &str, from: u32) -> FileDiffDto {
    h.service
        .interdiff(id, &path(file), from, DiffOptions::default(), false)
        .await
        .unwrap()
}

fn text(side: &Option<FileSideDto>) -> Option<&str> {
    side.as_ref().and_then(|side| side.text.as_deref())
}

fn texts(diff: &FileDiffDto) -> (Option<&str>, Option<&str>) {
    (text(&diff.base), text(&diff.head))
}

#[tokio::test]
async fn a_file_is_compared_between_the_heads_of_two_rounds() {
    let (h, id) = two_rounds().await;

    let diff = between(&h, &id, "a.rs", 1).await;

    assert_eq!(diff.path, "a.rs");
    assert_eq!(
        texts(&diff),
        (Some("1\nTWO\n3\n"), Some("1\nTWO\n3\nFOUR\n")),
        "round 1's version, not the base's"
    );
    assert_eq!((diff.diff.added, diff.diff.removed), (1, 0));
    assert_eq!(diff.diff.changes.len(), 1);
    assert_eq!(
        (
            diff.diff.changes[0].new.start,
            diff.diff.changes[0].new.count
        ),
        (4, 1)
    );
}

#[tokio::test]
async fn a_file_that_did_not_change_between_the_rounds_has_no_changes() {
    let (h, id) = two_rounds().await;

    let diff = between(&h, &id, "u.rs", 1).await;

    assert_eq!(texts(&diff), (Some("u\n"), Some("u\n")));
    assert!(diff.diff.changes.is_empty());
}

#[tokio::test]
async fn a_file_added_since_that_round_is_all_new() {
    let (h, id) = two_rounds().await;

    let diff = between(&h, &id, "n.rs", 1).await;

    assert!(diff.base.is_none(), "it did not exist at round 1's head");
    assert_eq!(texts(&diff), (None, Some("n\n")));
    assert_eq!((diff.diff.added, diff.diff.removed), (1, 0));
}

#[tokio::test]
async fn a_file_renamed_since_that_round_is_read_under_the_name_it_had() {
    let (h, id) = two_rounds().await;

    let diff = between(&h, &id, "s.rs", 1).await;

    assert_eq!(diff.path, "s.rs", "named as the latest round names it");
    assert_eq!(
        texts(&diff),
        (Some("r1\nr2\n"), Some("r1\nr2\n")),
        "its old version is r.rs's, not nothing"
    );
    assert_eq!((diff.diff.added, diff.diff.removed), (0, 0));
}

#[tokio::test]
async fn a_file_that_was_binary_at_the_base_is_compared_by_its_text_between_rounds() {
    let h = Harness::new().await;
    let base = h.repo.add_commit(None, &[("d.dat", "bin\0ary\n")]);
    let first = h.repo.add_commit(Some(&base), &[("d.dat", "one\n")]);
    h.repo.set_branch("main", &base);
    h.repo.set_branch("feat", &first);
    let review = h.service.create(&h.root, feat(), None).await.unwrap();
    let (id, _) = ids(&review);
    let second = h.repo.add_commit(Some(&first), &[("d.dat", "one\ntwo\n")]);
    h.repo.set_branch("feat", &second);
    h.service.refresh(&id).await.unwrap();

    let diff = between(&h, &id, "d.dat", 1).await;

    assert_eq!(
        texts(&diff),
        (Some("one\n"), Some("one\ntwo\n")),
        "both rounds' versions are text, whatever the base's was"
    );
    assert_eq!((diff.diff.added, diff.diff.removed), (1, 0));
}

#[tokio::test]
async fn the_diff_options_are_the_files_diff_options() {
    let (h, id) = two_rounds().await;

    let as_shown = between(&h, &id, "w.rs", 1).await;
    assert_eq!(as_shown.diff.changes.len(), 1, "spaces inside a line count");

    let ignoring_whitespace = h
        .service
        .interdiff(
            &id,
            &path("w.rs"),
            1,
            DiffOptions {
                whitespace: Whitespace::IgnoreAll,
                ..DiffOptions::default()
            },
            false,
        )
        .await
        .unwrap();
    assert!(ignoring_whitespace.diff.changes.is_empty());
}

#[tokio::test]
async fn a_comparison_reads_each_version_once_and_is_served_from_the_cache_after() {
    let (h, id) = two_rounds().await;
    let before = h.repo.reads();

    between(&h, &id, "a.rs", 1).await;
    let first = h.repo.reads() - before;
    between(&h, &id, "a.rs", 1).await;
    let second = h.repo.reads() - before - first;

    assert_eq!(first, 2, "round 1's version and the latest's");
    assert_eq!(
        second, 0,
        "the cache serves it, as it does a round's own file"
    );
}

#[tokio::test]
async fn only_an_earlier_round_can_be_compared_with_the_latest() {
    let (h, id) = two_rounds().await;
    let ask = |from: u32| {
        let service = std::sync::Arc::clone(&h.service);
        let id = id.clone();
        async move {
            service
                .interdiff(&id, &path("a.rs"), from, DiffOptions::default(), false)
                .await
                .unwrap_err()
        }
    };

    let itself = ask(2).await;
    assert!(
        matches!(&itself, AppError::InvalidInput(text) if text.contains("before the latest")),
        "{itself:?}"
    );
    assert!(matches!(ask(9).await, AppError::InvalidInput(_)));
    let none = ask(0).await;
    assert!(
        matches!(&none, AppError::NotFound(text) if text.contains("no round 0")),
        "{none:?}"
    );
}

#[tokio::test]
async fn a_file_the_latest_round_does_not_list_is_refused() {
    let (h, id) = two_rounds().await;

    let refused = h
        .service
        .interdiff(&id, &path("r.rs"), 1, DiffOptions::default(), false)
        .await
        .unwrap_err();

    assert!(
        matches!(&refused, AppError::NotFound(text) if text.contains("r.rs isn't one of")),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_round_made_from_the_files_on_disk_is_refused_in_words() {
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
    let (id, _) = ids(&review);
    h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);
    assert_eq!(
        h.service.refresh(&id).await.unwrap().review.latest_sequence,
        2
    );

    let refused = h
        .service
        .interdiff(&id, &path("a.rs"), 1, DiffOptions::default(), false)
        .await
        .unwrap_err();

    assert!(
        matches!(
            &refused,
            AppError::InvalidState(text)
                if text == "This round's files on disk weren't kept, so it can't be compared with the latest round."
        ),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_commit_round_cannot_be_compared_with_a_latest_round_of_files_on_disk() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    let c2 = h.repo.add_commit(Some(&c1), &[("a.rs", "1\n2\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_branch("feat", &c2);
    let review = h.service.create(&h.root, feat(), None).await.unwrap();
    let (id, _) = ids(&review);
    h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);
    let next = h
        .service
        .set_comparison(&id, ComparisonSpec::Uncommitted { untracked: true })
        .await
        .unwrap();
    assert_eq!(next.review.latest_sequence, 2);

    let refused = h
        .service
        .interdiff(&id, &path("a.rs"), 1, DiffOptions::default(), false)
        .await
        .unwrap_err();

    assert!(
        matches!(&refused, AppError::InvalidState(text) if text.contains("shows the files on disk")),
        "{refused:?}"
    );
}
