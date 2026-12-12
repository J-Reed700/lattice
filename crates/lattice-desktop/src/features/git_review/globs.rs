//! Path patterns in `.gitignore` syntax, compiled for the domain's filter and
//! its generated-file rule.
//!
//! The domain takes matchers through a one-method trait so it stays free of
//! dependencies; this is the implementation, over the `ignore` crate's
//! gitignore matcher. Patterns are matched against repository-relative paths,
//! and a pattern for a folder (`vendor/`) matches everything under it.

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use lattice_core::domain::git_review::filter::{GlobMatcher, GlobPattern};
use lattice_core::domain::git_review::RepoPath;
use lattice_core::shared::{AppError, Result};
use std::path::Path;

pub struct GlobSet {
    matcher: Gitignore,
}

impl GlobSet {
    /// Compiles `patterns`, refusing one that isn't a valid glob and a list
    /// that could never match a file (only `!` patterns: the domain's rule).
    pub fn compile(patterns: &[GlobPattern]) -> Result<Self> {
        GlobPattern::check_list(patterns)?;
        // `.` roots the matcher at the repository, where paths already are.
        let mut builder = GitignoreBuilder::new(".");
        for pattern in patterns {
            builder.add_line(None, pattern.as_str()).map_err(|error| {
                AppError::InvalidInput(format!("\"{pattern}\" isn't a valid path pattern: {error}"))
            })?;
        }
        let matcher = builder.build().map_err(|error| {
            AppError::InvalidInput(format!("Those path patterns can't be used: {error}"))
        })?;
        Ok(Self { matcher })
    }
}

impl GlobMatcher for GlobSet {
    fn is_match(&self, path: &RepoPath) -> bool {
        // The matcher panics on a rooted path; `RepoPath` refuses the ones
        // that are rooted everywhere but Windows' `\x`, which this keeps out.
        if Path::new(path.as_str()).has_root() {
            return false;
        }
        self.matcher
            .matched_path_or_any_parents(path.as_str(), false)
            .is_ignore()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glob(pattern: &str) -> GlobPattern {
        GlobPattern::parse(pattern).unwrap()
    }

    fn set(patterns: &[&str]) -> GlobSet {
        let patterns: Vec<GlobPattern> = patterns
            .iter()
            .map(|pattern| GlobPattern::parse(pattern).unwrap())
            .collect();
        GlobSet::compile(&patterns).unwrap()
    }

    fn matches(set: &GlobSet, path: &str) -> bool {
        set.is_match(&RepoPath::parse(path).unwrap())
    }

    #[test]
    fn patterns_follow_gitignore_syntax() {
        let globs = set(&[
            "*.snap",
            "crates/*/.sqlx/**",
            "src/lib/bindings.ts",
            "vendor/",
        ]);
        assert!(matches(&globs, "a/b/x.snap"));
        assert!(matches(&globs, "crates/lattice-desktop/.sqlx/query-1.json"));
        assert!(matches(&globs, "src/lib/bindings.ts"));
        assert!(!matches(&globs, "other/src/lib/bindings.ts.bak"));
        assert!(matches(&globs, "vendor/x/y.rs"));
        assert!(!matches(&globs, "crates/lattice-desktop/src/lib.rs"));
    }

    #[test]
    fn a_later_negation_wins() {
        let globs = set(&["*.lock", "!keep.lock"]);
        assert!(matches(&globs, "a.lock"));
        assert!(!matches(&globs, "keep.lock"));
    }

    #[test]
    fn no_patterns_match_nothing() {
        let globs = set(&[]);
        assert!(!matches(&globs, "anything.rs"));
    }

    #[test]
    fn a_list_of_only_negations_could_never_match_and_is_refused() {
        let only_negations = [glob("!keep.lock"), glob("!src/**")];
        assert!(matches!(
            GlobSet::compile(&only_negations),
            Err(AppError::InvalidInput(_))
        ));
        // With something to take files back from, a negation is fine; and no
        // patterns at all is no rule.
        assert!(GlobSet::compile(&[glob("*.lock"), glob("!keep.lock")]).is_ok());
        assert!(GlobSet::compile(&[]).is_ok());
    }

    #[test]
    fn a_pattern_that_starts_a_comment_is_refused_and_says_how_to_match_a_hash() {
        let Err(error) = GlobPattern::parse("#vendor") else {
            panic!("a comment line matches nothing and must be refused");
        };
        assert!(AppError::from(error).to_string().contains("\\#"));
        // Escaped, it is a name that starts with a hash.
        let escaped = set(&["\\#vendor"]);
        assert!(matches(&escaped, "#vendor"));
    }

    #[test]
    fn a_pattern_that_is_not_a_glob_is_refused_with_its_text() {
        let pattern = GlobPattern::parse("[z-a]").unwrap();
        let Err(AppError::InvalidInput(message)) = GlobSet::compile(&[pattern]) else {
            panic!("an inverted range must be refused");
        };
        assert!(message.contains("[z-a]"), "{message}");
    }
}
