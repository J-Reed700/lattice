//! Opening a repository and asking it about HEAD, refs, revisions, history,
//! remotes, blame and its fingerprint.
#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]
#![allow(clippy::panic)]
#![allow(clippy::indexing_slicing)]
#![allow(clippy::string_slice)]

mod common;

use common::{commit_id, path, Repo};
use lattice_core::application::ports::git_repository::{
    BlobSource, CommitRange, FingerprintOptions, GitOpenerPort, ReadLimits, RefFilter, RefKind,
    WorktreeFingerprint,
};
use lattice_core::domain::git_review::{
    FileMode, HeadState, LineSpan, ObjectFormat, RefName, RevSpec,
};
use lattice_core::shared::error::AppError;
use lattice_git::GixOpener;

fn spec(text: &str) -> RevSpec {
    RevSpec::parse(text).unwrap()
}

fn all_refs(compare_with: Option<&str>) -> RefFilter {
    RefFilter {
        kinds: vec![RefKind::Local, RefKind::Remote, RefKind::Tag],
        query: None,
        compare_with: compare_with.map(commit_id),
    }
}

#[test]
fn a_folder_outside_any_repository_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let error = GixOpener::isolated().open(dir.path()).unwrap_err();
    assert!(
        matches!(&error, AppError::InvalidInput(message) if message == "This folder isn't inside a git repository."),
        "{error:?}"
    );
}

#[test]
fn a_folder_that_does_not_exist_says_so() {
    let error = GixOpener::isolated()
        .open(std::path::Path::new("/definitely/not/a/real/folder"))
        .unwrap_err();
    assert!(matches!(error, AppError::NotFound(_)), "{error:?}");
}

#[test]
fn a_bare_repository_is_refused() {
    if !common::git_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let home = common::hermetic();
    let status = std::process::Command::new("git")
        .args(["init", "-q", "--bare"])
        .current_dir(dir.path())
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(status.success());
    let error = GixOpener::isolated().open(dir.path()).unwrap_err();
    assert!(
        matches!(&error, AppError::InvalidInput(message) if message == "Bare repositories can't be reviewed yet."),
        "{error:?}"
    );
}

#[test]
fn any_folder_inside_the_worktree_finds_its_root() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a/b/c.txt", "x\n");
    repo.commit_all("one");
    let port = GixOpener::isolated()
        .open(&repo.path().join("a/b"))
        .unwrap();
    assert_eq!(port.root(), repo.canonical());
    assert_eq!(port.object_format(), ObjectFormat::Sha1);
}

#[test]
fn the_git_directory_is_the_one_git_resolves_and_a_linked_worktree_shares_the_common_one() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.commit_all("one");
    let port = repo.open();
    let dot_git = repo.canonical().join(".git");
    assert_eq!(port.git_dir(), dot_git);
    assert_eq!(port.common_dir(), dot_git);

    let elsewhere = tempfile::tempdir().unwrap();
    let linked = elsewhere.path().join("w");
    repo.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "other",
        linked.to_str().unwrap(),
    ]);
    let port = GixOpener::isolated().open(&linked).unwrap();
    assert_eq!(port.git_dir(), dot_git.join("worktrees").join("w"));
    assert_eq!(port.common_dir(), dot_git);
}

#[test]
fn head_is_unborn_on_a_branch_and_detached() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    let port = repo.open();
    assert_eq!(
        port.head().unwrap(),
        HeadState::Unborn {
            name: RefName::parse("refs/heads/main").unwrap()
        }
    );
    repo.write("a.txt", "a\n");
    let first = repo.commit_all("one");
    let port = repo.open();
    assert_eq!(
        port.head().unwrap(),
        HeadState::Branch {
            name: RefName::parse("refs/heads/main").unwrap(),
            commit: commit_id(&first)
        }
    );
    repo.git(&["checkout", "-q", "--detach"]);
    let port = repo.open();
    assert_eq!(
        port.head().unwrap(),
        HeadState::Detached {
            commit: commit_id(&first)
        }
    );
}

