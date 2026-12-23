//! Making a review: what each comparison resolves to, what a round holds, and
//! what is reported rather than hidden.

use super::support::{all_files, file, ids, spec, Harness};
use lattice_core::application::contracts::git_review::{
    ChangeKindDto, ComparisonSpecDto, HeadKindDto, RepositorySettingsDto, ReviewStateDto,
    StalenessDto,
};
use lattice_core::application::ports::git_repository::PathAttributes;
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::domain::git_review::{
    ComparisonSpec, DiffOptions, RangeHead, RepoPath, RevSpec, ReviewId, ReviewState,
};
use lattice_core::shared::AppError;
use std::time::Duration;

fn rev(text: &str) -> RevSpec {
    RevSpec::parse(text).unwrap()
}

fn uncommitted() -> ComparisonSpec {
    ComparisonSpec::Uncommitted { untracked: true }
}

fn invalid_input(result: Result<impl std::fmt::Debug, AppError>) -> String {
    match result {
        Err(AppError::InvalidInput(message)) => message,
        other => panic!("expected a refusal as invalid input, got {other:?}"),
    }
}

#[tokio::test]
async fn an_uncommitted_review_lists_what_changed_on_disk_with_its_counts() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(
        None,
        &[
            ("a.rs", "one\ntwo\nthree\n"),
            ("b.rs", "keep\n"),
            ("old.rs", "gone\n"),
        ],
    );
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[
        ("a.rs", "one\nTWO\nthree\nfour\n"),
        ("b.rs", "keep\n"),
        ("new.rs", "fresh\n"),
    ]);

    let review = h
        .service
        .create(&h.root, uncommitted(), None)
        .await
        .unwrap();

    assert_eq!(review.title, "Uncommitted changes");
    assert_eq!(review.latest_sequence, 1);
    assert_eq!(review.snapshot.sequence, 1);
    assert_eq!(review.snapshot.head_kind, HeadKindDto::Worktree);
    assert_eq!(review.snapshot.base_commit.as_deref(), Some(c1.as_str()));
    assert_eq!(review.staleness, StalenessDto::FRESH);
    assert_eq!(review.files_changed, 3);
    assert_eq!((review.added, review.removed), (3, 2));
    assert!(review.stats_complete);
    let list = all_files(&h, &review).await;
    assert_eq!(list.total, 3);
    assert_eq!(file(&list, "a.rs").status, ChangeKindDto::Modified);
    assert_eq!(
        (file(&list, "a.rs").added, file(&list, "a.rs").removed),
        (Some(2), Some(1))
    );
    assert_eq!(file(&list, "new.rs").status, ChangeKindDto::Added);
    assert_eq!(file(&list, "old.rs").status, ChangeKindDto::Deleted);
    assert_eq!(file(&list, "a.rs").language.as_deref(), Some("rust"));
}

#[tokio::test]
async fn a_branch_review_compares_with_the_merge_base_not_the_tip_of_the_default_branch() {
    let h = Harness::new().await;
    let base = h.repo.add_commit(None, &[("a.rs", "1\n2\n3\n")]);
    // main moved on after the branch was made; feat did not see z.rs.
    let tip = h
        .repo
        .add_commit(Some(&base), &[("a.rs", "1\n2\n3\n"), ("z.rs", "z\n")]);
    let feat = h.repo.add_commit(Some(&base), &[("a.rs", "1\n2\n3\n4\n")]);
    h.repo.set_branch("main", &tip);
    h.repo.set_branch("feat", &feat);

    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Branch {
                head: rev("feat"),
                base: None,
            },
            None,
        )
        .await
        .unwrap();

    assert_eq!(review.title, "feat against main");
    assert_eq!(review.snapshot.head_kind, HeadKindDto::Commit);
    assert_eq!(review.snapshot.merge_base.as_deref(), Some(base.as_str()));
    assert_eq!(review.snapshot.base_commit.as_deref(), Some(base.as_str()));
    assert_eq!(review.snapshot.head_commit.as_deref(), Some(feat.as_str()));
    let list = all_files(&h, &review).await;
    assert_eq!(
        list.files.len(),
        1,
        "z.rs landed on main and is not a change"
    );
    assert_eq!(file(&list, "a.rs").status, ChangeKindDto::Modified);
}

