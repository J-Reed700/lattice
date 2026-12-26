//! Confining a caller-supplied path to a directory we control.
//!
//! Several Tauri commands accept a filesystem path from the webview. Rejecting
//! `..` components is not sufficient on its own, for three reasons that have
//! each produced a real bug in this codebase:
//!
//! 1. An **absolute** path contains no `..` at all, so a `..`-only filter lets
//!    `/Users/me/Library/LaunchAgents/x.plist` straight through.
//! 2. `Path::join` **discards the base** when the joined component is
//!    absolute, so building `root.join(user_input)` silently escapes the root.
//! 3. A **symlink** inside the root can point anywhere, so the check has to
//!    happen after resolution, not on the lexical path.
//!
//! `confine_to_root` handles all three. It resolves as much of the path as
//! exists (a destination file usually does not yet), then requires the result
//! to sit under the canonicalized root.

use std::path::{Path, PathBuf};

use crate::shared::error::AppError;
use crate::shared::path_safety::reject_parent_components;

/// Resolve `candidate` and require the result to live under `root`.
///
/// `root` must exist; it is canonicalized so that a symlinked or
/// non-normalized root still compares correctly. `candidate` need not exist —
/// its nearest existing ancestor is canonicalized and the remaining components
/// appended — which is the normal case for a download destination or an
/// export target.
///
/// # Errors
///
/// - `AppError::Security` if the resolved path escapes `root`
/// - `AppError::Security` if `candidate` has a parent component or a NUL byte
/// - `AppError::FileSystem` if `root` cannot be canonicalized
pub fn confine_to_root(root: &Path, candidate: &Path) -> Result<PathBuf, AppError> {
    reject_parent_components(candidate)
        .map_err(|reason| AppError::Security(format!("Path {reason}: {}", candidate.display())))?;

    let canonical_root = root.canonicalize().map_err(|e| {
        AppError::FileSystem(format!(
            "Cannot resolve allowed root {}: {}",
            root.display(),
            e
        ))
    })?;

    let resolved = resolve_against_existing_ancestor(candidate)?;

    if !resolved.starts_with(&canonical_root) {
        return Err(AppError::Security(format!(
            "Path escapes the allowed directory: {} is not inside {}",
            resolved.display(),
            canonical_root.display()
        )));
    }

    Ok(resolved)
}

/// Canonicalize the deepest existing ancestor of `path` and re-append the
/// components that don't exist yet.
///
/// Canonicalizing the whole path fails when the leaf is missing, and
/// canonicalizing nothing leaves symlinks unresolved — this does the useful
/// part of both.
pub fn resolve_against_existing_ancestor(path: &Path) -> Result<PathBuf, AppError> {
    if let Ok(canonical) = path.canonicalize() {
        return Ok(canonical);
    }

    let mut missing = Vec::new();
    let mut cursor = path;

    loop {
        // Reject dangling symlinks: if `cursor` itself exists as a symlink
        // whose target does not exist, canonicalize() fails with NotFound and
        // walking to parent would wrongly treat the symlink leaf as a new file
        // inside root, letting a subsequent O_CREAT follow the symlink out.
        if let Ok(meta) = std::fs::symlink_metadata(cursor) {
            if meta.file_type().is_symlink() {
                return Err(AppError::Security(format!(
                    "Refusing to traverse dangling symlink: {}",
                    cursor.display()
                )));
            }
        }

        match cursor.parent() {
            Some(parent) => {
                let name = cursor.file_name().ok_or_else(|| {
                    AppError::Security(format!("Path has no file name: {}", path.display()))
                })?;
                missing.push(name.to_os_string());

                if let Ok(canonical_parent) = parent.canonicalize() {
                    let mut resolved = canonical_parent;
                    for component in missing.iter().rev() {
                        resolved.push(component);
                    }
                    return Ok(resolved);
                }

                cursor = parent;
            }
            None => {
                return Err(AppError::Security(format!(
                    "Cannot resolve any part of path: {}",
                    path.display()
                )));
            }
        }
    }
}

/// Resolves `path` for comparison with the protected places, propagating
/// `AppError::Security` from dangling symlinks or parent traversals rather than
/// falling back to the raw unnormalized path.
fn resolve_for_policy(path: &Path) -> Result<PathBuf, AppError> {
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(AppError::Security(format!(
            "Path traversal component is not allowed: {}",
            path.display()
        )));
    }
    match resolve_against_existing_ancestor(path) {
        Ok(resolved) => Ok(one_spelling(resolved)),
        Err(err @ AppError::Security(_)) => Err(err),
        Err(_) => Ok(one_spelling(path.to_path_buf())),
    }
}

/// macOS shows its writable volume twice: `/Users/me` is also
/// `/System/Volumes/Data/Users/me`, and resolving a path keeps whichever was
/// given. The short spelling is the one compared.
fn one_spelling(path: PathBuf) -> PathBuf {
    if cfg!(target_os = "macos") {
        if let Ok(inside) = path.strip_prefix("/System/Volumes/Data") {
            return Path::new("/").join(inside);
        }
    }
    path
}