#[test]
fn a_sha256_repository_is_read_with_its_own_ids() {
    let Some(repo) = Repo::init(true) else { return };
    repo.write("a.txt", "a\n");
    let first = repo.commit_all("one");
    assert_eq!(first.len(), 64);
    let port = repo.open();
    assert_eq!(port.object_format(), ObjectFormat::Sha256);
    let HeadState::Branch { commit, .. } = port.head().unwrap() else {
        panic!("expected a branch");
    };
    assert_eq!(commit.as_str(), first);
    assert_eq!(port.resolve(&spec("HEAD")).unwrap().as_str(), first);
}

#[test]
fn the_default_branch_is_origin_head_then_main_then_master() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    let first = repo.commit_all("one");
    assert_eq!(
        repo.open().default_branch().unwrap(),
        Some(RefName::parse("refs/heads/main").unwrap())
    );
    repo.git(&["branch", "-m", "master"]);
    assert_eq!(
        repo.open().default_branch().unwrap(),
        Some(RefName::parse("refs/heads/master").unwrap())
    );
    repo.git(&["branch", "-m", "dev"]);
    assert_eq!(repo.open().default_branch().unwrap(), None);
    // origin/HEAD names a branch that exists only as a remote-tracking ref.
    repo.git(&["update-ref", "refs/remotes/origin/trunk", &first]);
    repo.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/trunk",
    ]);
    assert_eq!(
        repo.open().default_branch().unwrap(),
        Some(RefName::parse("refs/remotes/origin/trunk").unwrap())
    );
    // And as a local branch too: the remote-tracking ref wins, because the
    // local branch of that name may be months behind it.
    repo.git(&["branch", "trunk", &first]);
    assert_eq!(
        repo.open().default_branch().unwrap(),
        Some(RefName::parse("refs/remotes/origin/trunk").unwrap())
    );
    // With no remote-tracking ref of that name, the local branch stands.
    repo.git(&["update-ref", "-d", "refs/remotes/origin/trunk"]);
    assert_eq!(
        repo.open().default_branch().unwrap(),
        Some(RefName::parse("refs/heads/trunk").unwrap())
    );
}

#[test]
fn refs_list_branches_remote_branches_and_tags_with_ahead_and_behind() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    let first = repo.commit_all("first");
    repo.write("a.txt", "a\nb\n");
    let second = repo.commit_all("second");
    repo.git(&["tag", "v1", &first]);
    repo.git(&["tag", "-a", "v2", "-m", "release two", &second]);
    repo.git(&["checkout", "-q", "-b", "feature", &first]);
    repo.write("f.txt", "f\n");
    let feature = repo.commit_all("on the feature");
    repo.git(&["checkout", "-q", "main"]);
    repo.git(&["update-ref", "refs/remotes/origin/main", &second]);
    repo.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);

    let refs = repo.open().refs(&all_refs(Some(&second)), 100).unwrap();
    let by_name = |name: &str| {
        refs.iter()
            .find(|summary| summary.name.as_str() == name)
            .unwrap_or_else(|| panic!("{name} is not listed in {refs:?}"))
    };
    let main = by_name("refs/heads/main");
    assert_eq!(
        (main.kind, main.ahead, main.behind),
        (RefKind::Local, Some(0), Some(0))
    );
    assert_eq!(main.subject, "second");
    let feature_ref = by_name("refs/heads/feature");
    assert_eq!(feature_ref.commit.as_str(), feature);
    assert_eq!((feature_ref.ahead, feature_ref.behind), (Some(1), Some(1)));
    let remote = by_name("refs/remotes/origin/main");
    assert_eq!(
        (remote.kind, remote.ahead, remote.behind),
        (RefKind::Remote, Some(0), Some(0))
    );
    let lightweight = by_name("refs/tags/v1");
    assert_eq!(
        (lightweight.kind, lightweight.commit.as_str()),
        (RefKind::Tag, first.as_str())
    );
    assert_eq!((lightweight.ahead, lightweight.behind), (Some(0), Some(1)));
    // An annotated tag is listed at the commit it tags.
    assert_eq!(by_name("refs/tags/v2").commit.as_str(), second);
    assert!(
        refs.iter()
            .all(|summary| summary.name.as_str() != "refs/remotes/origin/HEAD"),
        "the symbolic origin/HEAD isn't a branch of its own"
    );
    // Newest commit first.
    assert_eq!(refs[0].name.as_str(), "refs/heads/feature");
}