#[tokio::test]
async fn the_repositorys_own_base_replaces_the_detected_default_branch() {
    let h = Harness::new().await;
    let base = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    let develop = h
        .repo
        .add_commit(Some(&base), &[("a.rs", "1\n"), ("d.rs", "d\n")]);
    let feat = h.repo.add_commit(
        Some(&develop),
        &[("a.rs", "1\n"), ("d.rs", "d\n"), ("f.rs", "f\n")],
    );
    h.repo.set_branch("main", &base);
    h.repo.set_branch("develop", &develop);
    h.repo.set_branch("feat", &feat);
    h.service
        .set_repository_settings(RepositorySettingsDto {
            root: h.root.clone(),
            default_base: Some("develop".to_owned()),
            generated_globs: vec![],
            last_preset_id: None,
        })
        .await
        .unwrap();

    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Branch {
                head: rev("feat"),
                base: None,
            },
            None,
        )
        .await
        .unwrap();

    assert_eq!(review.title, "feat against develop");
    let list = all_files(&h, &review).await;
    let paths: Vec<&str> = list.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, vec!["f.rs"]);
}

#[tokio::test]
async fn reviewing_the_default_branch_against_itself_is_refused_in_so_many_words() {
    let h = Harness::new().await;
    let tip = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    h.repo.set_branch("main", &tip);

    let message = invalid_input(
        h.service
            .create(
                &h.root,
                ComparisonSpec::Branch {
                    head: rev("main"),
                    base: None,
                },
                None,
            )
            .await,
    );

    assert_eq!(message, "Pick a branch other than main");
}

#[tokio::test]
async fn a_branch_with_nothing_of_its_own_has_nothing_to_compare() {
    let h = Harness::new().await;
    let tip = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    h.repo.set_branch("main", &tip);
    h.repo.set_branch("feat", &tip);

    let message = invalid_input(
        h.service
            .create(
                &h.root,
                ComparisonSpec::Branch {
                    head: rev("feat"),
                    base: None,
                },
                None,
            )
            .await,
    );

    assert_eq!(
        message,
        "These two sides are the same commit, so there is nothing to compare."
    );
}

#[tokio::test]
async fn a_commit_is_compared_with_its_first_parent_and_a_root_commit_with_nothing() {
    let h = Harness::new().await;
    let first_commit = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    let next = h
        .repo
        .add_commit(Some(&first_commit), &[("a.rs", "1\n2\n"), ("b.rs", "b\n")]);
    h.repo.set_branch("main", &next);

    let second = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Commit {
                commit: rev(next.as_str()),
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(second.title, format!("Commit {}", next.short()));
    assert_eq!(
        second.snapshot.base_commit.as_deref(),
        Some(first_commit.as_str())
    );
    assert_eq!(second.files_changed, 2);

    let first = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Commit {
                commit: rev(first_commit.as_str()),
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(first.snapshot.base_commit, None);
    let list = all_files(&h, &first).await;
    assert_eq!(file(&list, "a.rs").status, ChangeKindDto::Added);
}

#[tokio::test]
async fn staged_changes_are_the_index_against_head() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_index(&[("a.rs", "1\n2\n"), ("b.rs", "b\n")]);
    h.repo
        .set_worktree(&[("a.rs", "1\n2\n3\n"), ("b.rs", "b\n")]);

    let review = h
        .service
        .create(&h.root, ComparisonSpec::Staged, None)
        .await
        .unwrap();

    assert_eq!(review.title, "Staged changes");
    assert_eq!(review.snapshot.head_kind, HeadKindDto::Index);
    assert_eq!((review.added, review.removed), (2, 0));
}

#[tokio::test]
async fn unstaged_changes_are_the_files_on_disk_against_the_index() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_index(&[("a.rs", "staged\n")]);
    h.repo.set_worktree(&[("a.rs", "worktree\n")]);

    let review = h
        .service
        .create(&h.root, ComparisonSpec::Unstaged { untracked: true }, None)
        .await
        .unwrap();

    assert_eq!(
        review.snapshot.base_commit, None,
        "the base is the index, not a commit"
    );
    let list = all_files(&h, &review).await;
    assert_eq!(file(&list, "a.rs").status, ChangeKindDto::Modified);
}

