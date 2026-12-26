//! The adapter's promises: it writes nothing to the repository or the
//! worktree, and runs no program the repository's configuration names.
#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]
#![allow(clippy::panic)]
#![allow(clippy::indexing_slicing)]

mod common;

use common::{assert_unchanged, commit, commit_id, path, snapshot, Repo};
use lattice_core::application::ports::git_repository::{
    BlobSource, ChangeOptions, CommitRange, FingerprintOptions, GitOpenerPort, ReadLimits,
    RefFilter, RefKind, TreeSource, WorktreeFingerprint,
};
use lattice_core::domain::git_review::{LineSpan, RevSpec};
use lattice_git::GixOpener;

/// A repository with history, branches, tags, a remote, staged, unstaged,
/// deleted, untracked and ignored files, attributes and a symlink.
fn busy() -> Option<(Repo, String, String)> {
    let repo = Repo::init(false)?;
    repo.write(".gitignore", "ignored.log\nbuild/\n");
    repo.write(
        ".gitattributes",
        "*.bin filter=lfs diff=lfs merge=lfs -text\ngen/** linguist-generated\n",
    );
    repo.write("a.txt", "one\ntwo\nthree\n");
    repo.write("gone.txt", "gone\n");
    repo.write("gen/out.js", "generated\n");
    repo.write(
        "model.bin",
        "version https://git-lfs.github.com/spec/v1\noid sha256:00\nsize 1\n",
    );
    let first = repo.commit_all("one");
    repo.write("a.txt", "one\nTWO\nthree\n");
    repo.git(&["mv", "gone.txt", "moved.txt"]);
    let second = repo.commit_all("two");
    repo.git(&["tag", "v1", &first]);
    repo.git(&["branch", "topic", &first]);
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://example.com/acme/widgets.git",
    ]);
    repo.write("a.txt", "one\nTWO\nthree\nfour\n");
    repo.write("staged.txt", "staged\n");
    repo.git(&["add", "staged.txt"]);
    repo.remove("moved.txt");
    repo.write("new.txt", "untracked\n");
    repo.write("ignored.log", "noise\n");
    repo.write("build/out.o", "object\n");
    #[cfg(unix)]
    repo.symlink("link", "a.txt");
    Some((repo, first, second))
}

#[test]
fn no_operation_writes_anything_to_the_repository_or_the_worktree() {
    let Some((repo, first, second)) = busy() else {
        return;
    };
    let before = snapshot(repo.path());
    let root = repo.path().to_path_buf();
    let check = |what: &str| assert_unchanged(&root, &before, what);

    let port = GixOpener::isolated().open(repo.path()).unwrap();
    check("opening");
    port.head().unwrap();
    port.default_branch().unwrap();
    port.object_format();
    port.root();
    check("head, default branch and root");
    let filter = RefFilter {
        kinds: vec![RefKind::Local, RefKind::Remote, RefKind::Tag],
        query: None,
        compare_with: Some(commit_id(&second)),
    };
    port.refs(&filter, 50).unwrap();
    check("refs");
    port.resolve(&RevSpec::parse("HEAD~1").unwrap()).unwrap();
    port.merge_base(&commit_id(&first), &commit_id(&second))
        .unwrap();
    let range = CommitRange {
        head: commit_id(&second),
        exclude: vec![],
    };
    port.commits(&range, Some(&path("a.txt")), 10).unwrap();
    port.commit(&commit_id(&second)).unwrap();
    port.remotes().unwrap();
    port.entry_at(&commit_id(&second), &path("a.txt")).unwrap();
    port.entry_at(&commit_id(&second), &path("gen")).unwrap();
    port.index_is_empty().unwrap();
    check("revisions, history, remotes, entries and the index");

    let options = ChangeOptions::default();
    let sides = [
        (commit(&first), commit(&second)),
        (commit(&second), TreeSource::Index),
        (commit(&second), TreeSource::Worktree { untracked: true }),
        (TreeSource::Index, TreeSource::Worktree { untracked: true }),
        (TreeSource::Index, TreeSource::Worktree { untracked: false }),
        (TreeSource::Empty, TreeSource::Worktree { untracked: true }),
    ];
    for (from, to) in sides {
        port.changes(&from, &to, &options).unwrap();
        check(&format!("changes from {from:?} to {to:?}"));
    }

    let limits = ReadLimits::DEFAULT;
    port.read(&BlobSource::WorktreeFile(path("a.txt")), &limits)
        .unwrap();
    port.read(&BlobSource::IndexEntry(path("staged.txt")), &limits)
        .unwrap();
    port.read(&BlobSource::WorktreeFile(path("model.bin")), &limits)
        .unwrap();
    #[cfg(unix)]
    port.read(&BlobSource::WorktreeFile(path("link")), &limits)
        .unwrap();
    port.attributes(&path("gen/out.js")).unwrap();
    port.attributes(&path("model.bin")).unwrap();
    assert_eq!(
        port.ignored(&[
            path("ignored.log"),
            path("build/out.o"),
            path("new.txt"),
            path("a.txt"),
        ])
        .unwrap(),
        vec![true, true, false, false]
    );
    check("reads, attributes and ignore rules");

    port.blame(
        &commit_id(&second),
        &path("a.txt"),
        LineSpan::lines(1, 3).unwrap(),
    )
    .unwrap();
    port.fingerprint(&FingerprintOptions {
        index: true,
        worktree: Some(WorktreeFingerprint { untracked: true }),
    })
    .unwrap();
    check("blame and the fingerprint");
    assert!(!repo.path().join(".git/index.lock").exists());
}