#[test]
fn refs_filter_by_kind_by_substring_and_by_limit() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    let first = repo.commit_all("first");
    repo.git(&["branch", "Feature-One", &first]);
    repo.git(&["branch", "other", &first]);
    repo.git(&["tag", "v1", &first]);
    let port = repo.open();
    let only_tags = RefFilter {
        kinds: vec![RefKind::Tag],
        query: None,
        compare_with: None,
    };
    let tags = port.refs(&only_tags, 10).unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!((tags[0].ahead, tags[0].behind), (None, None));
    let query = RefFilter {
        kinds: vec![RefKind::Local],
        query: Some("FEATURE".to_string()),
        compare_with: None,
    };
    let matched = port.refs(&query, 10).unwrap();
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].name.as_str(), "refs/heads/Feature-One");
    assert_eq!(port.refs(&all_refs(None), 2).unwrap().len(), 2);
}

#[test]
fn revisions_resolve_by_name_navigation_short_id_and_tag() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    let first = repo.commit_all("first");
    repo.write("a.txt", "a\nb\n");
    let second = repo.commit_all("second");
    repo.git(&["tag", "light", &first]);
    repo.git(&["tag", "-a", "heavy", "-m", "tagged", &first]);
    let port = repo.open();
    for (text, expected) in [
        ("HEAD", &second),
        ("main", &second),
        ("refs/heads/main", &second),
        ("HEAD~1", &first),
        ("HEAD^", &first),
        ("light", &first),
        ("heavy", &first),
        (&second[..10], &second),
        (second.as_str(), &second),
    ] {
        assert_eq!(
            port.resolve(&spec(text)).unwrap().as_str(),
            expected,
            "{text}"
        );
    }
}

#[test]
fn a_revision_that_does_not_exist_is_named_in_the_error() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.commit_all("first");
    let error = repo.open().resolve(&spec("no-such-branch")).unwrap_err();
    assert!(
        matches!(&error, AppError::NotFound(message) if message == "No revision named no-such-branch."),
        "{error:?}"
    );
    // A revision that names a file, not a commit, is not a commit either.
    assert!(repo.open().resolve(&spec("HEAD:a.txt")).is_err());
}

#[test]
fn the_merge_base_is_where_two_branches_meet() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    let first = repo.commit_all("first");
    repo.write("a.txt", "a\nmain\n");
    let main_tip = repo.commit_all("main moves on");
    repo.git(&["checkout", "-q", "-b", "topic", &first]);
    repo.write("t.txt", "t\n");
    let topic_tip = repo.commit_all("topic");
    let port = repo.open();
    assert_eq!(
        port.merge_base(&commit_id(&main_tip), &commit_id(&topic_tip))
            .unwrap(),
        Some(commit_id(&first))
    );
    repo.git(&["checkout", "-q", "--orphan", "unrelated"]);
    repo.write("u.txt", "u\n");
    let unrelated = repo.commit_all("unrelated");
    assert_eq!(
        repo.open()
            .merge_base(&commit_id(&main_tip), &commit_id(&unrelated))
            .unwrap(),
        None
    );
}

struct History {
    repo: Repo,
    commits: Vec<String>,
}

fn history() -> Option<History> {
    let repo = Repo::init(false)?;
    let mut commits = Vec::new();
    repo.write("a.txt", "one\n");
    commits.push(repo.commit_all("add a"));
    repo.write("b.txt", "b\n");
    commits.push(repo.commit_all("add b"));
    repo.write("a.txt", "one\ntwo\n");
    commits.push(repo.commit_all("edit a"));
    repo.write("c.txt", "c\n");
    commits.push(repo.commit_all("add c"));
    Some(History { repo, commits })
}

fn subjects(
    commits: &[lattice_core::application::ports::git_repository::CommitSummary],
) -> Vec<&str> {
    commits
        .iter()
        .map(|commit| commit.subject.as_str())
        .collect()
}

