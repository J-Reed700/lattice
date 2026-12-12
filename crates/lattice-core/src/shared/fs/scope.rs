//! The folder boundary every read of a chosen folder goes through.
//!
//! A scope is a canonical directory. Paths from the frontend and from the
//! model are relative to it; each is joined under the root and canonicalised
//! again, and anything that lands outside (a `..`, an absolute path, a symlink
//! pointing out) is refused before a byte is read.
//!
//! It sits here, below every feature, so each feature that reads a user's
//! folder (Explorer's listings, Review's worktree reads) draws the boundary
//! in the same place rather than keeping a copy of it.

use crate::shared::error::{AppError, Result};
use crate::shared::path_safety::reject_parent_components;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Scope {
    root: PathBuf,
}

/// A path inside a scope, in the three forms callers need.
#[derive(Debug, Clone)]
pub struct ScopedPath {
    /// Relative, `/`-separated, no leading `./`; `""` is the root.
    pub relative: String,
    /// The root joined with `relative`, before symlinks are followed. This is
    /// the path a walker sees, so ignore rules are matched against it.
    pub lexical: PathBuf,
    /// Where it really is; always inside the root.
    pub canonical: PathBuf,
}

impl ScopedPath {
    /// Opens the file at its real location for reading, so what is checked
    /// about it and what is read from it come from one handle and not from
    /// separate lookups of the path.
    ///
    /// Every link on the way was followed when the path was resolved, so a
    /// link at the last step was put there afterwards: on Unix it is refused,
    /// not followed out of the folder. A pipe or a device is opened without
    /// waiting for the other end, and is then told apart by its metadata. A
    /// folder opens like a file; the caller checks `metadata().is_file()`.
    pub fn open_file(&self) -> std::io::Result<std::fs::File> {
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Without it Windows cannot open a folder at all, and a folder
            // would be unreadable instead of not a file.
            const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
            options.custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
        }
        options.open(&self.canonical)
    }
}

impl Scope {
    /// Opens a scope at an existing directory, given as an absolute path.
    /// Whitespace around the path is ignored, as in a path typed or pasted by
    /// a person; a caller holding a real path uses [`Self::open_path`].
    pub fn open(root: &str) -> Result<Self> {
        Self::open_path(Path::new(root.trim()))
    }

    /// Like [`Self::open`], but the path is taken as it is: a folder whose name
    /// is not UTF-8, or ends in a space, opens as itself.
    pub fn open_path(root: &Path) -> Result<Self> {
        if root.as_os_str().is_empty() || !root.is_absolute() {
            return Err(AppError::InvalidInput(
                "Choose a folder by its full path.".to_string(),
            ));
        }
        let canonical = std::fs::canonicalize(root)
            .map_err(|_| AppError::NotFound(format!("Folder not found: {}", root.display())))?;
        if !canonical.is_dir() {
            return Err(AppError::InvalidInput(format!(
                "Not a folder: {}",
                canonical.display()
            )));
        }
        Ok(Self { root: canonical })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn root_string(&self) -> String {
        self.root.to_string_lossy().into_owned()
    }

    /// The folder's own name; the whole path for a filesystem root.
    pub fn name(&self) -> String {
        self.root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.root_string())
    }

    /// Resolves a relative path to an existing file or directory in the scope.
    /// Whitespace around the path is ignored, as a path typed or pasted by a
    /// person carries stray spaces; a caller whose paths are exact names (a
    /// repository's, which may end in a space) uses [`Self::resolve_exact`].
    pub fn resolve(&self, relative: &str) -> Result<ScopedPath> {
        self.resolve_within(relative, relative.trim())
    }

    /// Like [`Self::resolve`], but the path is taken as written: surrounding
    /// whitespace is part of a file's name, so `"notes.txt "` is not
    /// `"notes.txt"`.
    pub fn resolve_exact(&self, relative: &str) -> Result<ScopedPath> {
        self.resolve_within(relative, relative)
    }