#[tokio::test]
async fn unstaged_changes_against_an_empty_index_read_as_uncommitted_ones() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("a.rs", "1\n2\n")]);

    let review = h
        .service
        .create(&h.root, ComparisonSpec::Unstaged { untracked: true }, None)
        .await
        .unwrap();

    // Read against HEAD, so the file is a modification, not a new file...
    assert_eq!(review.snapshot.base_commit.as_deref(), Some(c1.as_str()));
    let list = all_files(&h, &review).await;
    assert_eq!(file(&list, "a.rs").status, ChangeKindDto::Modified);
    // ...and the comparison stays as it was asked.
    assert_eq!(
        review.comparison,
        ComparisonSpecDto::Unstaged { untracked: true }
    );
    assert_eq!(review.title, "Unstaged changes");
}

#[tokio::test]
async fn a_branch_with_the_working_folder_on_top_compares_from_the_merge_base() {
    let h = Harness::new().await;
    let base = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    let tip = h
        .repo
        .add_commit(Some(&base), &[("a.rs", "1\n"), ("z.rs", "z\n")]);
    let feat = h.repo.add_commit(Some(&base), &[("a.rs", "1\n2\n")]);
    h.repo.set_branch("main", &tip);
    h.repo.set_branch("feat", &feat);
    h.repo.check_out("feat");
    h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);

    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Range {
                base: rev("main"),
                head: RangeHead::Worktree,
                three_dot: true,
            },
            None,
        )
        .await
        .unwrap();

    assert_eq!(review.title, "main…working tree");
    assert_eq!(review.snapshot.head_kind, HeadKindDto::Worktree);
    assert_eq!(review.snapshot.merge_base.as_deref(), Some(base.as_str()));
    assert_eq!(review.snapshot.head_commit.as_deref(), Some(feat.as_str()));
    assert_eq!((review.added, review.removed), (2, 0));
}

#[tokio::test]
async fn a_range_between_two_unrelated_histories_says_there_is_no_common_point() {
    let h = Harness::new().await;
    let one = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    let other = h.repo.add_commit(None, &[("b.rs", "2\n")]);
    h.repo.set_branch("main", &one);
    h.repo.set_branch("orphan", &other);

    let message = invalid_input(
        h.service
            .create(
                &h.root,
                ComparisonSpec::Range {
                    base: rev("main"),
                    head: RangeHead::Rev(rev("orphan")),
                    three_dot: true,
                },
                None,
            )
            .await,
    );

    assert!(message.contains("share no history"), "{message}");
}

#[tokio::test]
async fn a_change_request_is_refused_until_there_is_a_code_host() {
    let h = Harness::new().await;
    let comparison = spec(ComparisonSpecDto::ChangeRequest {
        host: "github.com".to_owned(),
        project: "owner/repo".to_owned(),
        number: 12,
    });

    let message = invalid_input(h.service.create(&h.root, comparison, None).await);

    assert_eq!(
        message,
        "Linking a pull or merge request needs a code host; add one in Settings → Studio & Review → Code hosts."
    );
}

#[tokio::test]
async fn a_folder_that_is_not_a_repository_is_refused_in_the_openers_words() {
    let h = Harness::new().await;
    let elsewhere = tempfile::tempdir().unwrap();

    let message = invalid_input(
        h.service
            .create(&elsewhere.path().to_string_lossy(), uncommitted(), None)
            .await,
    );
    assert_eq!(message, "This folder isn't inside a git repository.");

    let message = invalid_input(
        h.service
            .create("relative/folder", uncommitted(), None)
            .await,
    );
    assert_eq!(message, "Choose a folder by its full path.");

    let nowhere = elsewhere.path().join("nowhere");
    let gone = h
        .service
        .create(&nowhere.to_string_lossy(), uncommitted(), None)
        .await;
    assert!(matches!(gone, Err(AppError::NotFound(_))), "{gone:?}");
}

