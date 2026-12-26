//! Repositories as people really have them: sparse, with links that point
//! out of the folder, files git can't or shouldn't read, merges, submodules,
//! and one opened repository that stays open while its files change.
#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]
#![allow(clippy::panic)]
#![allow(clippy::indexing_slicing)]

mod common;

use common::{commit, commit_id, find, options, path, skip, summary, Repo};
use lattice_core::application::ports::git_repository::{
    BlobSource, ChangeSet, CommitRange, FingerprintOptions, GitOpenerPort, ReadLimits, TreeSource,
    WorktreeFingerprint,
};
use lattice_core::domain::git_review::{ChangeStatus, RefName, RevSpec};
use lattice_core::shared::error::AppError;
use lattice_git::GixOpener;

fn worktree() -> TreeSource {
    TreeSource::Worktree { untracked: true }
}

fn named(set: &ChangeSet) -> Vec<(String, ChangeStatus)> {
    summary(set)
}

/// A repository with `keep/`, `other/` and `other/deep/` folders, switched to
/// a cone-mode sparse checkout with a sparse index that keeps only `keep`.
/// `None` where this `git` can't do that.
fn sparse() -> Option<(Repo, String)> {
    let repo = Repo::init(false)?;
    repo.write("keep/a.txt", "keep a\n");
    repo.write("other/b.txt", "other b\n");
    repo.write("other/deep/c.txt", "other c\n");
    repo.write("top.txt", "top\n");
    let head = repo.commit_all("one");
    let init = repo.run(&["sparse-checkout", "init", "--cone", "--sparse-index"]);
    let set = repo.run(&["sparse-checkout", "set", "keep"]);
    if !init.status.success() || !set.status.success() {
        skip("this `git` has no sparse index");
        return None;
    }
    let collapsed = repo.git(&["ls-files", "--sparse"]);
    if !collapsed.lines().any(|line| line == "other/") {
        skip("this `git` didn't collapse the folder in the index");
        return None;
    }
    Some((repo, head))
}

#[test]
fn a_sparse_index_lists_and_reads_the_files_under_its_collapsed_folders() {
    let Some((repo, head)) = sparse() else {
        return;
    };
    let port = repo.open();
    for (from, to) in [
        (commit(&head), TreeSource::Index),
        (commit(&head), worktree()),
        (TreeSource::Index, worktree()),
    ] {
        let set = port.changes(&from, &to, &options()).unwrap();
        assert!(
            set.files.is_empty(),
            "{from:?} to {to:?} lists {:?}",
            named(&set)
        );
    }

    // The one open repository sees a change made inside the cone, and only it.
    repo.write("keep/a.txt", "keep a, edited\n");
    let set = port
        .changes(&commit(&head), &worktree(), &options())
        .unwrap();
    assert_eq!(
        named(&set),
        vec![("keep/a.txt".to_string(), ChangeStatus::Modified)]
    );

    // Staged files under a collapsed folder can be read.
    let text = port
        .read(
            &BlobSource::IndexEntry(path("other/deep/c.txt")),
            &ReadLimits::DEFAULT,
        )
        .unwrap();
    assert_eq!(text.text.as_deref(), Some("other c\n"));
    assert_eq!(
        text.id.as_str(),
        repo.git(&["rev-parse", "HEAD:other/deep/c.txt"])
    );
}