#[test]
fn commits_are_newest_first_and_stop_at_what_is_excluded() {
    let Some(History { repo, commits }) = history() else {
        return;
    };
    let port = repo.open();
    let range = CommitRange {
        head: commit_id(&commits[3]),
        exclude: vec![],
    };
    let all = port.commits(&range, None, 100).unwrap();
    assert_eq!(subjects(&all), vec!["add c", "edit a", "add b", "add a"]);
    assert_eq!(all[1].parents, vec![commit_id(&commits[1])]);
    assert_eq!(all[3].parents, vec![]);
    assert_eq!(all[0].author.name, "Ada Author");
    assert_eq!(all[0].author.email, "ada@example.com");
    let limited = port.commits(&range, None, 2).unwrap();
    assert_eq!(subjects(&limited), vec!["add c", "edit a"]);
    let since = CommitRange {
        head: commit_id(&commits[3]),
        exclude: vec![commit_id(&commits[1])],
    };
    assert_eq!(
        subjects(&port.commits(&since, None, 100).unwrap()),
        vec!["add c", "edit a"]
    );
}

#[test]
fn commits_can_be_limited_to_those_that_touch_a_path() {
    let Some(History { repo, commits }) = history() else {
        return;
    };
    let port = repo.open();
    let range = CommitRange {
        head: commit_id(&commits[3]),
        exclude: vec![],
    };
    let touching_a = port.commits(&range, Some(&path("a.txt")), 100).unwrap();
    assert_eq!(subjects(&touching_a), vec!["edit a", "add a"]);
    let touching_c = port.commits(&range, Some(&path("c.txt")), 100).unwrap();
    assert_eq!(subjects(&touching_c), vec!["add c"]);
    assert!(port
        .commits(&range, Some(&path("nothing.txt")), 100)
        .unwrap()
        .is_empty());
}

#[test]
fn a_commit_has_its_message_committer_and_tree() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", "the subject", "-m", "the body"]);
    let sha = repo.head();
    let detail = repo.open().commit(&commit_id(&sha)).unwrap();
    assert_eq!(detail.summary.subject, "the subject");
    assert_eq!(detail.message, "the subject\n\nthe body\n");
    assert_eq!(detail.committer.name, "Cy Committer");
    assert_eq!(detail.summary.author.name, "Ada Author");
    assert_eq!(detail.summary.author.at % 1000, 0);
    assert!(detail.summary.author.at > 0);
    assert_eq!(
        detail.tree.as_str(),
        repo.git(&["rev-parse", "HEAD^{tree}"])
    );
    let missing = repo.open().commit(&commit_id(&"ab".repeat(20)));
    assert!(matches!(missing, Err(AppError::NotFound(_))), "{missing:?}");
}

#[test]
fn remotes_are_listed_by_name_with_their_fetch_urls() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.git(&[
        "remote",
        "add",
        "upstream",
        "git@github.com:acme/widgets.git",
    ]);
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/me/widgets.git",
    ]);
    repo.git(&[
        "remote",
        "set-url",
        "--push",
        "origin",
        "https://example.com/push.git",
    ]);
    let remotes = repo.open().remotes().unwrap();
    let listed: Vec<(&str, &str)> = remotes
        .iter()
        .map(|remote| (remote.name.as_str(), remote.fetch_url.as_str()))
        .collect();
    assert_eq!(
        listed,
        vec![
            ("origin", "https://github.com/me/widgets.git"),
            ("upstream", "git@github.com:acme/widgets.git")
        ]
    );
}

fn fingerprint(repo: &Repo) -> lattice_core::application::ports::git_repository::RepoFingerprint {
    repo.open()
        .fingerprint(&FingerprintOptions {
            index: true,
            worktree: Some(WorktreeFingerprint { untracked: true }),
        })
        .unwrap()
}

#[test]
fn a_fingerprint_holds_still_until_something_changes() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    assert_eq!(fingerprint(&repo).head, None);
    repo.write("a.txt", "a\n");
    repo.commit_all("one");
    let quiet = fingerprint(&repo);
    assert_eq!(fingerprint(&repo), quiet);
    assert!(quiet.head.is_some() && quiet.index.is_some() && quiet.worktree.is_some());

    repo.git(&["branch", "other"]);
    let after_branch = fingerprint(&repo);
    assert_eq!(after_branch.head, quiet.head);
    assert_ne!(after_branch.refs, quiet.refs);
    assert_eq!(after_branch.worktree, quiet.worktree);

    repo.git(&["checkout", "-q", "other"]);
    assert_ne!(
        fingerprint(&repo).refs,
        after_branch.refs,
        "HEAD moved to another branch"
    );
}

