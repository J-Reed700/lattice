use super::validated_file::{
    PathSecurityValidator, ValidatedFile, ValidatedFileError, ValidationError,
};
use lattice_core::shared::error::AppError;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::{Arc, RwLock};

/// The server and share a Windows path is on, however it is spelled. Neither name
/// is case sensitive.
fn network_share(path: &Path) -> Option<(String, String)> {
    let Component::Prefix(prefix) = path.components().next()? else {
        return None;
    };
    match prefix.kind() {
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => Some((
            server.to_string_lossy().to_lowercase(),
            share.to_string_lossy().to_lowercase(),
        )),
        _ => None,
    }
}

/// Configuration for file access validation
///
/// Manages allowed root directories for secure file access.
/// All file operations on user-supplied paths must be validated
/// against these allowed roots.
pub struct FileAccessConfig {
    /// Allowed root directories (indexed folders, lattice directory)
    allowed_roots: Arc<RwLock<HashSet<PathBuf>>>,
}

impl FileAccessConfig {
    /// Creates a policy covering `allowed_roots`, canonicalizing existing paths so
    /// symlinks (such as `/var` -> `/private/var` on macOS) match consistently.
    pub fn new(allowed_roots: Vec<PathBuf>) -> Self {
        let canonical_roots = allowed_roots
            .into_iter()
            .map(|p| p.canonicalize().unwrap_or(p))
            .collect();

        Self {
            allowed_roots: Arc::new(RwLock::new(canonical_roots)),
        }
    }

    /// Validate path and open file (convenience method)
    ///
    /// This is the primary method for secure file access. It:
    /// 1. Validates path syntax (no traversal, null bytes, etc.)
    /// 2. Checks path is within allowed roots
    /// 3. Opens file atomically
    /// 4. Returns validated file handle
    pub fn open_file<P: AsRef<Path>>(&self, path: P) -> Result<ValidatedFile, AppError> {
        let path = path.as_ref();
        let display_path = path.display().to_string();

        // Validate path syntax and allowed-root scope BEFORE any filesystem
        // existence probe: on Windows an unvalidated UNC path (`\\attacker\share`)
        // would trigger an outbound SMB auth attempt leaking NTLMv2 hashes, and
        // on all platforms probing existence first creates an out-of-scope
        // existence oracle (`NotFound` vs `Security`).
        let validated_path = self.validate_path(path)?;

        // Only now that `validated_path` is proven in-scope, preserve the
        // public `NotFound` contract for missing files within allowed roots.
        match validated_path.try_exists() {
            Ok(false) => {
                return Err(AppError::NotFound(format!(
                    "File not found: {display_path}"
                )));
            }
            Ok(true) => {}
            Err(error) => {
                return Err(AppError::FileRead {
                    path: display_path,
                    reason: error.to_string(),
                });
            }
        }

        let roots = self
            .allowed_roots
            .read()
            .map_err(|e| AppError::InternalError(format!("Lock error: {}", e)))?;

        let roots_vec: Vec<PathBuf> = roots.iter().cloned().collect();

        ValidatedFile::open(&validated_path, &roots_vec).map_err(|error| match error {
            ValidatedFileError::Io(io_error) if io_error.kind() == std::io::ErrorKind::NotFound => {
                AppError::NotFound(format!("File not found: {display_path}"))
            }
            ValidatedFileError::Io(io_error) => AppError::FileRead {
                path: display_path,
                reason: io_error.to_string(),
            },
            other => AppError::Security(other.to_string()),
        })
    }

    /// Validate path against allowed roots (scope validation only).
    ///
    /// Ensures the path is within one of the allowed roots (prevents directory traversal).
    /// **Does NOT require the path to exist** (separates scope validation from existence checking).
    ///
    /// # Architectural Intent
    ///
    /// FileAccessConfig is the **Policy Layer** (what's allowed), not the **Enforcement Layer** (what exists).
    /// - This method checks: "Is this path within allowed scope?"
    /// - File storage layer checks: "Does this path exist?"
    ///
    /// Use this when you need to validate a path but not open the file yet.
    /// For example, checking if a path is allowed before passing to external tools.
    pub fn validate_path<P: AsRef<Path>>(&self, path: P) -> Result<PathBuf, AppError> {
        let path = path.as_ref();
        match PathSecurityValidator::validate(path) {
            // The user keeps a folder on this share. Any other is refused here,
            // before resolving the path would make Windows sign in to its server.
            Err(ValidationError::UncPath) if self.has_a_root_on_the_share_of(path) => {}
            checked => checked.map_err(|e| AppError::InvalidInput(e.to_string()))?,
        }

        // STRATEGY: Try to canonicalize (resolves symlinks, matches allowed_roots form).
        // If that fails (path doesn't exist), fall back to path normalization.
        // This allows validation of non-existent paths while maintaining symlink consistency.

        let resolved_path = if let Ok(canonical) = path.canonicalize() {
            canonical
        } else {
            // For non-existent paths, normalize lexically and canonicalize the parent
            // directory when present so macOS symlinks (`/var` -> `/private/var`) match
            // `allowed_roots`.
            let absolute = if path.is_absolute() {
                path.to_path_buf()
            } else {
                std::env::current_dir()
                    .map_err(|e| {
                        AppError::InvalidInput(format!("Cannot resolve relative path: {}", e))
                    })?
                    .join(path)
            };

            let mut normalized_components = Vec::new();
            for component in absolute.components() {
                match component {
                    Component::ParentDir => {
                        normalized_components.pop();
                    }
                    Component::CurDir => {}
                    _ => {
                        normalized_components.push(component);
                    }
                }
            }
            let normalized: PathBuf = normalized_components.iter().collect();

            if let Some(parent) = normalized.parent() {
                if let Ok(canonical_parent) = parent.canonicalize() {
                    if let Some(filename) = normalized.file_name() {
                        canonical_parent.join(filename)
                    } else {
                        normalized
                    }
                } else {
                    normalized
                }
            } else {
                // No parent (root path?), use normalized
                normalized
            }
        };

        if self.is_allowed(&resolved_path) {
            Ok(resolved_path)
        } else {
            Err(AppError::Security(
                "File access denied: path not in allowed directories".to_string(),
            ))
        }
    }