/// A protected place as [`resolve_for_policy`] would spell it.
fn protected(place: PathBuf) -> PathBuf {
    one_spelling(resolve_against_existing_ancestor(&place).unwrap_or(place))
}

#[cfg(unix)]
const SYSTEM_DIRS: &[&str] = &["/etc", "/private/etc", "/proc", "/sys", "/dev", "/System"];
#[cfg(not(unix))]
const SYSTEM_DIRS: &[&str] = &[];

fn credential_dirs() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    [
        ".ssh",
        ".gnupg",
        ".aws",
        ".kube",
        ".docker",
        ".azure",
        ".config/gcloud",
        "Library/Keychains",
    ]
    .iter()
    .map(|relative| protected(home.join(relative)))
    .collect()
}

/// Rejects files or directories inside sensitive OS system areas, credential
/// stores (`~/.ssh`, `~/.gnupg`, `~/.aws`, etc.), or Lattice's own `app_data_dir`
/// (`lattice.db`, `backup/master.key`, `settings.json`).
pub fn reject_sensitive_path(path: &Path, app_data_dir: Option<&Path>) -> Result<(), AppError> {
    let resolved = resolve_for_policy(path)?;

    if let Some(data_dir) = app_data_dir {
        if resolved.starts_with(protected(data_dir.to_path_buf())) {
            return Err(AppError::Security(
                "Access to Lattice's internal application data directory is denied".to_string(),
            ));
        }
    }

    if SYSTEM_DIRS.iter().any(|dir| resolved.starts_with(dir)) {
        return Err(AppError::Security(format!(
            "Access to sensitive system directory is denied: {}",
            resolved.display()
        )));
    }

    #[cfg(windows)]
    {
        let lower = resolved.to_string_lossy().to_ascii_lowercase();
        for blocked in ["c:\\windows", "\\\\?\\c:\\windows"] {
            if lower == blocked || lower.starts_with(&format!("{blocked}\\")) {
                return Err(AppError::Security(format!(
                    "Access to sensitive system directory is denied: {}",
                    resolved.display()
                )));
            }
        }
    }

    if credential_dirs()
        .iter()
        .any(|dir| resolved.starts_with(dir))
    {
        return Err(AppError::Security(format!(
            "Access to sensitive credential directory is denied: {}",
            resolved.display()
        )));
    }

    Ok(())
}