#[tokio::test]
async fn lockfiles_and_the_repositorys_own_globs_count_as_generated_and_an_explicit_no_wins() {
    let h = Harness::new().await;
    h.repo.set_worktree(&[
        ("Cargo.lock", "# lock\n"),
        ("package-lock.json", "{}\n"),
        ("docs/gen/api.md", "# api\n"),
        ("src/a.rs", "fn a() {}\n"),
    ]);
    h.repo.set_attributes(
        "package-lock.json",
        PathAttributes {
            generated: Some(false),
            diff: true,
            lfs: false,
        },
    );
    h.service
        .set_repository_settings(RepositorySettingsDto {
            root: h.root.clone(),
            default_base: None,
            generated_globs: vec!["docs/gen/**".to_owned()],
            last_preset_id: None,
        })
        .await
        .unwrap();

    // HEAD is unborn, so every file is new.
    let review = h
        .service
        .create(&h.root, uncommitted(), None)
        .await
        .unwrap();

    let list = all_files(&h, &review).await;
    assert_eq!(
        file(&list, "Cargo.lock").generated.as_deref(),
        Some("lockfile")
    );
    assert_eq!(file(&list, "package-lock.json").generated, None);
    assert_eq!(
        file(&list, "docs/gen/api.md").generated.as_deref(),
        Some("repository_glob")
    );
    assert_eq!(file(&list, "src/a.rs").generated, None);
    // A generated file is not read for stats while the round is built, and
    // that does not leave the totals unfinished.
    assert_eq!(file(&list, "Cargo.lock").added, None);
    assert_eq!(file(&list, "src/a.rs").added, Some(1));
    assert!(
        review.stats_complete,
        "every file that is not generated has its counts"
    );
}

#[tokio::test]
async fn a_branch_review_with_its_own_base_needs_no_default_branch() {
    let h = Harness::new().await;
    let base = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    let feat = h.repo.add_commit(Some(&base), &[("a.rs", "1\n2\n")]);
    h.repo.set_branch("develop", &base);
    h.repo.set_branch("feat", &feat);
    // No main, no master, no origin/HEAD.
    h.repo.set_default_branch(None);

    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Branch {
                head: rev("feat"),
                base: Some(rev("develop")),
            },
            None,
        )
        .await
        .unwrap();

    assert_eq!(review.title, "feat against develop");
    assert_eq!(review.files_changed, 1);
    let (id, _) = ids(&review);
    let read = h.service.get(&id).await.unwrap();
    assert!(
        !read.staleness.stale,
        "it still resolves, so it can be compared"
    );

    // With no base named there is nothing to default to, and it says so.
    let message = invalid_input(
        h.service
            .create(
                &h.root,
                ComparisonSpec::Branch {
                    head: rev("feat"),
                    base: None,
                },
                None,
            )
            .await,
    );
    assert!(message.contains("no main or master"), "{message}");
}

#[tokio::test]
async fn a_refresh_after_the_generated_globs_change_makes_a_round_that_shows_it() {
    let h = Harness::new().await;
    h.repo
        .set_worktree(&[("docs/gen/api.md", "# api\n"), ("src/a.rs", "x\n")]);
    let review = h
        .service
        .create(&h.root, uncommitted(), None)
        .await
        .unwrap();
    let (id, _) = ids(&review);
    assert_eq!(
        file(&all_files(&h, &review).await, "docs/gen/api.md").generated,
        None
    );
    assert_eq!(
        h.service.refresh(&id).await.unwrap().review.latest_sequence,
        1
    );

    h.service
        .set_repository_settings(RepositorySettingsDto {
            root: h.root.clone(),
            default_base: None,
            generated_globs: vec!["docs/gen/**".to_owned()],
            last_preset_id: None,
        })
        .await
        .unwrap();
    let outcome = h.service.refresh(&id).await.unwrap();

    assert_eq!(
        outcome.review.latest_sequence, 2,
        "same files, read differently"
    );
    let list = all_files(&h, &outcome.review).await;
    assert_eq!(
        file(&list, "docs/gen/api.md").generated.as_deref(),
        Some("repository_glob")
    );
}