/// A file past the hashing cap is listed with its size and a name made from
/// its path, size and time, never read in full; reading it gives the same id.
#[test]
fn a_file_too_big_to_hash_is_listed_by_size_and_read_under_the_same_id() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.commit_all("one");
    let huge = repo.path().join("huge.bin");
    let size = 128 * 1024 * 1024u64;
    std::fs::File::create(&huge).unwrap().set_len(size).unwrap();
    let port = repo.open();

    let set = port
        .changes(&TreeSource::Index, &worktree(), &options())
        .unwrap();
    let added = find(&set, "huge.bin");
    assert_eq!(added.status, ChangeStatus::Added);
    let new = added.new.as_ref().unwrap();
    assert_eq!(new.size, Some(size));
    // No object has this id.
    assert!(!repo
        .run(&["cat-file", "-e", new.id.as_str()])
        .status
        .success());

    // The same file has the same id the next time, and the read says so.
    let again = port
        .changes(&TreeSource::Index, &worktree(), &options())
        .unwrap();
    assert_eq!(find(&again, "huge.bin").new.as_ref().unwrap().id, new.id);
    let read = port
        .read(
            &BlobSource::WorktreeFile(path("huge.bin")),
            &ReadLimits::DEFAULT,
        )
        .unwrap();
    // Not read: its first bytes are NULs, so it counts as binary.
    assert!(read.binary || read.too_large);
    assert_eq!((read.size, &read.id), (size, &new.id));

    // Written again, it is another version.
    std::fs::File::options()
        .write(true)
        .open(&huge)
        .unwrap()
        .set_len(size + 1)
        .unwrap();
    let grown = port
        .changes(&TreeSource::Index, &worktree(), &options())
        .unwrap();
    assert_ne!(find(&grown, "huge.bin").new.as_ref().unwrap().id, new.id);
}

#[test]
fn a_worktree_file_is_read_under_the_id_the_change_set_gave_it() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.commit_all("one");
    repo.write("a.txt", "a, edited\n");
    repo.write("new.txt", "new\n");
    let port = repo.open();
    let set = port
        .changes(&commit(&repo.head()), &worktree(), &options())
        .unwrap();
    for name in ["a.txt", "new.txt"] {
        let listed = find(&set, name).new.as_ref().unwrap();
        let read = port
            .read(&BlobSource::WorktreeFile(path(name)), &ReadLimits::DEFAULT)
            .unwrap();
        assert_eq!(read.id, listed.id, "{name}");
        assert_eq!(read.id.as_str(), repo.hash_object(name), "{name}");
    }
    let committed = port
        .read(&BlobSource::IndexEntry(path("a.txt")), &ReadLimits::DEFAULT)
        .unwrap();
    assert_eq!(
        committed.id.as_str(),
        repo.git(&["rev-parse", "HEAD:a.txt"])
    );
}

#[cfg(unix)]
#[test]
fn a_file_that_cant_be_read_is_listed_and_does_not_fail_the_rest() {
    use std::os::unix::fs::PermissionsExt;
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.commit_all("one");
    repo.write("locked.txt", "secret\n");
    repo.write("ok.txt", "fine\n");
    let locked = repo.path().join("locked.txt");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::open(&locked).is_ok() {
        // Running as a user that ignores permissions: nothing to prove.
        eprintln!("skipping: this user can read a file with no permissions");
        return;
    }
    let result = repo
        .open()
        .changes(&TreeSource::Index, &worktree(), &options());
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
    let set = result.unwrap();
    assert_eq!(
        named(&set),
        vec![
            ("locked.txt".to_string(), ChangeStatus::Added),
            ("ok.txt".to_string(), ChangeStatus::Added),
        ]
    );
    assert_eq!(
        find(&set, "ok.txt").new.as_ref().unwrap().id.as_str(),
        repo.hash_object("ok.txt")
    );
}

#[cfg(unix)]
#[test]
fn links_that_point_out_of_the_folder_are_files_like_any_other() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("secret.txt");
    std::fs::write(&secret, "do not read\n").unwrap();
    let secret = secret.to_str().unwrap();
    repo.write("a.txt", "a\n");
    repo.symlink("tracked", "a.txt");
    repo.commit_all("one");
    // A new link out of the folder, and a tracked link re-pointed out of it.
    repo.symlink("untracked", secret);
    repo.remove("tracked");
    repo.symlink("tracked", secret);

    let set = repo
        .open()
        .changes(&TreeSource::Index, &worktree(), &options())
        .unwrap();
    assert_eq!(
        named(&set),
        vec![
            ("tracked".to_string(), ChangeStatus::Modified),
            ("untracked".to_string(), ChangeStatus::Added),
        ]
    );
    // What a link is, is the path it holds; the file it names is never opened.
    for name in ["tracked", "untracked"] {
        let new = find(&set, name).new.as_ref().unwrap();
        assert_eq!(
            new.id.as_str(),
            repo.hash_bytes(secret.as_bytes()),
            "{name}"
        );
    }
}