    fn has_a_root_on_the_share_of(&self, path: &Path) -> bool {
        let Some(wanted) = network_share(path) else {
            return false;
        };
        self.allowed_roots.read().is_ok_and(|roots| {
            roots
                .iter()
                .any(|root| network_share(root).as_ref() == Some(&wanted))
        })
    }

    /// Check if path is within allowed roots
    fn is_allowed(&self, path: &Path) -> bool {
        let roots = self.allowed_roots.read().ok();

        if let Some(roots) = roots {
            roots.iter().any(|root| path.starts_with(root))
        } else {
            false
        }
    }

    /// Add new allowed root (for dynamic directory indexing)
    ///
    /// Call this when user indexes a new directory to add it to allowed roots.
    pub fn add_allowed_root(&self, root: PathBuf) -> Result<(), AppError> {
        let mut roots = self
            .allowed_roots
            .write()
            .map_err(|e| AppError::InternalError(format!("Lock error: {}", e)))?;

        // Canonicalize root before adding
        let canonical = root.canonicalize().map_err(|e| AppError::FileNotFound {
            path: format!("Invalid root: {}", e),
        })?;

        roots.insert(canonical);
        Ok(())
    }

    /// Replace the entire allowed-roots set atomically.
    ///
    /// Use when recomputing policy from settings — adding the new roots and
    /// removing the stale ones separately would leave a window in which a
    /// just-unindexed directory is still readable, and would let roots from a
    /// previous vault accumulate for the life of the process.
    ///
    /// Roots that cannot be canonicalized (not yet created, unmounted volume,
    /// cloud placeholder) are skipped with a warning rather than failing the
    /// whole update — a single bad entry in settings must not leave the app
    /// with no readable roots at all.
    pub fn set_allowed_roots(&self, roots: Vec<PathBuf>) -> Result<(), AppError> {
        let mut resolved = std::collections::HashSet::new();

        for root in roots {
            match root.canonicalize() {
                Ok(canonical) => {
                    resolved.insert(canonical);
                }
                Err(e) => {
                    tracing::warn!(
                        root = %root.display(),
                        error = %e,
                        "skipping unreadable allowed root"
                    );
                }
            }
        }

        let mut guard = self
            .allowed_roots
            .write()
            .map_err(|e| AppError::InternalError(format!("Lock error: {}", e)))?;
        *guard = resolved;
        Ok(())
    }

    /// Remove allowed root
    ///
    /// Call this when user removes an indexed directory.
    pub fn remove_allowed_root(&self, root: &Path) -> Result<(), AppError> {
        let mut roots = self
            .allowed_roots
            .write()
            .map_err(|e| AppError::InternalError(format!("Lock error: {}", e)))?;

        let canonical = root.canonicalize().map_err(|e| AppError::FileNotFound {
            path: format!("Invalid root: {}", e),
        })?;

        roots.remove(&canonical);
        Ok(())
    }

    /// Get list of allowed roots (for debugging/UI display)
    pub fn get_allowed_roots(&self) -> Result<Vec<PathBuf>, AppError> {
        let roots = self
            .allowed_roots
            .read()
            .map_err(|e| AppError::InternalError(format!("Lock error: {}", e)))?;

        Ok(roots.iter().cloned().collect())
    }