#[test]
fn a_fingerprint_moves_with_commits_the_index_and_the_worktree() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.commit_all("one");
    let start = fingerprint(&repo);

    repo.write("a.txt", "a changed\n");
    let edited = fingerprint(&repo);
    assert_ne!(edited.worktree, start.worktree);
    assert_eq!(edited.refs, start.refs);
    assert_eq!(edited.head, start.head);

    repo.git(&["add", "a.txt"]);
    let staged = fingerprint(&repo);
    assert_ne!(staged.index, edited.index);
    assert_eq!(staged.head, start.head);

    repo.git(&["commit", "-q", "-m", "two"]);
    let committed = fingerprint(&repo);
    assert_ne!(committed.head, start.head);
    assert_ne!(committed.refs, start.refs);
}

#[test]
fn untracked_files_count_toward_the_fingerprint_only_when_asked() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.commit_all("one");
    let with = |untracked| {
        repo.open()
            .fingerprint(&FingerprintOptions {
                index: false,
                worktree: Some(WorktreeFingerprint { untracked }),
            })
            .unwrap()
    };
    let (counted, ignored) = (with(true), with(false));
    repo.write("new.txt", "n\n");
    assert_ne!(with(true).worktree, counted.worktree);
    assert_eq!(with(false).worktree, ignored.worktree);
    // Nothing asked for, nothing computed.
    let bare = repo
        .open()
        .fingerprint(&FingerprintOptions {
            index: false,
            worktree: None,
        })
        .unwrap();
    assert_eq!((bare.index, bare.worktree), (None, None));
}

#[test]
fn blame_names_the_commit_that_last_changed_each_line() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "one\ntwo\nthree\n");
    let first = repo.commit_all("add a");
    repo.write("a.txt", "one\nTWO\nthree\n");
    let second = repo.commit_all("shout two");
    let spans = repo
        .open()
        .blame(
            &commit_id(&second),
            &path("a.txt"),
            LineSpan::lines(1, 3).unwrap(),
        )
        .unwrap();
    let described: Vec<(u32, u32, &str, &str)> = spans
        .iter()
        .map(|span| {
            (
                span.lines.start(),
                span.lines.count(),
                span.commit.as_str(),
                span.subject.as_str(),
            )
        })
        .collect();
    assert_eq!(
        described,
        vec![
            (1, 1, first.as_str(), "add a"),
            (2, 1, second.as_str(), "shout two"),
            (3, 1, first.as_str(), "add a"),
        ]
    );
    assert_eq!(spans[1].author.name, "Ada Author");
    assert_eq!(spans[0].original_path, None);
}

#[test]
fn blame_follows_a_renamed_file_and_says_where_the_lines_came_from() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("old.txt", "one\ntwo\nthree\nfour\nfive\n");
    let first = repo.commit_all("add old");
    repo.git(&["mv", "old.txt", "new.txt"]);
    let renamed = repo.commit_all("rename");
    let spans = repo
        .open()
        .blame(
            &commit_id(&renamed),
            &path("new.txt"),
            LineSpan::lines(1, 5).unwrap(),
        )
        .unwrap();
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].commit.as_str(), first);
    assert_eq!(spans[0].original_path, Some(path("old.txt")));
}

#[test]
fn blame_covers_full_spans_past_two_thousand_lines_and_an_empty_span_has_none() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    let text: String = (1..=2_500).map(|n| format!("line {n}\n")).collect();
    repo.write("big.txt", text);
    let head = repo.commit_all("big");
    let port = repo.open();
    let spans = port
        .blame(
            &commit_id(&head),
            &path("big.txt"),
            LineSpan::lines(1, 2_500).unwrap(),
        )
        .unwrap();
    let covered: u32 = spans.iter().map(|span| span.lines.count()).sum();
    assert_eq!(covered, 2_500);
    assert_eq!(spans[0].lines.start(), 1);
    assert_eq!(spans.last().unwrap().lines.last(), Some(2_500));
    assert!(port
        .blame(
            &commit_id(&head),
            &path("big.txt"),
            LineSpan::new(5, 0).unwrap()
        )
        .unwrap()
        .is_empty());
    let missing = port.blame(
        &commit_id(&head),
        &path("nope.txt"),
        LineSpan::lines(1, 2).unwrap(),
    );
    assert!(matches!(missing, Err(AppError::NotFound(_))), "{missing:?}");
}

