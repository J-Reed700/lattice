//! Which files count as generated, so filters can hide them without reading
//! them (design §7.4).

use super::error::{DomainResult, GitReviewError};
use super::filter::GlobMatcher;
use super::path::RepoPath;

/// Why a file counts as generated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GeneratedReason {
    /// `linguist-generated` in `.gitattributes`.
    Attribute,
    /// One of the repository's own generated-file globs.
    RepositoryGlob,
    Lockfile,
    /// Minified code or a source map.
    Minified,
    /// A test snapshot.
    Snapshot,
    /// A vendored tree.
    Vendored,
}

impl GeneratedReason {
    pub const ALL: [Self; 6] = [
        Self::Attribute,
        Self::RepositoryGlob,
        Self::Lockfile,
        Self::Minified,
        Self::Snapshot,
        Self::Vendored,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Attribute => "attribute",
            Self::RepositoryGlob => "repository_glob",
            Self::Lockfile => "lockfile",
            Self::Minified => "minified",
            Self::Snapshot => "snapshot",
            Self::Vendored => "vendored",
        }
    }

    pub fn parse(value: &str) -> DomainResult<Self> {
        Self::ALL
            .into_iter()
            .find(|reason| reason.as_str() == value)
            .ok_or_else(|| GitReviewError::UnknownValue {
                kind: "generated reason",
                value: value.to_owned(),
            })
    }
}

/// The built-in generated-file lists (design §7.4), matched by plain string
/// rules on the path, case-sensitively as git paths are.
#[derive(Debug, Clone, Copy)]
pub struct BuiltIn {
    /// File names of lockfiles.
    pub lockfiles: &'static [&'static str],
    /// What minified code and source maps end with.
    pub minified_suffixes: &'static [&'static str],
    /// Folder names that hold test snapshots.
    pub snapshot_dirs: &'static [&'static str],
    /// What a test snapshot file ends with.
    pub snapshot_suffixes: &'static [&'static str],
    /// Folder names that hold vendored code.
    pub vendored_dirs: &'static [&'static str],
}

pub const BUILT_IN: BuiltIn = BuiltIn {
    lockfiles: &[
        "Cargo.lock",
        "package-lock.json",
        "yarn.lock",
        "pnpm-lock.yaml",
        "poetry.lock",
        "uv.lock",
        "go.sum",
        "Gemfile.lock",
        "composer.lock",
    ],
    minified_suffixes: &[".min.js", ".min.css", ".map"],
    snapshot_dirs: &["__snapshots__"],
    snapshot_suffixes: &[".snap"],
    vendored_dirs: &["vendor", "node_modules", "third_party"],
};

/// Why `path` counts as generated, if it does, in the order of design §7.4:
///
/// 1. `linguist-generated` in `.gitattributes`. Set false it wins over
///    everything below: the repository said the file is written by hand.
///    Set true it is [`GeneratedReason::Attribute`].
/// 2. One of the repository's own generated-file globs.
/// 3. The built-in lists ([`BUILT_IN`]): lockfiles by file name, minified
///    code and source maps by ending, test snapshots (`*.snap` or inside a
///    `__snapshots__` folder) and vendored trees (inside `vendor`,
///    `node_modules` or `third_party`). A path in several lists gets the
///    first of those in that order.
pub fn classify(
    path: &RepoPath,
    linguist_generated: Option<bool>,
    repository_globs: &dyn GlobMatcher,
) -> Option<GeneratedReason> {
    match linguist_generated {
        Some(false) => return None,
        Some(true) => return Some(GeneratedReason::Attribute),
        None => {}
    }
    if repository_globs.is_match(path) {
        return Some(GeneratedReason::RepositoryGlob);
    }
    built_in(path)
}