#[tokio::test]
async fn a_refresh_after_gitattributes_say_a_file_is_not_text_makes_a_round_that_shows_it() {
    let h = Harness::new().await;
    h.repo.set_worktree(&[("data.txt", "hello\n")]);
    let review = h
        .service
        .create(&h.root, uncommitted(), None)
        .await
        .unwrap();
    let (id, _) = ids(&review);
    assert!(!file(&all_files(&h, &review).await, "data.txt").binary);

    h.repo.set_attributes(
        "data.txt",
        PathAttributes {
            generated: None,
            diff: false,
            lfs: false,
        },
    );
    let outcome = h.service.refresh(&id).await.unwrap();

    assert_eq!(outcome.review.latest_sequence, 2);
    assert!(file(&all_files(&h, &outcome.review).await, "data.txt").binary);
}

#[tokio::test]
async fn opening_a_generated_file_does_not_change_the_review_totals() {
    let h = Harness::new().await;
    let lock: String = (1..=400).map(|n| format!("lock{n}\n")).collect();
    h.repo
        .set_worktree(&[("Cargo.lock", lock.as_str()), ("src/a.rs", "fn a() {}\n")]);
    let review = h
        .service
        .create(&h.root, uncommitted(), None)
        .await
        .unwrap();
    let (id, snapshot) = ids(&review);
    let before = h.service.get(&id).await.unwrap();
    assert_eq!(
        (before.added, before.removed),
        (1, 0),
        "the lockfile is not in the totals"
    );
    assert!(before.stats_complete);
    assert_eq!(
        file(&all_files(&h, &review).await, "Cargo.lock").added,
        None
    );

    // Opening it teaches its own counts...
    h.service
        .file_diff(
            &id,
            &snapshot,
            &RepoPath::parse("Cargo.lock").unwrap(),
            DiffOptions::default(),
            false,
        )
        .await
        .unwrap();

    // ...which belong to its column, and leave the totals where they were.
    let after = h.service.get(&id).await.unwrap();
    assert_eq!((after.added, after.removed), (before.added, before.removed));
    assert!(after.stats_complete);
    let lockfile = all_files(&h, &after).await;
    assert_eq!(file(&lockfile, "Cargo.lock").added, Some(400));
    assert_eq!(file(&lockfile, "Cargo.lock").removed, Some(0));
}

#[tokio::test]
async fn a_file_that_is_binary_has_no_counts_and_does_not_leave_the_totals_unfinished() {
    let h = Harness::new().await;
    h.repo
        .set_worktree(&[("logo.bin", "PNG\0data"), ("a.rs", "x\n")]);

    let review = h
        .service
        .create(&h.root, uncommitted(), None)
        .await
        .unwrap();

    let list = all_files(&h, &review).await;
    let binary = file(&list, "logo.bin");
    assert!(binary.binary);
    assert_eq!(
        (binary.added, binary.removed, binary.whitespace_only),
        (None, None, None)
    );
    assert!(review.stats_complete);
}

#[tokio::test]
async fn stats_the_budget_could_not_afford_are_computed_when_the_file_is_first_diffed() {
    let h = Harness::with_stats_budget(Duration::ZERO).await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n2\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);

    let review = h
        .service
        .create(&h.root, uncommitted(), None)
        .await
        .unwrap();

    // Reported, not applied silently: the totals say they are not all in.
    assert!(!review.stats_complete);
    assert_eq!((review.added, review.removed), (0, 0));
    let list = all_files(&h, &review).await;
    assert_eq!(file(&list, "a.rs").added, None);

    let (review_id, snapshot_id) = ids(&review);
    h.service
        .file_diff(
            &review_id,
            &snapshot_id,
            &RepoPath::parse("a.rs").unwrap(),
            DiffOptions::default(),
            false,
        )
        .await
        .unwrap();

    let review = h.service.get(&review_id).await.unwrap();
    assert!(review.stats_complete);
    assert_eq!((review.added, review.removed), (1, 0));
    let list = all_files(&h, &review).await;
    assert_eq!(file(&list, "a.rs").added, Some(1));
    assert_eq!(file(&list, "a.rs").whitespace_only, Some(false));
}