    /// `shown` is the path as the caller wrote it, for messages; `path` is the
    /// path to resolve.
    fn resolve_within(&self, shown: &str, path: &str) -> Result<ScopedPath> {
        reject_parent_components(Path::new(path))
            .map_err(|reason| AppError::PermissionDenied(format!("A path {reason}: {shown}")))?;
        let mut parts: Vec<String> = Vec::new();
        for component in Path::new(path).components() {
            match component {
                Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
                Component::CurDir | Component::ParentDir => {}
                Component::RootDir | Component::Prefix(_) => {
                    return Err(AppError::PermissionDenied(format!(
                        "Paths are relative to the folder, not absolute: {shown}"
                    )))
                }
            }
        }
        let relative = parts.join("/");
        let lexical = parts
            .iter()
            .fold(self.root.clone(), |path, part| path.join(part));
        let canonical = std::fs::canonicalize(&lexical).map_err(|error| match error.kind() {
            // A folder on the way that cannot be searched is not a missing
            // file. It is not a refusal either: `PermissionDenied` here means
            // the path points outside the folder, and callers read it so.
            ErrorKind::PermissionDenied => AppError::Io {
                message: format!("{relative} can't be read: {error}"),
                kind: format!("{:?}", error.kind()),
            },
            _ => AppError::NotFound(format!("No such file or folder: {relative}")),
        })?;
        if !canonical.starts_with(&self.root) {
            return Err(AppError::PermissionDenied(format!(
                "{relative} points outside the folder"
            )));
        }
        Ok(ScopedPath {
            relative,
            lexical,
            canonical,
        })
    }