/// Rejects a folder that is itself sensitive, or that holds a sensitive place
/// (the home folder, a credential or system directory, `app_data_dir`), from
/// being registered as a watched, indexed, or Explorer root: opening a folder
/// opens everything below it.
pub fn reject_sensitive_root(path: &Path, app_data_dir: Option<&Path>) -> Result<(), AppError> {
    reject_sensitive_path(path, app_data_dir)?;

    let resolved = resolve_for_policy(path)?;

    if resolved.parent().is_none() {
        return Err(AppError::Security(
            "Filesystem root cannot be registered as a workspace or watch folder".to_string(),
        ));
    }

    #[cfg(unix)]
    {
        for exact_blocked in ["/usr", "/bin", "/sbin", "/var", "/private/var"] {
            if resolved == Path::new(exact_blocked) {
                return Err(AppError::Security(format!(
                    "System directory cannot be registered as a workspace or watch folder: {}",
                    resolved.display()
                )));
            }
        }
    }

    let holds_a_sensitive_place = SYSTEM_DIRS
        .iter()
        .map(PathBuf::from)
        .chain(credential_dirs())
        .chain(dirs::home_dir().map(protected))
        .chain(app_data_dir.map(|dir| protected(dir.to_path_buf())))
        .any(|place| place.starts_with(&resolved));
    if holds_a_sensitive_place {
        return Err(AppError::Security(format!(
            "{} holds your home folder, credentials, system files or Lattice's own data and cannot be registered as a workspace or watch folder; pick a folder inside it instead",
            resolved.display()
        )));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::testing::links::{self, LinkKind};
    use tempfile::tempdir;

    #[test]
    fn allows_a_path_inside_the_root() {
        let root = tempdir().unwrap();
        let candidate = root.path().join("models").join("a.gguf");
        let confined = confine_to_root(root.path(), &candidate).expect("should be allowed");
        assert!(confined.starts_with(root.path().canonicalize().unwrap()));
    }

    #[test]
    fn allows_a_nonexistent_leaf() {
        // Download destinations don't exist yet; that must not be an error.
        let root = tempdir().unwrap();
        let candidate = root.path().join("deep").join("not").join("there.bin");
        assert!(confine_to_root(root.path(), &candidate).is_ok());
    }

    #[test]
    fn rejects_an_absolute_path_outside_the_root() {
        // The LaunchAgents case: no `..` anywhere, so a `..`-only filter
        // would have accepted this.
        let root = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let candidate = outside.path().join("com.evil.plist");
        assert!(confine_to_root(root.path(), &candidate).is_err());
    }

    #[test]
    fn rejects_parent_traversal() {
        let root = tempdir().unwrap();
        let candidate = root.path().join("..").join("escaped.bin");
        assert!(confine_to_root(root.path(), &candidate).is_err());
    }

    #[test]
    fn rejects_a_nul_byte() {
        let root = tempdir().unwrap();
        let candidate = root.path().join("a\0b");
        assert!(confine_to_root(root.path(), &candidate).is_err());
    }

    #[test]
    fn rejects_a_backslash_separated_parent_on_every_platform() {
        let root = tempdir().unwrap();
        let candidate = root.path().join("a\\..\\..\\b");
        assert!(confine_to_root(root.path(), &candidate).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn rejects_a_dots_only_segment_on_windows() {
        let root = tempdir().unwrap();
        let candidate = root.path().join("...").join("x");
        assert!(confine_to_root(root.path(), &candidate).is_err());
    }

    fn link_cannot_leave_the_root(kind: LinkKind) {
        let root = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let link = root.path().join("escape");
        if !links::link_dir(kind, outside.path(), &link).unwrap() {
            return;
        }

        let candidate = link.join("payload.bin");
        assert!(
            confine_to_root(root.path(), &candidate).is_err(),
            "a {kind} to a directory must not be a way out of the root"
        );
    }

    #[test]
    fn rejects_a_symlink_pointing_outside_the_root() {
        link_cannot_leave_the_root(LinkKind::Symlink);
    }

    #[cfg(windows)]
    #[test]
    fn rejects_a_junction_pointing_outside_the_root() {
        link_cannot_leave_the_root(LinkKind::Junction);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_a_dangling_symlink_pointing_outside_the_root() {
        let root = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let dangling_target = outside.path().join("does-not-exist.txt");
        let link = root.path().join("dangling-escape");
        std::os::unix::fs::symlink(&dangling_target, &link).unwrap();

        assert!(
            confine_to_root(root.path(), &link).is_err(),
            "a dangling symlink pointing outside the root must be rejected"
        );
    }

    #[test]
    fn reject_sensitive_path_blocks_system_and_app_data_locations() {
        let app_data = tempdir().unwrap();
        let user_dir = tempdir().unwrap();
        let user_file = user_dir.path().join("notes.md");
        std::fs::write(&user_file, "hello").unwrap();

        assert!(reject_sensitive_path(&user_file, Some(app_data.path())).is_ok());
        assert!(
            reject_sensitive_path(&app_data.path().join("lattice.db"), Some(app_data.path()))
                .is_err()
        );

        #[cfg(unix)]
        {
            assert!(reject_sensitive_root(Path::new("/"), Some(app_data.path())).is_err());
            assert!(reject_sensitive_path(Path::new("/etc/hosts"), Some(app_data.path())).is_err());
            // Dangling symlink pointing into a sensitive location must fail closed.
            let dangling = user_dir.path().join("dangling-etc");
            std::os::unix::fs::symlink(Path::new("/etc/nonexistent-secret"), &dangling).unwrap();
            assert!(reject_sensitive_path(&dangling, Some(app_data.path())).is_err());
            // Non-existent path containing `..` traversal must fail closed.
            assert!(reject_sensitive_path(
                &user_dir.path().join("missing/../../etc/passwd"),
                Some(app_data.path())
            )
            .is_err());
        }
        if let Some(home) = dirs::home_dir() {
            assert!(reject_sensitive_root(&home, Some(app_data.path())).is_err());
            assert!(reject_sensitive_path(
                &home.join(".ssh").join("id_ed25519"),
                Some(app_data.path())
            )
            .is_err());
            assert!(reject_sensitive_path(
                &home.join(".aws").join("credentials"),
                Some(app_data.path())
            )
            .is_err());
        }
    }

    #[test]
    fn a_root_that_holds_a_sensitive_place_is_refused() {
        let outer = tempdir().unwrap();
        let app_data = outer.path().join("support").join("lattice");
        std::fs::create_dir_all(&app_data).unwrap();
        let sibling = outer.path().join("notes");
        std::fs::create_dir_all(&sibling).unwrap();

        assert!(reject_sensitive_root(outer.path(), Some(&app_data)).is_err());
        assert!(reject_sensitive_root(&outer.path().join("support"), Some(&app_data)).is_err());
        assert!(reject_sensitive_root(&sibling, Some(&app_data)).is_ok());

        if let Some(home) = dirs::home_dir() {
            for ancestor in home.ancestors() {
                assert!(
                    reject_sensitive_root(ancestor, None).is_err(),
                    "{} holds the home folder",
                    ancestor.display()
                );
            }
            assert!(reject_sensitive_root(&home.join("Library"), None).is_err());
            assert!(reject_sensitive_root(&home.join("lattice-notes"), None).is_ok());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_long_spelling_of_the_data_volume_is_no_way_round() {
        let Some(home) = dirs::home_dir() else { return };
        let long = Path::new("/System/Volumes/Data").join(home.strip_prefix("/").unwrap());
        assert!(reject_sensitive_root(&long, None).is_err());
        assert!(reject_sensitive_path(&long.join(".ssh/id_ed25519"), None).is_err());
        assert!(reject_sensitive_root(Path::new("/System/Volumes/Data"), None).is_err());
        assert!(reject_sensitive_root(Path::new("/System/Library"), None).is_err());
    }
}