#[test]
fn a_merge_that_brought_a_change_in_is_in_the_paths_history() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("f.txt", "1\n");
    repo.write("g.txt", "1\n");
    repo.commit_all("base");
    repo.git(&["checkout", "-q", "-b", "side"]);
    repo.write("f.txt", "2\n");
    repo.commit_all("edit f on the side");
    repo.git(&["checkout", "-q", "main"]);
    repo.write("g.txt", "2\n");
    repo.commit_all("edit g on main");
    repo.git(&["merge", "-q", "--no-ff", "-m", "merge side", "side"]);
    let head = repo.head();

    let range = CommitRange {
        head: commit_id(&head),
        exclude: vec![],
    };
    let found = repo
        .open()
        .commits(&range, Some(&path("f.txt")), 50)
        .unwrap();
    let mut found: Vec<String> = found.iter().map(|c| c.id.as_str().to_string()).collect();
    let mut expected: Vec<String> = repo
        .git(&["log", "--full-history", "--format=%H", "--", "f.txt"])
        .lines()
        .map(str::to_string)
        .collect();
    found.sort();
    expected.sort();
    assert_eq!(
        found, expected,
        "the same commits as `git log --full-history`"
    );
    assert!(found.contains(&head), "the merge is one of them");
    // The merge that changed nothing in the path is not.
    let none = repo
        .open()
        .commits(&range, Some(&path("nothing.txt")), 50)
        .unwrap();
    assert!(none.is_empty());
}

#[test]
fn one_open_repository_follows_the_files_as_they_change() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "one\n");
    let first = repo.commit_all("one");
    let port = repo.open();
    let everything = FingerprintOptions {
        index: true,
        worktree: Some(WorktreeFingerprint { untracked: true }),
    };
    let quiet = port.fingerprint(&everything).unwrap();
    assert!(port
        .changes(&commit(&first), &worktree(), &options())
        .unwrap()
        .files
        .is_empty());

    repo.write("a.txt", "two\n");
    repo.write("b.txt", "new\n");
    let set = port
        .changes(&commit(&first), &worktree(), &options())
        .unwrap();
    assert_eq!(
        named(&set),
        vec![
            ("a.txt".to_string(), ChangeStatus::Modified),
            ("b.txt".to_string(), ChangeStatus::Added),
        ]
    );
    let edited = port.fingerprint(&everything).unwrap();
    assert_ne!(edited.worktree, quiet.worktree);

    repo.git(&["add", "a.txt"]);
    let staged = port.fingerprint(&everything).unwrap();
    assert_ne!(staged.index, edited.index);
    let staged_set = port
        .changes(&commit(&first), &TreeSource::Index, &options())
        .unwrap();
    assert_eq!(
        named(&staged_set),
        vec![("a.txt".to_string(), ChangeStatus::Modified)]
    );
}

/// `git status` and editors rewrite the index's cached stat data all the time
/// without staging anything; that must not look like a change.
#[test]
fn refreshing_the_index_without_staging_anything_leaves_its_fingerprint_alone() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "one\n");
    repo.write("b/c.txt", "two\n");
    repo.commit_all("one");
    let port = repo.open();
    let index_only = FingerprintOptions {
        index: true,
        worktree: None,
    };
    let before = port.fingerprint(&index_only).unwrap();
    let index_file = repo.path().join(".git/index");
    let bytes_before = std::fs::read(&index_file).unwrap();

    // Same content, new modification time: the index's stat data is stale.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    repo.write("a.txt", "one\n");
    repo.git(&["update-index", "--refresh"]);
    repo.git(&["status", "--porcelain"]);
    if std::fs::read(&index_file).unwrap() == bytes_before {
        skip("this `git` didn't rewrite the index");
        return;
    }
    assert_eq!(port.fingerprint(&index_only).unwrap().index, before.index);

    // Staging something does move it.
    repo.write("a.txt", "three\n");
    repo.git(&["add", "a.txt"]);
    assert_ne!(port.fingerprint(&index_only).unwrap().index, before.index);
}