    /// The scope-relative form of a path a walker produced under the root, or
    /// `None` for one that is not under it. `strip_prefix` is only lexical, so
    /// a `..` after the root (`<root>/src/../../etc`) would pass for a path
    /// inside it; a walker never produces one, and it is refused here.
    pub fn relative_of(&self, path: &Path) -> Option<String> {
        let rest = path.strip_prefix(&self.root).ok()?;
        let parts: Option<Vec<_>> = rest
            .components()
            .map(|component| match component {
                Component::Normal(part) => Some(part.to_string_lossy()),
                _ => None,
            })
            .collect();
        Some(parts?.join("/"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::testing::links::{self, LinkKind};
    use tempfile::TempDir;

    /// A folder with a file at its top and another a level down.
    fn fixture() -> (TempDir, Scope) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("README.md"), b"# Demo\n").unwrap();
        std::fs::write(dir.path().join("src/main.rs"), b"fn main() {}\n").unwrap();
        let scope = Scope::open(dir.path().to_str().unwrap()).unwrap();
        (dir, scope)
    }

    /// The text of a refusal; any other error fails the test.
    fn refusal(error: AppError) -> String {
        match error {
            AppError::PermissionDenied(message) => message,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    /// A name that ends in a space is that name: `resolve` ignores stray
    /// whitespace around a typed path, `resolve_exact` does not.
    #[cfg(unix)]
    #[test]
    fn resolve_exact_keeps_the_whitespace_that_resolve_trims() {
        let (dir, scope) = fixture();
        std::fs::write(dir.path().join("padded "), b"x").unwrap();
        assert!(scope.resolve("README.md ").is_ok(), "resolve trims");
        assert!(matches!(
            scope.resolve_exact("README.md "),
            Err(AppError::NotFound(_))
        ));
        assert_eq!(
            scope.resolve_exact("README.md").unwrap().relative,
            "README.md"
        );
        assert_eq!(scope.resolve_exact("padded ").unwrap().relative, "padded ");
        assert!(matches!(
            scope.resolve("padded "),
            Err(AppError::NotFound(_))
        ));
        // The refusals are the same ones.
        assert!(matches!(
            scope.resolve_exact("src/../../etc"),
            Err(AppError::PermissionDenied(_))
        ));
    }

    #[test]
    fn a_parent_dir_component_is_refused() {
        let (_dir, scope) = fixture();
        let error = scope.resolve("src/../../etc/passwd").unwrap_err();
        assert!(matches!(error, AppError::PermissionDenied(_)), "{error:?}");
        assert!(scope.resolve("..").is_err());
    }

    #[test]
    fn a_nul_byte_in_a_path_is_refused_not_reported_missing() {
        let (_dir, scope) = fixture();
        let error = scope.resolve("src/main\0.rs").unwrap_err();
        assert!(matches!(error, AppError::PermissionDenied(_)), "{error:?}");
    }

    #[test]
    fn a_backslash_separated_parent_is_refused_on_every_platform() {
        let (_dir, scope) = fixture();
        let error = scope.resolve("src\\..\\..\\etc").unwrap_err();
        assert!(matches!(error, AppError::PermissionDenied(_)), "{error:?}");
    }

    #[cfg(windows)]
    #[test]
    fn a_dots_only_segment_is_refused_not_reported_missing_on_windows() {
        let (_dir, scope) = fixture();
        let error = scope.resolve("src/.../x").unwrap_err();
        assert!(matches!(error, AppError::PermissionDenied(_)), "{error:?}");
    }

    #[test]
    fn an_absolute_path_is_refused_even_inside_the_root() {
        let (_dir, scope) = fixture();
        let inside = scope.root().join("src/main.rs");
        let error = scope.resolve(inside.to_str().unwrap()).unwrap_err();
        assert!(matches!(error, AppError::PermissionDenied(_)), "{error:?}");
    }

    /// The refusals say what is wrong with the path, in words that fit any
    /// feature's folder: none of them names the feature that happened to ask.
    #[test]
    fn a_refusal_names_the_path_and_no_feature() {
        let (_dir, scope) = fixture();

        let parent = refusal(scope.resolve("src/../../etc").unwrap_err());
        assert_eq!(
            parent,
            "A path contains a parent-directory component: src/../../etc"
        );

        let inside = scope.root().join("README.md");
        let absolute = refusal(scope.resolve(inside.to_str().unwrap()).unwrap_err());
        assert_eq!(
            absolute,
            format!(
                "Paths are relative to the folder, not absolute: {}",
                inside.display()
            )
        );
    }

    fn a_link_pointing_out_of_the_root_is_refused(kind: LinkKind) {
        let (_dir, scope) = fixture();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.txt"), b"do not read").unwrap();
        if !links::link_dir(kind, outside.path(), &scope.root().join("escape")).unwrap() {
            return;
        }

        let error = scope.resolve("escape/secret.txt").unwrap_err();
        assert_eq!(
            refusal(error),
            "escape/secret.txt points outside the folder",
            "a {kind} out of the root must be refused"
        );
    }

    #[test]
    fn a_symlink_pointing_out_of_the_root_is_refused() {
        a_link_pointing_out_of_the_root_is_refused(LinkKind::Symlink);
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_pointing_out_of_the_root_is_refused() {
        a_link_pointing_out_of_the_root_is_refused(LinkKind::Junction);
    }

    fn a_link_staying_inside_the_root_resolves(kind: LinkKind) {
        let (_dir, scope) = fixture();
        if !links::link_dir(kind, &scope.root().join("src"), &scope.root().join("alias")).unwrap() {
            return;
        }
        let resolved = scope.resolve("alias/main.rs").unwrap();
        assert_eq!(resolved.relative, "alias/main.rs", "{kind}");
        assert!(resolved.canonical.starts_with(scope.root()), "{kind}");
    }

    #[test]
    fn a_symlink_staying_inside_the_root_resolves() {
        a_link_staying_inside_the_root_resolves(LinkKind::Symlink);
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_staying_inside_the_root_resolves() {
        a_link_staying_inside_the_root_resolves(LinkKind::Junction);
    }

    #[test]
    fn the_root_must_be_an_existing_absolute_directory() {
        let (_dir, scope) = fixture();
        assert!(Scope::open("relative/path").is_err());
        assert!(Scope::open("").is_err());
        assert!(Scope::open(scope.root().join("README.md").to_str().unwrap()).is_err());
        assert!(Scope::open(scope.root().join("missing").to_str().unwrap()).is_err());
    }

    #[test]
    fn a_path_resolves_in_all_three_forms() {
        let (_dir, scope) = fixture();

        let resolved = scope.resolve("./src//main.rs").unwrap();

        assert_eq!(resolved.relative, "src/main.rs");
        assert_eq!(resolved.lexical, scope.root().join("src").join("main.rs"));
        assert_eq!(resolved.canonical, resolved.lexical);
    }

    #[test]
    fn the_empty_path_is_the_root() {
        let (_dir, scope) = fixture();

        let resolved = scope.resolve("").unwrap();

        assert_eq!(resolved.relative, "");
        assert_eq!(resolved.lexical, scope.root());
        assert_eq!(resolved.canonical, scope.root());
    }

    #[test]
    fn a_path_that_does_not_exist_is_reported_missing() {
        let (_dir, scope) = fixture();
        let error = scope.resolve("src/gone.rs").unwrap_err();
        assert!(matches!(error, AppError::NotFound(_)), "{error:?}");
    }

    #[test]
    fn a_resolved_file_opens_and_a_folder_opens_to_be_told_apart() {
        let (_dir, scope) = fixture();

        let file = scope.resolve("src/main.rs").unwrap().open_file().unwrap();
        assert!(file.metadata().unwrap().is_file());

        let folder = scope.resolve("src").unwrap().open_file().unwrap();
        assert!(!folder.metadata().unwrap().is_file());
    }

    /// A link where a resolved file was is what a swap after resolving leaves
    /// behind: the open refuses it and does not follow it out of the folder.
    #[cfg(unix)]
    #[test]
    fn a_link_at_the_last_step_is_not_followed() {
        let (_dir, scope) = fixture();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.txt"), b"do not read").unwrap();
        let swapped = scope.root().join("swapped.txt");
        std::os::unix::fs::symlink(outside.path().join("secret.txt"), &swapped).unwrap();

        let resolved = ScopedPath {
            relative: "swapped.txt".to_string(),
            lexical: swapped.clone(),
            canonical: swapped,
        };

        assert!(resolved.open_file().is_err());
    }

    #[test]
    fn a_walkers_path_is_named_relative_to_the_root_or_not_at_all() {
        let (dir, scope) = fixture();

        assert_eq!(
            scope.relative_of(&scope.root().join("src").join("main.rs")),
            Some("src/main.rs".to_string())
        );
        assert_eq!(scope.relative_of(scope.root()), Some(String::new()));
        assert_eq!(scope.relative_of(dir.path().parent().unwrap()), None);
    }

    #[test]
    fn a_path_that_climbs_back_out_is_not_named_relative_to_the_root() {
        let (_dir, scope) = fixture();

        let climbing = scope.root().join("src").join("..").join("..").join("etc");

        assert_eq!(scope.relative_of(&climbing), None);
    }

    /// A folder that cannot be searched is not reported as a missing file, and
    /// is not the refusal that means "points outside the folder".
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_searched_is_not_reported_missing() {
        use std::os::unix::fs::PermissionsExt;

        let (dir, scope) = fixture();
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::write(locked.join("inside.txt"), b"x").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // The permission check is not enforced for the superuser.
        let enforced = std::fs::read_dir(&locked).is_err();

        let result = scope.resolve("locked/inside.txt");

        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        if enforced {
            let error = result.unwrap_err();
            assert!(
                matches!(&error, AppError::Io { message, kind }
                    if kind == "PermissionDenied" && message.starts_with("locked/inside.txt can't be read")),
                "{error:?}"
            );
        }
    }

    #[test]
    fn a_scope_opens_at_a_path_as_it_is_written() {
        let (dir, scope) = fixture();
        let padded = dir.path().join("padded ");
        std::fs::create_dir(&padded).unwrap();

        assert_eq!(Scope::open_path(scope.root()).unwrap().root(), scope.root());
        // `open` ignores the whitespace around a typed path; `open_path` keeps it as the name.
        assert_eq!(
            Scope::open(&format!("  {}  ", scope.root().display()))
                .unwrap()
                .root(),
            scope.root()
        );
        #[cfg(unix)]
        assert_eq!(
            Scope::open_path(&padded).unwrap().root(),
            padded.canonicalize().unwrap()
        );
        assert!(Scope::open_path(Path::new("relative/path")).is_err());
        assert!(Scope::open_path(Path::new("")).is_err());
    }

    #[test]
    fn a_scope_is_named_by_its_folder() {
        let (_dir, scope) = fixture();
        let inner = Scope::open(scope.root().join("src").to_str().unwrap()).unwrap();

        assert_eq!(inner.name(), "src");
        assert_eq!(inner.root_string(), inner.root().to_str().unwrap());
    }
}
