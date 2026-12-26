//! Fixture repositories for the adapter's tests.
//!
//! The repositories are built with the `git` binary in a temporary folder,
//! with the person's own configuration kept out of the way. Where `git` is
//! missing a test prints why and passes, so a machine without it isn't red;
//! where the run must prove something (`CI`, or `LATTICE_REQUIRE_GIT`, is set
//! in the environment) a missing `git` fails the test instead, so a build
//! image that lost its `git` can't turn the whole suite into passing no-ops.
#![allow(dead_code)]
#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]
#![allow(clippy::panic)]
#![allow(clippy::indexing_slicing)]

use lattice_core::application::ports::git_repository::{
    BlobSource, ChangeOptions, ChangeSet, FileChangeRecord, GitOpenerPort, GitRepositoryPort,
    RenameOptions, TreeSource,
};
use lattice_core::domain::git_review::{ChangeStatus, CommitId, RepoPath};
use lattice_git::GixOpener;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use tempfile::TempDir;

/// Returns an empty home directory for `git` subprocesses, so the host user's
/// git config (an LFS filter, a global ignore file, `diff.renames`) cannot
/// affect test fixtures without mutating process-wide environment variables.
pub fn hermetic() -> PathBuf {
    static HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    HOME.get_or_init(|| {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().to_path_buf();
        std::mem::forget(home);
        path
    })
    .clone()
}

/// Whether a missing `git` fails a test rather than skips it.
pub fn git_required() -> bool {
    ["CI", "LATTICE_REQUIRE_GIT"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

/// What a test does where it can't build its fixture: stop, passing, with the
/// reason printed; or, where `git` is required, fail with it.
pub fn skip(reason: &str) {
    assert!(
        !git_required(),
        "git is required here (CI or LATTICE_REQUIRE_GIT is set), but: {reason}"
    );
    eprintln!("skipping: {reason}");
}

pub fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// A repository in a temporary folder.
pub struct Repo {
    dir: TempDir,
    clock: Cell<u64>,
}

impl Repo {
    /// `git init` with `main` as the first branch; `None` (and a printed
    /// reason) where `git` can't be run.
    pub fn init(sha256: bool) -> Option<Self> {
        hermetic();
        if !git_available() {
            skip("the `git` binary isn't available to build a fixture");
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        // Resolve symlinks (macOS's /var) so paths compare equal to the adapter's.
        let repo = Self {
            dir,
            clock: Cell::new(1_700_000_000),
        };
        let mut args = vec!["init", "-q", "--initial-branch=main"];
        if sha256 {
            args.push("--object-format=sha256");
        }
        let output = repo.run(&args);
        if !output.status.success() {
            skip(&format!(
                "this `git` can't make the fixture: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
            return None;
        }
        Some(repo)
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn canonical(&self) -> PathBuf {
        std::fs::canonicalize(self.path()).unwrap()
    }

    /// Runs `git` and returns its output whatever its exit status.
    pub fn run(&self, args: &[&str]) -> std::process::Output {
        let when = self.clock.get();
        self.clock.set(when + 60);
        let stamp = format!("{when} +0000");
        let home = hermetic();
        Command::new("git")
            .args(args)
            .current_dir(self.path())
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_NAME", "Ada Author")
            .env("GIT_AUTHOR_EMAIL", "ada@example.com")
            .env("GIT_COMMITTER_NAME", "Cy Committer")
            .env("GIT_COMMITTER_EMAIL", "cy@example.com")
            .env("GIT_AUTHOR_DATE", &stamp)
            .env("GIT_COMMITTER_DATE", &stamp)
            .output()
            .expect("run git")
    }

    /// Runs `git`, which must succeed; returns its trimmed output.
    pub fn git(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    pub fn write(&self, rel: &str, bytes: impl AsRef<[u8]>) {
        let path = self.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    pub fn remove(&self, rel: &str) {
        std::fs::remove_file(self.path().join(rel)).unwrap();
    }

    pub fn read(&self, rel: &str) -> Vec<u8> {
        std::fs::read(self.path().join(rel)).unwrap()
    }

    #[cfg(unix)]
    pub fn symlink(&self, rel: &str, target: &str) {
        let path = self.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target, path).unwrap();
    }

    /// Stages everything and commits it; returns the new commit's id.
    pub fn commit_all(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    pub fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    /// The id git gives a file's bytes.
    pub fn hash_object(&self, rel: &str) -> String {
        self.git(&["hash-object", "--", rel])
    }

    /// The id git gives these bytes as a blob.
    pub fn hash_bytes(&self, bytes: &[u8]) -> String {
        use std::io::Write;
        let home = hermetic();
        let mut child = Command::new("git")
            .args(["hash-object", "--stdin"])
            .current_dir(self.path())
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("run git");
        child.stdin.take().unwrap().write_all(bytes).unwrap();
        let output = child.wait_with_output().unwrap();
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    pub fn open(&self) -> Arc<dyn GitRepositoryPort> {
        GixOpener::isolated()
            .open(self.path())
            .expect("open the fixture")
    }
}

pub fn commit_id(sha: &str) -> CommitId {
    CommitId::parse(sha).unwrap()
}

pub fn path(text: &str) -> RepoPath {
    RepoPath::parse(text).unwrap()
}

pub fn commit(sha: &str) -> TreeSource {
    TreeSource::Commit(commit_id(sha))
}

/// Default options with the bounds spelled out.
pub fn options() -> ChangeOptions {
    ChangeOptions::default()
}

pub fn no_renames() -> ChangeOptions {
    ChangeOptions {
        renames: None,
        ..ChangeOptions::default()
    }
}

pub fn renames_only() -> ChangeOptions {
    ChangeOptions {
        renames: Some(RenameOptions {
            copies: false,
            ..RenameOptions::default()
        }),
        ..ChangeOptions::default()
    }
}

/// `(path, status)` of every file, in the order the set lists them.
pub fn summary(set: &ChangeSet) -> Vec<(String, ChangeStatus)> {
    set.files
        .iter()
        .map(|file| (file.path.as_str().to_string(), file.status))
        .collect()
}

pub fn find<'a>(set: &'a ChangeSet, path: &str) -> &'a FileChangeRecord {
    set.files
        .iter()
        .find(|file| file.path.as_str() == path)
        .unwrap_or_else(|| panic!("{path} isn't in {:?}", summary(set)))
}

pub fn blob_source(path: &str) -> BlobSource {
    BlobSource::WorktreeFile(self::path(path))
}

/// Every file under `root`, `.git` included, as bytes (a symlink as its
/// target), so a test can prove an operation changed nothing.
pub fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let key = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let kind = entry.file_type().unwrap();
            if kind.is_symlink() {
                let target = std::fs::read_link(&path).unwrap();
                out.insert(key, format!("-> {}", target.display()).into_bytes());
            } else if kind.is_dir() {
                out.insert(format!("{key}/"), Vec::new());
                walk(root, &path, out);
            } else {
                out.insert(key, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// Fails with what differs if the repository's folder isn't the same as it was.
pub fn assert_unchanged(root: &Path, before: &BTreeMap<String, Vec<u8>>, after_what: &str) {
    let after = snapshot(root);
    let mut differences = Vec::new();
    for key in before.keys().chain(after.keys()) {
        if before.get(key) != after.get(key) && !differences.contains(key) {
            differences.push(key.clone());
        }
    }
    assert!(
        differences.is_empty(),
        "{after_what} changed the repository: {differences:?}"
    );
}