fn built_in(path: &RepoPath) -> Option<GeneratedReason> {
    let name = path.file_name();
    // Folders only: a file that happens to be called `vendor` is not a tree.
    let in_dir = |dirs: &[&str]| {
        path.parent()
            .is_some_and(|parent| parent.split('/').any(|dir| dirs.contains(&dir)))
    };
    // The ending must follow a stem: a file called `.map` is not a source map.
    let ends_with = |suffixes: &[&str]| {
        suffixes
            .iter()
            .any(|suffix| name.len() > suffix.len() && name.ends_with(suffix))
    };
    if BUILT_IN.lockfiles.contains(&name) {
        Some(GeneratedReason::Lockfile)
    } else if ends_with(BUILT_IN.minified_suffixes) {
        Some(GeneratedReason::Minified)
    } else if ends_with(BUILT_IN.snapshot_suffixes) || in_dir(BUILT_IN.snapshot_dirs) {
        Some(GeneratedReason::Snapshot)
    } else if in_dir(BUILT_IN.vendored_dirs) {
        Some(GeneratedReason::Vendored)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::super::filter::NoGlobs;
    use super::*;

    fn classify_plain(path: &str) -> Option<GeneratedReason> {
        classify(&RepoPath::parse(path).unwrap(), None, &NoGlobs)
    }

    #[test]
    fn every_built_in_lockfile_is_recognised_by_its_file_name() {
        for name in BUILT_IN.lockfiles {
            assert_eq!(classify_plain(name), Some(GeneratedReason::Lockfile));
            // Wherever it sits.
            assert_eq!(
                classify_plain(&format!("crates/app/{name}")),
                Some(GeneratedReason::Lockfile)
            );
        }
        assert_eq!(classify_plain("docs/Cargo.lock.md"), None);
        assert_eq!(classify_plain("my-package-lock.json.bak"), None);
        assert_eq!(classify_plain("cargo.lock"), None);
    }

    #[test]
    fn minified_code_and_source_maps_are_recognised_by_their_ending() {
        for path in [
            "app.min.js",
            "dist/site.min.css",
            "dist/app.js.map",
            "x.map",
        ] {
            assert_eq!(
                classify_plain(path),
                Some(GeneratedReason::Minified),
                "{path}"
            );
        }
        // The ending needs a stem and its dot.
        for path in [
            ".map",
            ".min.js",
            "min.js",
            "sitemap",
            "app.js",
            "src/minimap.rs",
        ] {
            assert_eq!(classify_plain(path), None, "{path}");
        }
    }

    #[test]
    fn snapshots_are_files_ending_in_snap_or_anything_under_a_snapshot_folder() {
        for path in [
            "src/__snapshots__/a.test.ts.snap",
            "src/__snapshots__/a.txt",
            "__snapshots__/deep/er/a.json",
            "tests/render.snap",
        ] {
            assert_eq!(
                classify_plain(path),
                Some(GeneratedReason::Snapshot),
                "{path}"
            );
        }
        // A file named like the folder is not the folder.
        assert_eq!(classify_plain("src/__snapshots__"), None);
        assert_eq!(classify_plain("src/snap.rs"), None);
        assert_eq!(classify_plain(".snap"), None);
    }

    #[test]
    fn vendored_trees_are_folders_named_vendor_node_modules_or_third_party() {
        for path in [
            "vendor/lib/a.go",
            "web/node_modules/react/index.js",
            "a/b/third_party/c.c",
            "crates/vendor/x.rs",
        ] {
            assert_eq!(
                classify_plain(path),
                Some(GeneratedReason::Vendored),
                "{path}"
            );
        }
        // A file, or a folder that merely contains the word, is not a tree.
        for path in [
            "vendor",
            "src/vendor",
            "src/vendors/a.js",
            "src/my_vendor/a.js",
        ] {
            assert_eq!(classify_plain(path), None, "{path}");
        }
    }

    #[test]
    fn a_path_in_several_lists_gets_the_first_in_the_documented_order() {
        assert_eq!(
            classify_plain("vendor/foo/Cargo.lock"),
            Some(GeneratedReason::Lockfile)
        );
        assert_eq!(
            classify_plain("vendor/foo/app.min.js"),
            Some(GeneratedReason::Minified)
        );
        assert_eq!(
            classify_plain("node_modules/x/__snapshots__/a.snap"),
            Some(GeneratedReason::Snapshot)
        );
    }

    #[test]
    fn a_hand_written_source_file_is_not_generated() {
        assert_eq!(classify_plain("src/main.rs"), None);
        assert_eq!(classify_plain("README.md"), None);
    }

    #[test]
    fn the_attribute_wins_in_both_directions() {
        let lock = RepoPath::parse("Cargo.lock").unwrap();
        let hand_written = RepoPath::parse("src/lib.rs").unwrap();
        let everything = |_: &RepoPath| true;
        // Explicitly not generated: beats the built-in list and the globs.
        assert_eq!(classify(&lock, Some(false), &everything), None);
        // Explicitly generated: beats having no other reason.
        assert_eq!(
            classify(&hand_written, Some(true), &NoGlobs),
            Some(GeneratedReason::Attribute)
        );
        // And is reported as the attribute even where a glob also matches.
        assert_eq!(
            classify(&lock, Some(true), &everything),
            Some(GeneratedReason::Attribute)
        );
    }

    #[test]
    fn repository_globs_come_before_the_built_in_lists() {
        let sqlx_cache = |path: &RepoPath| path.as_str().starts_with(".sqlx/");
        assert_eq!(
            classify(
                &RepoPath::parse(".sqlx/query-1.json").unwrap(),
                None,
                &sqlx_cache
            ),
            Some(GeneratedReason::RepositoryGlob)
        );
        // A glob that matches a lockfile reports the glob.
        let all = |_: &RepoPath| true;
        assert_eq!(
            classify(&RepoPath::parse("Cargo.lock").unwrap(), None, &all),
            Some(GeneratedReason::RepositoryGlob)
        );
        // A glob that doesn't match leaves the built-in list in charge.
        assert_eq!(
            classify(&RepoPath::parse("Cargo.lock").unwrap(), None, &sqlx_cache),
            Some(GeneratedReason::Lockfile)
        );
    }

    #[test]
    fn reasons_round_trip_through_their_spelling() {
        for reason in GeneratedReason::ALL {
            assert_eq!(GeneratedReason::parse(reason.as_str()).unwrap(), reason);
        }
        assert!(GeneratedReason::parse("autogenerated").is_err());
    }
}