#[test]
fn a_submodule_moved_inside_its_own_folder_is_a_change_of_the_worktree() {
    let (Some(repo), Some(inner)) = (Repo::init(false), Repo::init(false)) else {
        return;
    };
    inner.write("x.txt", "x\n");
    let first = inner.commit_all("inner one");
    repo.write("a.txt", "a\n");
    let added = repo.run(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        inner.path().to_str().unwrap(),
        "sub",
    ]);
    if !added.status.success() {
        skip("this `git` couldn't add a submodule from a folder");
        return;
    }
    let head = repo.commit_all("add the submodule");
    inner.write("x.txt", "x2\n");
    let second = inner.commit_all("inner two");
    repo.git(&["-C", "sub", "fetch", "-q", "origin"]);
    repo.git(&["-C", "sub", "checkout", "-q", &second]);

    let port = repo.open();
    let set = port
        .changes(
            &commit(&head),
            &TreeSource::Worktree { untracked: false },
            &options(),
        )
        .unwrap();
    assert_eq!(
        named(&set),
        vec![("sub".to_string(), ChangeStatus::Submodule)]
    );
    let sub = find(&set, "sub");
    assert_eq!(sub.old.as_ref().unwrap().id.as_str(), first);
    assert_eq!(sub.new.as_ref().unwrap().id.as_str(), second);
    // Nothing is staged.
    assert!(port
        .changes(&commit(&head), &TreeSource::Index, &options())
        .unwrap()
        .files
        .is_empty());
}

#[test]
fn a_submodule_moved_inside_a_linked_worktree_reports_its_new_head() {
    let (Some(repo), Some(inner), Some(outside)) =
        (Repo::init(false), Repo::init(false), Repo::init(false))
    else {
        return;
    };
    inner.write("x.txt", "x\n");
    let first = inner.commit_all("inner one");
    outside.write("o.txt", "o\n");
    let _outside_head = outside.commit_all("outside");
    repo.write("a.txt", "a\n");
    let added = repo.run(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        inner.path().to_str().unwrap(),
        "sub",
    ]);
    if !added.status.success() {
        skip("this `git` couldn't add a submodule from a folder");
        return;
    }
    let head = repo.commit_all("add the submodule");

    let wt_parent = tempfile::tempdir().unwrap();
    let wt_path = wt_parent.path().join("linked-wt");
    let wt_str = wt_path.to_str().unwrap();
    repo.git(&["worktree", "add", "-q", "-b", "wt-branch", wt_str]);
    let init = repo.run(&[
        "-C",
        wt_str,
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "update",
        "--init",
        "-q",
    ]);
    if !init.status.success() {
        skip("this `git` couldn't initialize a submodule in a linked worktree");
        return;
    }

    inner.write("x.txt", "x2\n");
    let second = inner.commit_all("inner two");
    let wt_sub = wt_path.join("sub");
    let wt_sub_str = wt_sub.to_str().unwrap();
    repo.git(&["-C", wt_sub_str, "fetch", "-q", "origin"]);
    repo.git(&["-C", wt_sub_str, "checkout", "-q", &second]);

    let port = GixOpener::new().open(&wt_path).unwrap();
    let set = port
        .changes(
            &commit(&head),
            &TreeSource::Worktree { untracked: false },
            &options(),
        )
        .unwrap();
    assert_eq!(
        named(&set),
        vec![("sub".to_string(), ChangeStatus::Submodule)]
    );
    let sub = find(&set, "sub");
    assert_eq!(sub.old.as_ref().unwrap().id.as_str(), first);
    assert_eq!(sub.new.as_ref().unwrap().id.as_str(), second);

    // A gitfile pointing outside the worktree and the repository's git dirs is still refused.
    std::fs::write(
        wt_sub.join(".git"),
        format!("gitdir: {}\n", outside.canonical().join(".git").display()),
    )
    .unwrap();
    let escaped = port
        .changes(
            &commit(&head),
            &TreeSource::Worktree { untracked: false },
            &options(),
        )
        .unwrap();
    assert!(
        escaped.files.is_empty(),
        "external submodule gitdir should be refused: {:?}",
        named(&escaped)
    );
}