    /// Clone configuration (creates new Arc reference)
    pub fn clone_config(&self) -> Self {
        Self {
            allowed_roots: Arc::clone(&self.allowed_roots),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    #[cfg(windows)]
    fn a_path_on_a_network_share_needs_a_folder_the_user_keeps_there() {
        // Built directly: resolving a made-up server would wait on the network.
        let config = FileAccessConfig {
            allowed_roots: Arc::new(RwLock::new(HashSet::from([PathBuf::from(
                r"\\?\UNC\nas\Notes\vault",
            )]))),
        };
        for (path, known) in [
            (r"\\NAS\notes\vault\a.md", true),
            (r"\\?\UNC\nas\Notes\vault\a.md", true),
            (r"\\nas\other\a.md", false),
            (r"\\elsewhere\Notes\vault\a.md", false),
        ] {
            assert_eq!(
                config.has_a_root_on_the_share_of(Path::new(path)),
                known,
                "{path}"
            );
        }
        assert!(matches!(
            config.validate_path(r"\\elsewhere\Notes\vault\a.md"),
            Err(AppError::InvalidInput(_))
        ));
    }

    #[test]
    fn test_create_config() {
        let temp = TempDir::new().unwrap();
        let config = FileAccessConfig::new(vec![temp.path().to_path_buf()]);

        let roots = config.get_allowed_roots().unwrap();
        assert_eq!(roots.len(), 1);
    }

    #[test]
    fn test_open_file_in_allowed_root() {
        let temp = TempDir::new().unwrap();
        let test_file = temp.path().join("test.txt");
        fs::write(&test_file, "content").unwrap();

        let config = FileAccessConfig::new(vec![temp.path().to_path_buf()]);
        let mut validated = config.open_file(&test_file).unwrap();

        let content = validated.read_to_string().unwrap();
        assert_eq!(content, "content");
    }

    #[test]
    fn test_open_file_outside_allowed_root() {
        let temp = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let config = FileAccessConfig::new(vec![temp.path().to_path_buf()]);

        // The property under test: a file that exists but sits outside every
        // allowed root is refused as a *security* denial, not merely reported
        // as missing. `open_file` probes existence first, so the hostile path
        // has to really exist or the assertion silently degrades into
        // AppError::NotFound — which is exactly what `/etc/passwd` did here on
        // Windows, where it resolves to a non-existent `C:\etc\passwd`. A
        // second temp directory exists on every platform and is outside the
        // allowed root.
        let outside_file = outside.path().join("secret.txt");
        fs::write(&outside_file, "secret").unwrap();

        let result = config.open_file(&outside_file);

        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), AppError::Security(_)));

        // Non-existent paths outside allowed roots must ALSO return Security
        // (not NotFound), closing the filesystem existence oracle.
        let missing_outside = outside.path().join("does-not-exist.txt");
        assert!(matches!(
            config.open_file(&missing_outside),
            Err(AppError::Security(_))
        ));

        // Missing files strictly INSIDE an allowed root still report NotFound.
        let missing_inside = temp.path().join("does-not-exist.txt");
        assert!(matches!(
            config.open_file(&missing_inside),
            Err(AppError::NotFound(_))
        ));
    }

    #[test]
    fn test_validate_path() {
        let temp = TempDir::new().unwrap();
        let test_file = temp.path().join("test.txt");
        fs::write(&test_file, "content").unwrap();

        // Need to canonicalize temp path and add it to config
        let canonical_temp = temp.path().canonicalize().unwrap();
        let config = FileAccessConfig::new(vec![canonical_temp.clone()]);

        let validated_path = config.validate_path(&test_file).unwrap();

        assert!(validated_path.is_absolute());
        assert!(validated_path.starts_with(&canonical_temp));
    }

    #[test]
    fn test_add_allowed_root() {
        let temp1 = TempDir::new().unwrap();
        let temp2 = TempDir::new().unwrap();

        let config = FileAccessConfig::new(vec![temp1.path().to_path_buf()]);

        // Initially only temp1 allowed
        let roots = config.get_allowed_roots().unwrap();
        assert_eq!(roots.len(), 1);

        config.add_allowed_root(temp2.path().to_path_buf()).unwrap();

        let roots = config.get_allowed_roots().unwrap();
        assert_eq!(roots.len(), 2);

        // Can now access files in temp2
        let test_file = temp2.path().join("test.txt");
        fs::write(&test_file, "content").unwrap();

        let result = config.open_file(&test_file);
        assert!(result.is_ok());
    }

    #[test]
    fn test_remove_allowed_root() {
        let temp = TempDir::new().unwrap();
        let test_file = temp.path().join("test.txt");
        fs::write(&test_file, "content").unwrap();

        // Canonicalize temp path
        let canonical_temp = temp.path().canonicalize().unwrap();
        let config = FileAccessConfig::new(vec![canonical_temp.clone()]);

        // Initially can access
        assert!(config.open_file(&test_file).is_ok());

        config.remove_allowed_root(&canonical_temp).unwrap();

        // Now cannot access
        let result = config.open_file(&test_file);
        assert!(result.is_err());
    }

    #[test]
    fn test_relative_path_in_constructor() {
        // Non-canonical constructor paths are canonicalized.
        // This tests the fix for the canonicalization mismatch bug
        let temp = TempDir::new().unwrap();
        let test_file = temp.path().join("test.txt");
        fs::write(&test_file, "content").unwrap();

        // CRITICAL: Pass NON-CANONICAL path to constructor (temp.path() may contain symlinks)
        // The fix should canonicalize this internally
        let config = FileAccessConfig::new(vec![temp.path().to_path_buf()]);

        let result = config.open_file(&test_file);
        assert!(
            result.is_ok(),
            "Should be able to access file when constructor receives non-canonical root"
        );
    }
}