#[tokio::test]
async fn a_round_asks_for_the_attributes_of_all_its_files_at_once() {
    let h = Harness::new().await;
    h.repo
        .set_worktree(&[("a.rs", "a\n"), ("b.rs", "b\n"), ("c.rs", "c\n")]);

    h.service
        .create(&h.root, uncommitted(), None)
        .await
        .unwrap();

    assert_eq!(h.repo.attribute_batches(), 1);
}

#[tokio::test]
async fn a_change_set_cut_by_a_bound_says_so() {
    let h = Harness::new().await;
    h.repo
        .set_worktree(&[("a.rs", "a\n"), ("b.rs", "b\n"), ("c.rs", "c\n")]);
    h.repo.truncate_changes_at(Some(2));

    let review = h
        .service
        .create(&h.root, uncommitted(), None)
        .await
        .unwrap();

    assert!(review.snapshot.truncated);
    let list = all_files(&h, &review).await;
    assert!(list.truncated);
    assert_eq!(list.total, 2);
}

#[tokio::test]
async fn reviews_list_newest_activity_first_and_by_repository() {
    let h = Harness::new().await;
    h.repo.set_worktree(&[("a.rs", "a\n")]);
    let first = h
        .service
        .create(&h.root, uncommitted(), Some("First".to_owned()))
        .await
        .unwrap();
    let second = h
        .service
        .create(&h.root, ComparisonSpec::Staged, Some("Second".to_owned()))
        .await
        .unwrap();

    let all = h.service.list(None).await.unwrap();
    assert_eq!(
        all.iter()
            .map(|review| review.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Second", "First"]
    );
    assert_eq!(all[0].id, second.id);
    assert_eq!(all[0].root.as_deref(), Some(h.root.as_str()));

    let (first_id, _) = ids(&first);
    h.service.rename(&first_id, "  Renamed  ").await.unwrap();
    let all = h.service.list(Some(h.root.as_str())).await.unwrap();
    assert_eq!(
        all[0].title, "Renamed",
        "renaming is activity, and is trimmed"
    );
    assert!(h
        .service
        .list(Some("/another/repo"))
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn titles_and_states_are_kept_in_bounds() {
    let h = Harness::new().await;
    h.repo.set_worktree(&[("a.rs", "a\n")]);
    let review = h
        .service
        .create(&h.root, uncommitted(), None)
        .await
        .unwrap();
    let (id, _) = ids(&review);

    assert!(matches!(
        h.service.rename(&id, "   ").await,
        Err(AppError::InvalidInput(_))
    ));
    let long_title = "x".repeat(260);
    h.service.rename(&id, &long_title).await.unwrap();
    assert_eq!(h.service.get(&id).await.unwrap().title, long_title);

    h.service.set_state(&id, ReviewState::Done).await.unwrap();
    assert_eq!(
        h.service.get(&id).await.unwrap().state,
        ReviewStateDto::Done
    );
    h.service.set_state(&id, ReviewState::Open).await.unwrap();
    assert_eq!(
        h.service.get(&id).await.unwrap().state,
        ReviewStateDto::Open
    );

    // A title typed blank at creation is no title.
    let blank = h
        .service
        .create(&h.root, uncommitted(), Some("  ".to_owned()))
        .await
        .unwrap();
    assert_eq!(blank.title, "Uncommitted changes");
}

#[tokio::test]
async fn a_review_that_does_not_exist_is_not_found() {
    let h = Harness::new().await;
    let id = ReviewId::parse("nope").unwrap();

    assert!(matches!(
        h.service.get(&id).await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        h.service.refresh(&id).await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        h.service.rename(&id, "x").await,
        Err(AppError::NotFound(_))
    ));
}

#[tokio::test]
async fn opening_a_repository_reports_its_head_and_default_branch() {
    let h = Harness::new().await;
    let tip = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    h.repo.set_branch("main", &tip);

    let repository = h.service.open_repository(&h.root).await.unwrap();

    assert_eq!(repository.root, h.root);
    assert_eq!(repository.default_branch.as_deref(), Some("main"));
    assert_eq!(repository.detected_default_branch.as_deref(), Some("main"));
    assert_eq!(
        serde_json::to_value(&repository.head).unwrap(),
        serde_json::json!({ "kind": "branch", "name": "main", "commit": tip.as_str() })
    );

    h.service
        .set_repository_settings(RepositorySettingsDto {
            root: h.root.clone(),
            default_base: Some("main".to_owned()),
            generated_globs: vec![],
            last_preset_id: None,
        })
        .await
        .unwrap();
    h.repo.set_default_branch(None);
    let repository = h.service.open_repository(&h.root).await.unwrap();
    assert_eq!(repository.detected_default_branch, None);
    assert_eq!(
        repository.default_branch.as_deref(),
        Some("main"),
        "the setting wins"
    );
}

#[tokio::test]
async fn refs_and_commits_are_listed_for_the_pickers() {
    let h = Harness::new().await;
    let base = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    let feat = h.repo.add_commit(Some(&base), &[("a.rs", "1\n2\n")]);
    h.repo.set_branch("main", &base);
    h.repo.set_branch("feat/x", &feat);

    let refs = h.service.list_refs(&h.root, None, None).await.unwrap();
    let feature = refs.iter().find(|r| r.short == "feat/x").unwrap();
    assert_eq!(feature.ahead_of_default, Some(1));
    assert_eq!(feature.behind_default, Some(0));

    let only = h
        .service
        .list_refs(&h.root, Some(" FEAT ".to_owned()), Some(10))
        .await
        .unwrap();
    assert_eq!(only.len(), 1);

    let commits = h
        .service
        .list_commits(&h.root, rev("feat/x"), Some(rev("main")), None, None)
        .await
        .unwrap();
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].id, feat.as_str());
    assert_eq!(commits[0].parents, vec![base.as_str().to_owned()]);
    let unknown = h
        .service
        .list_commits(&h.root, rev("nope"), None, None, None)
        .await;
    assert!(unknown.is_err());
}

#[tokio::test]
async fn a_repository_is_opened_once_and_kept_until_the_person_opens_it_again() {
    let h = Harness::new().await;
    h.repo.set_worktree(&[("a.rs", "a\n")]);

    let review = h
        .service
        .create(&h.root, uncommitted(), None)
        .await
        .unwrap();
    let (id, _) = ids(&review);
    h.service.get(&id).await.unwrap();
    h.service.refresh(&id).await.unwrap();
    h.service.list_refs(&h.root, None, None).await.unwrap();
    assert_eq!(
        h.opener.opens(),
        1,
        "every command after the first used the open repository"
    );

    // Opening it on purpose looks at the folder afresh.
    h.service.open_repository(&h.root).await.unwrap();
    assert_eq!(h.opener.opens(), 2);
    h.service.get(&id).await.unwrap();
    assert_eq!(h.opener.opens(), 2, "and what it opened is kept");
}

#[tokio::test]
async fn a_change_that_is_only_whitespace_is_flagged_even_when_the_columns_show_no_change() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(
        None,
        &[("a.rs", "let a = 1;  \nlet b = 2;\n"), ("b.rs", "x\n")],
    );
    h.repo.set_branch("main", &c1);
    // Trailing spaces gone from a.rs, which the default options ignore; b.rs
    // really changes.
    h.repo
        .set_worktree(&[("a.rs", "let a = 1;\nlet b = 2;\n"), ("b.rs", "y\n")]);

    let review = h
        .service
        .create(&h.root, uncommitted(), None)
        .await
        .unwrap();

    let list = all_files(&h, &review).await;
    let spaces = file(&list, "a.rs");
    assert_eq!((spaces.added, spaces.removed), (Some(0), Some(0)));
    assert_eq!(spaces.whitespace_only, Some(true));
    assert_eq!(file(&list, "b.rs").whitespace_only, Some(false));
    let (id, snapshot) = ids(&review);
    let hidden = h
        .service
        .files(
            &id,
            &snapshot,
            &Filter {
                hide_whitespace_only: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(hidden.files.len(), 1);
    assert_eq!(hidden.files[0].path, "b.rs");
}