#[test]
fn a_file_is_found_by_its_path_without_walking_the_tree() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("top.txt", "top\n");
    repo.write("dir/sub/deep.txt", "deep\n");
    repo.write("dir/run.sh", "echo\n");
    repo.git(&["add", "-A"]);
    repo.git(&["update-index", "--chmod=+x", "dir/run.sh"]);
    repo.git(&["commit", "-q", "-m", "one"]);
    let head = commit_id(&repo.head());
    let port = repo.open();

    let deep = port
        .entry_at(&head, &path("dir/sub/deep.txt"))
        .unwrap()
        .unwrap();
    assert_eq!(
        deep.id.as_str(),
        repo.git(&["rev-parse", "HEAD:dir/sub/deep.txt"])
    );
    assert_eq!(deep.mode, FileMode::Regular);
    assert_eq!(deep.size, None, "the size isn't read unless it comes free");
    let top = port.entry_at(&head, &path("top.txt")).unwrap().unwrap();
    assert_eq!(top.id.as_str(), repo.git(&["rev-parse", "HEAD:top.txt"]));
    let script = port.entry_at(&head, &path("dir/run.sh")).unwrap().unwrap();
    assert_eq!(script.mode, FileMode::Executable);
    // The id reads back with `BlobSource::Blob`.
    let text = port
        .read(&BlobSource::Blob(deep.id), &ReadLimits::DEFAULT)
        .unwrap();
    assert_eq!(text.text.as_deref(), Some("deep\n"));
}

#[test]
fn a_path_that_is_not_a_file_in_the_commit_has_no_entry() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("dir/a.txt", "a\n");
    repo.commit_all("one");
    let vendored = "3".repeat(40);
    repo.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("160000,{vendored},vendor/lib"),
    ]);
    repo.git(&["commit", "-q", "-m", "add a submodule"]);
    let head = commit_id(&repo.head());
    let port = repo.open();
    for missing in [
        "nope.txt",
        "dir/nope.txt",
        "nope/deeper.txt",
        "dir/a.txt/inside",
    ] {
        assert!(
            port.entry_at(&head, &path(missing)).unwrap().is_none(),
            "{missing}"
        );
    }
    assert!(
        port.entry_at(&head, &path("dir")).unwrap().is_none(),
        "a directory has no blob to read"
    );
    assert!(
        port.entry_at(&head, &path("vendor/lib")).unwrap().is_none(),
        "a submodule's commit is not a file"
    );
    let unknown = port.entry_at(&commit_id(&"ab".repeat(20)), &path("dir/a.txt"));
    assert!(matches!(unknown, Err(AppError::NotFound(_))), "{unknown:?}");
}

#[cfg(unix)]
#[test]
fn a_symlink_is_an_entry_with_the_symlink_mode() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.symlink("link", "a.txt");
    repo.commit_all("one");
    let entry = repo
        .open()
        .entry_at(&commit_id(&repo.head()), &path("link"))
        .unwrap()
        .unwrap();
    assert_eq!(entry.mode, FileMode::Symlink);
    assert_eq!(entry.id.as_str(), repo.git(&["rev-parse", "HEAD:link"]));
}

#[test]
fn the_index_is_empty_until_something_is_staged() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    assert!(
        repo.open().index_is_empty().unwrap(),
        "a fresh repository has no index file"
    );
    repo.write("a.txt", "a\n");
    assert!(
        repo.open().index_is_empty().unwrap(),
        "nothing is staged yet"
    );
    repo.git(&["add", "a.txt"]);
    assert!(!repo.open().index_is_empty().unwrap());
    repo.commit_all("one");
    assert!(!repo.open().index_is_empty().unwrap());
    // An index file with no entries is as empty as no file.
    repo.git(&["rm", "-q", "--cached", "a.txt"]);
    assert!(repo.path().join(".git/index").exists());
    assert!(repo.open().index_is_empty().unwrap());
}