/// Whether a program named in the repository's configuration ran: a
/// `filter` driver (clean, smudge, process), a `diff` text converter, or the
/// file-system monitor hook. Each is a `touch` of its own marker file.
#[cfg(unix)]
#[test]
fn no_program_named_in_the_configuration_is_run() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write(".gitattributes", "*.dat filter=lfs diff=custom\n");
    repo.write("a.dat", "committed\n");
    repo.write("keep.txt", "keep\n");
    let first = repo.commit_all("one");
    repo.git(&["tag", "v1"]);

    let markers = tempfile::tempdir().unwrap();
    let marker = |name: &str| markers.path().join(name);
    let command = |name: &str| format!("touch '{}' && cat", marker(name).display());
    repo.git(&["config", "filter.lfs.clean", &command("clean")]);
    repo.git(&["config", "filter.lfs.smudge", &command("smudge")]);
    repo.git(&["config", "filter.lfs.process", &command("process")]);
    repo.git(&["config", "diff.custom.textconv", &command("textconv")]);
    repo.git(&[
        "config",
        "core.fsmonitor",
        &format!("touch '{}'", marker("fsmonitor").display()),
    ]);

    // Files git would have to read through the clean filter to compare.
    repo.write("a.dat", "changed on disk, a different size\n");
    repo.write("b.dat", "untracked\n");
    let before = snapshot(repo.path());

    let port = repo.open();
    let uncommitted = port
        .changes(
            &commit(&first),
            &TreeSource::Worktree { untracked: true },
            &ChangeOptions::default(),
        )
        .unwrap();
    let unstaged = port
        .changes(
            &TreeSource::Index,
            &TreeSource::Worktree { untracked: true },
            &ChangeOptions::default(),
        )
        .unwrap();
    port.changes(
        &commit(&first),
        &TreeSource::Index,
        &ChangeOptions::default(),
    )
    .unwrap();
    port.read(
        &BlobSource::WorktreeFile(path("a.dat")),
        &ReadLimits::DEFAULT,
    )
    .unwrap();
    port.read(&BlobSource::IndexEntry(path("a.dat")), &ReadLimits::DEFAULT)
        .unwrap();
    assert!(port.attributes(&path("a.dat")).unwrap().lfs);
    port.fingerprint(&FingerprintOptions {
        index: true,
        worktree: Some(WorktreeFingerprint { untracked: true }),
    })
    .unwrap();
    port.blame(
        &commit_id(&first),
        &path("a.dat"),
        LineSpan::lines(1, 1).unwrap(),
    )
    .unwrap();

    // The changes were still found: not running the filter doesn't hide them.
    for set in [&uncommitted, &unstaged] {
        let listed: Vec<&str> = set.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(listed, vec!["a.dat", "b.dat"]);
    }
    for name in ["clean", "smudge", "process", "textconv", "fsmonitor"] {
        assert!(!marker(name).exists(), "the {name} command ran");
    }
    assert_unchanged(
        repo.path(),
        &before,
        "a review under a configuration full of programs",
    );

    // The control: the same configuration does run for git itself, so the
    // markers above were absent because this crate ran nothing, not because
    // the traps can't fire. (`core.fsmonitor` is left out here: git would run
    // it with arguments appended and litter the folder with files named by
    // them.)
    let _ = repo.run(&["-c", "core.fsmonitor=false", "status", "--porcelain"]);
    let _ = repo.run(&["-c", "core.fsmonitor=false", "diff", "--stat"]);
    assert!(
        marker("clean").exists() || marker("process").exists(),
        "the control failed: git itself did not run the filter, so the markers prove nothing"
    );
}