#[test]
fn a_repository_whose_files_are_kept_in_another_folder_is_not_opened() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.commit_all("one");
    let elsewhere = tempfile::tempdir().unwrap();
    repo.git(&[
        "config",
        "core.worktree",
        elsewhere.path().to_str().unwrap(),
    ]);
    let error = GixOpener::new().open(repo.path()).unwrap_err();
    assert!(matches!(error, AppError::InvalidInput(_)), "{error:?}");
}

// Windows drops a trailing space from a file name, so no such file can be made there.
#[cfg(unix)]
#[test]
fn a_path_name_that_ends_in_a_space_is_that_file() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("notes.txt", "plain\n");
    repo.commit_all("one");
    repo.write("notes.txt ", "with a space\n");
    let set = repo
        .open()
        .changes(&TreeSource::Index, &worktree(), &options())
        .unwrap();
    assert_eq!(
        named(&set),
        vec![("notes.txt ".to_string(), ChangeStatus::Added)]
    );
    let read = repo
        .open()
        .read(
            &BlobSource::WorktreeFile(path("notes.txt ")),
            &ReadLimits::DEFAULT,
        )
        .unwrap();
    assert_eq!(read.text.as_deref(), Some("with a space\n"));
}

#[test]
fn what_cant_be_opened_or_resolved_says_why() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.commit_all("one");
    let opener = GixOpener::new();
    let missing = repo.path().join("nowhere");
    assert!(matches!(opener.open(&missing), Err(AppError::NotFound(_))));
    assert!(matches!(
        opener.open(&repo.path().join("a.txt")),
        Err(AppError::InvalidInput(_))
    ));
    // A path through a file: Unix says it is not a folder, Windows that it is not there.
    let through_a_file = opener.open(&repo.path().join("a.txt").join("inside"));
    #[cfg(unix)]
    assert!(
        matches!(through_a_file, Err(AppError::InvalidInput(_))),
        "{through_a_file:?}"
    );
    #[cfg(windows)]
    assert!(
        matches!(through_a_file, Err(AppError::NotFound(_))),
        "{through_a_file:?}"
    );

    let port = repo.open();
    let resolve = |spec: &str| port.resolve(&RevSpec::parse(spec).unwrap());
    assert!(resolve("HEAD").is_ok());
    assert!(matches!(
        resolve("no-such-branch"),
        Err(AppError::NotFound(_))
    ));
    // A tree, a file and a range exist but aren't one commit.
    assert!(matches!(
        resolve("HEAD^{tree}"),
        Err(AppError::InvalidInput(_))
    ));
    assert!(matches!(
        resolve("HEAD:a.txt"),
        Err(AppError::InvalidInput(_))
    ));
    assert!(matches!(
        resolve("HEAD~0..HEAD"),
        Err(AppError::InvalidInput(_))
    ));
}

#[test]
fn a_remotes_credentials_are_not_handed_out() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://user:hunter2@example.com/acme/widgets.git",
    ]);
    repo.git(&[
        "remote",
        "add",
        "token",
        "https://ghp_secret@example.com/acme/other.git",
    ]);
    repo.git(&["remote", "add", "ssh", "git@example.com:acme/widgets.git"]);
    let remotes = repo.open().remotes().unwrap();
    let urls: Vec<(&str, &str)> = remotes
        .iter()
        .map(|remote| (remote.name.as_str(), remote.fetch_url.as_str()))
        .collect();
    assert_eq!(
        urls,
        vec![
            ("origin", "https://example.com/acme/widgets.git"),
            ("ssh", "git@example.com:acme/widgets.git"),
            ("token", "https://example.com/acme/other.git"),
        ]
    );
}

#[test]
fn a_branch_that_origin_head_names_is_the_default_even_when_the_local_one_is_behind() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    let old = repo.commit_all("one");
    repo.write("a.txt", "b\n");
    let new = repo.commit_all("two");
    // `main` is local and stale; `origin/trunk` is what origin/HEAD names.
    repo.git(&["checkout", "-q", "-b", "work"]);
    repo.git(&["branch", "-f", "main", &old]);
    repo.git(&["update-ref", "refs/remotes/origin/trunk", &new]);
    repo.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/trunk",
    ]);
    assert_eq!(
        repo.open().default_branch().unwrap(),
        Some(RefName::parse("refs/remotes/origin/trunk").unwrap())
    );
}
