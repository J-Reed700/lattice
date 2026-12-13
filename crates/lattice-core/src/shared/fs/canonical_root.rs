//! Canonicalized folder/repository root key.

use std::borrow::Borrow;
use std::fmt;
use std::path::Path;

/// A canonicalized, displayable root path used as a stable key for caches,
/// settings, and persisted records.
///
/// Separates resolved root keys from raw user-supplied paths (which may name
/// a subdirectory, carry surrounding whitespace, or pass through a symlink
/// such as `/tmp` -> `/private/tmp`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CanonicalRoot(String);

impl CanonicalRoot {
    /// Wraps a path that has already been canonicalized by the filesystem or
    /// repository opener.
    pub fn from_canonical_path(path: &Path) -> Self {
        Self(path.to_string_lossy().into_owned())
    }

    /// Wraps a trimmed raw path when a folder can no longer be opened (e.g.
    /// deleted or moved), so persisted records under that spelling can still
    /// be listed.
    pub fn from_raw_fallback(path: &str) -> Self {
        Self(path.trim().to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn as_path(&self) -> &Path {
        Path::new(&self.0)
    }

    /// The folder's own name, or the full path when it has no file-name
    /// component (such as a filesystem root).
    pub fn display_name(&self) -> String {
        self.as_path().file_name().map_or_else(
            || self.0.clone(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

impl AsRef<str> for CanonicalRoot {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<Path> for CanonicalRoot {
    fn as_ref(&self) -> &Path {
        self.as_path()
    }
}

impl Borrow<str> for CanonicalRoot {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for CanonicalRoot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn wraps_canonical_path_and_extracts_display_name() {
        let root = CanonicalRoot::from_canonical_path(Path::new("/Users/dev/lattice"));
        assert_eq!(root.as_str(), "/Users/dev/lattice");
        assert_eq!(root.as_path(), Path::new("/Users/dev/lattice"));
        assert_eq!(root.display_name(), "lattice");
        assert_eq!(root.to_string(), "/Users/dev/lattice");
    }

    #[test]
    fn root_without_file_name_falls_back_to_full_path() {
        let root = CanonicalRoot::from_canonical_path(Path::new("/"));
        assert_eq!(root.display_name(), "/");
    }

    #[test]
    fn raw_fallback_trims_surrounding_whitespace() {
        let root = CanonicalRoot::from_raw_fallback("  /tmp/gone-repo \n");
        assert_eq!(root.as_str(), "/tmp/gone-repo");
        assert_eq!(root.into_string(), "/tmp/gone-repo");
    }

    #[test]
    fn borrow_str_enables_zero_allocation_map_lookups() {
        let mut map = HashMap::new();
        map.insert(CanonicalRoot::from_canonical_path(Path::new("/repo/a")), 42);
        assert_eq!(map.get("/repo/a"), Some(&42));
    }
}