/// The cases that came from real repositories: a sparse index, a link out of
/// the folder, a file that can't be read, a merge, and one repository kept
/// open while its files change. None of them may write anything.
#[cfg(unix)]
#[test]
fn sparse_links_unreadable_files_merges_and_a_reused_repository_write_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let Some(repo) = Repo::init(false) else {
        return;
    };
    let outside = tempfile::tempdir().unwrap();
    repo.write("keep/a.txt", "keep\n");
    repo.write("other/b.txt", "other\n");
    repo.write("f.txt", "1\n");
    let base = repo.commit_all("base");
    repo.git(&["checkout", "-q", "-b", "side"]);
    repo.write("f.txt", "2\n");
    repo.commit_all("side");
    repo.git(&["checkout", "-q", "main"]);
    repo.write("keep/a.txt", "keep, edited\n");
    repo.commit_all("main");
    repo.git(&["merge", "-q", "--no-ff", "-m", "merge", "side"]);
    let tip = repo.head();
    let sparse = repo.run(&["sparse-checkout", "init", "--cone", "--sparse-index"]);
    let set = repo.run(&["sparse-checkout", "set", "keep"]);
    let sparse = sparse.status.success() && set.status.success();
    repo.symlink("out", outside.path().to_str().unwrap());
    repo.write("locked.txt", "locked\n");
    let locked = repo.path().join("locked.txt");
    let before = snapshot(repo.path());
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let port = repo.open();
    for _ in 0..2 {
        for (from, to) in [
            (commit(&base), commit(&tip)),
            (commit(&tip), TreeSource::Index),
            (commit(&tip), TreeSource::Worktree { untracked: true }),
            (TreeSource::Index, TreeSource::Worktree { untracked: true }),
        ] {
            port.changes(&from, &to, &ChangeOptions::default()).unwrap();
        }
        let range = CommitRange {
            head: commit_id(&tip),
            exclude: vec![],
        };
        port.commits(&range, Some(&path("f.txt")), 10).unwrap();
        port.read(&BlobSource::WorktreeFile(path("out")), &ReadLimits::DEFAULT)
            .unwrap();
        port.read(&BlobSource::IndexEntry(path("f.txt")), &ReadLimits::DEFAULT)
            .unwrap();
        if sparse {
            port.read(
                &BlobSource::IndexEntry(path("other/b.txt")),
                &ReadLimits::DEFAULT,
            )
            .unwrap();
        }
        port.fingerprint(&FingerprintOptions {
            index: true,
            worktree: Some(WorktreeFingerprint { untracked: true }),
        })
        .unwrap();
    }
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_unchanged(
        repo.path(),
        &before,
        "reads of a sparse, merged and awkward repository",
    );
}
