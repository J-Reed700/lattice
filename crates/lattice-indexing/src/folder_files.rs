//! Which files under a folder belong in the library: the user's file types and
//! exclude patterns, and the folders an import never enters.

use std::path::{Path, PathBuf};

use lattice_core::shared::error::{AppError, Result};

/// The files a folder contributes to the library.
pub struct FolderFiles {
    root: PathBuf,
    recursive: bool,
    /// File types to take; every type when `None`.
    extensions: Option<Vec<String>>,
    excluded: Vec<ExcludePattern>,
    /// Folders inside `root` whose files reach the library another way, or
    /// are the library.
    left_out: Vec<PathBuf>,
}

impl FolderFiles {
    pub fn new(
        root: PathBuf,
        recursive: bool,
        extensions: Option<Vec<String>>,
        exclude_patterns: &[String],
    ) -> Self {
        Self {
            root,
            recursive,
            extensions,
            excluded: exclude_patterns
                .iter()
                .filter_map(|raw| ExcludePattern::parse(raw))
                .collect(),
            left_out: Vec::new(),
        }
    }

    /// Take nothing from inside `folders`.
    #[must_use]
    pub fn leaving_out(mut self, folders: Vec<PathBuf>) -> Self {
        self.left_out = folders;
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// # Errors
    ///
    /// `NotFound` when the folder is gone, or is not a folder.
    pub fn check_present(&self) -> Result<()> {
        // repository-barrier-allow: indexing walks the user-provided directory resource.
        if !self.root.is_dir() {
            return Err(AppError::NotFound(format!(
                "Directory not found: {}",
                self.root.display()
            )));
        }
        Ok(())
    }

    /// Every file the folder contributes.
    pub fn all(&self) -> Result<Vec<PathBuf>> {
        self.check_present()?;
        Ok(self.walk(&self.root))
    }

    /// The files the folder contributes at or under `path`: none when it is
    /// outside the folder, gone, a link, or inside something left out.
    pub fn at(&self, path: &Path) -> Vec<PathBuf> {
        if path == self.root {
            return self.walk(path);
        }
        let Ok(inside) = path.strip_prefix(&self.root) else {
            return Vec::new();
        };
        if !self.recursive && inside.components().count() > 1 {
            return Vec::new();
        }
        let mut folder = self.root.clone();
        for part in inside.parent().into_iter().flat_map(Path::components) {
            folder.push(part);
            let is_real_dir = folder
                .symlink_metadata()
                .is_ok_and(|meta| !meta.is_symlink() && meta.is_dir());
            if !is_real_dir || !self.takes(&folder, true) {
                return Vec::new();
            }
        }
        match path.symlink_metadata() {
            Ok(found) if !found.is_symlink() => self.walk(path),
            _ => Vec::new(),
        }
    }

    /// Symlinks are not followed, so a link back to a parent folder cannot loop
    /// the walk. A folder that cannot be read is logged and skipped rather than
    /// aborting the import before anything was indexed.
    fn walk(&self, start: &Path) -> Vec<PathBuf> {
        let above = start
            .strip_prefix(&self.root)
            .map_or(0, |inside| inside.components().count());
        let walker = walkdir::WalkDir::new(start)
            .follow_links(false)
            .max_depth(if self.recursive {
                usize::MAX
            } else {
                1_usize.saturating_sub(above)
            })
            .into_iter()
            .filter_entry(|entry| {
                entry.path() == self.root || self.takes(entry.path(), entry.file_type().is_dir())
            });

        let mut files = Vec::new();
        for entry in walker {
            match entry {
                Ok(entry) => {
                    if entry.file_type().is_file() && self.takes_type_of(entry.path()) {
                        files.push(entry.into_path());
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        path = ?error.path(),
                        %error,
                        "Skipping a folder the import cannot read"
                    );
                }
            }
        }
        files
    }

    /// Whether an entry of the folder is taken, judged by its own name and
    /// path; its parents are judged on their own.
    fn takes(&self, path: &Path, is_folder: bool) -> bool {
        // A name that is not Unicode matches no pattern, and is taken.
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return true;
        };
        if is_skipped_name(name) || self.left_out.iter().any(|folder| folder == path) {
            return false;
        }
        if self.excluded.is_empty() {
            return true;
        }
        let Ok(inside) = path.strip_prefix(&self.root) else {
            return false;
        };
        let inside = inside
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        !self
            .excluded
            .iter()
            .any(|pattern| pattern.matches(&inside, name, is_folder))
    }

    fn takes_type_of(&self, path: &Path) -> bool {
        let Some(wanted) = &self.extensions else {
            return true;
        };
        path.extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                wanted
                    .iter()
                    .any(|want| want.eq_ignore_ascii_case(extension))
            })
    }
}

/// Folders an import never descends into: hidden folders (`.git`, `.Trash`,
/// editor state) and dependency or cache trees that hold thousands of files
/// nobody means to put in their library.
const SKIPPED_FOLDERS: &[&str] = &["node_modules", "__pycache__"];

/// Hidden names, those folders, and the `~$` files Office keeps beside a
/// document while it is open.
fn is_skipped_name(name: &str) -> bool {
    name.starts_with('.') || name.starts_with("~$") || SKIPPED_FOLDERS.contains(&name)
}

/// Whether all of `text` matches `pattern`, where `*` is any run of characters
/// and `?` any one.
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut at, mut read) = (0, 0);
    // The last `*`, and where the text after what it covers begins.
    let mut star: Option<(usize, usize)> = None;

    while let Some(&letter) = text.get(read) {
        match pattern.get(at) {
            Some('*') => {
                star = Some((at, read));
                at += 1;
            }
            Some(&wanted) if wanted == '?' || wanted == letter => {
                at += 1;
                read += 1;
            }
            _ => {
                let Some((star_at, covered)) = star else {
                    return false;
                };
                // Let the `*` cover one more character and try again.
                star = Some((star_at, covered + 1));
                at = star_at + 1;
                read = covered + 1;
            }
        }
    }
    pattern.iter().skip(at).all(|rest| *rest == '*')
}

/// One exclude pattern as the user wrote it. One with a `/` before its end is
/// matched against the path inside the imported folder, any other against a file
/// or folder name at any depth.
struct ExcludePattern {
    text: String,
    whole_path: bool,
    /// Written with a `/` at the end, which names folders and never a file.
    folders_only: bool,
}

impl ExcludePattern {
    fn parse(raw: &str) -> Option<Self> {
        // Windows spells paths with `\`, and people write patterns the same way.
        let written = raw.trim().replace('\\', "/");
        let named = written.trim_end_matches('/');
        // `./x` and `/x` both mean `x` at the top of the imported folder.
        let text = named.strip_prefix("./").unwrap_or(named);
        let text = text.trim_start_matches('/');
        if text.is_empty() {
            return None;
        }
        Some(Self {
            text: text.to_owned(),
            whole_path: named.contains('/'),
            folders_only: written.ends_with('/'),
        })
    }

    fn matches(&self, rel_path: &str, name: &str, is_folder: bool) -> bool {
        if self.folders_only && !is_folder {
            return false;
        }
        if !self.whole_path {
            return wildcard_match(&self.text, name);
        }
        // `**/` covers any number of folders, none included.
        wildcard_match(&self.text, rel_path)
            || self
                .text
                .strip_prefix("**/")
                .is_some_and(|rest| wildcard_match(rest, rel_path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::shared::testing::links::{self, LinkKind};
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    fn discover_files(
        root: &Path,
        recursive: bool,
        extensions: Option<Vec<String>>,
        exclude_patterns: &[String],
    ) -> Result<Vec<PathBuf>> {
        FolderFiles::new(root.to_path_buf(), recursive, extensions, exclude_patterns).all()
    }

    fn names(files: &[PathBuf], root: &Path) -> Vec<PathBuf> {
        let mut names: Vec<_> = files
            .iter()
            .map(|f| f.strip_prefix(root).unwrap().to_path_buf())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn exclude_patterns_match_however_the_path_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for folder in ["Drafts", "notes/Drafts", "notes/old"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        for file in [
            "top.md",
            "Drafts/a.md",
            "notes/Drafts/b.md",
            "notes/old/c.md",
            "notes/top.md",
        ] {
            std::fs::write(root.join(file), "text").unwrap();
        }
        let kept = |pattern: &str| {
            let files = discover_files(root, true, None, &[pattern.to_string()]).unwrap();
            names(&files, root)
                .iter()
                .map(|name| name.to_string_lossy().replace('\\', "/"))
                .collect::<Vec<_>>()
        };

        for one_folder in ["notes/old", "notes\\old", "./notes/old", "/notes/old"] {
            assert_eq!(
                kept(one_folder),
                ["Drafts/a.md", "notes/Drafts/b.md", "notes/top.md", "top.md"],
                "{one_folder}"
            );
        }
        assert_eq!(
            kept("**/top.md"),
            ["Drafts/a.md", "notes/Drafts/b.md", "notes/old/c.md"]
        );
        assert_eq!(
            kept("Drafts/"),
            ["notes/old/c.md", "notes/top.md", "top.md"]
        );

        // `Drafts/` names a folder: a file of that name stays.
        std::fs::write(root.join("notes/old/Drafts"), "text").unwrap();
        assert!(kept("Drafts/").contains(&"notes/old/Drafts".to_string()));
    }

    #[test]
    #[cfg(unix)]
    fn an_unreadable_subfolder_is_skipped_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("keep.txt"), "a").unwrap();
        let locked = root.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::write(locked.join("hidden.txt"), "b").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

        let result = discover_files(root, true, None, &[]);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(
            names(&result.unwrap(), root),
            vec![PathBuf::from("keep.txt")]
        );
    }

    fn link_to_a_parent_folder_is_not_followed(kind: LinkKind) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let sub = root.join("sub");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("note.md"), "a").unwrap();
        if !links::link_dir(kind, root, &sub.join("loop")).unwrap() {
            return;
        }

        let files = discover_files(root, true, None, &[]).unwrap();

        assert_eq!(
            names(&files, root),
            vec![PathBuf::from("sub").join("note.md")],
            "a {kind} back to a parent folder must not be followed"
        );
    }

    #[test]
    fn a_symlink_to_a_parent_folder_is_not_followed() {
        link_to_a_parent_folder_is_not_followed(LinkKind::Symlink);
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_to_a_parent_folder_is_not_followed() {
        link_to_a_parent_folder_is_not_followed(LinkKind::Junction);
    }

    #[test]
    fn hidden_and_dependency_folders_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for folder in [".git", "node_modules", "docs"] {
            std::fs::create_dir(root.join(folder)).unwrap();
            std::fs::write(root.join(folder).join("file.md"), "a").unwrap();
        }
        std::fs::write(root.join(".DS_Store"), "x").unwrap();
        std::fs::write(root.join("~$report.docx"), "x").unwrap();

        let files = discover_files(root, true, None, &[]).unwrap();

        assert_eq!(
            names(&files, root),
            vec![PathBuf::from("docs").join("file.md")]
        );
    }

    #[test]
    fn wildcards_match_whole_names() {
        for (pattern, name) in [
            ("*.tmp", "a.b.tmp"),
            ("a*b*c", "aXbYbZc"),
            ("no?e", "note"),
            ("*", ""),
            ("é*", "été"),
            ("*b", "*ab"),
        ] {
            assert!(wildcard_match(pattern, name), "{pattern} matches {name}");
        }
        for (pattern, name) in [("*.tmp", "a.tmpx"), ("no?e", "noe"), ("", "a"), ("ab", "a")] {
            assert!(
                !wildcard_match(pattern, name),
                "{pattern} does not match {name}"
            );
        }
    }

    #[test]
    fn exclude_patterns_skip_matching_files_and_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("build")).unwrap();
        std::fs::write(root.join("build").join("artifact.txt"), "x").unwrap();
        std::fs::write(root.join("scratch.tmp"), "x").unwrap();
        std::fs::write(root.join("debug.log"), "x").unwrap();
        std::fs::write(root.join("notes.md"), "keep").unwrap();

        let patterns = vec![
            "*.tmp".to_string(),
            "*.log".to_string(),
            "build".to_string(),
        ];
        let files = discover_files(root, true, None, &patterns).unwrap();

        assert_eq!(names(&files, root), vec![PathBuf::from("notes.md")]);
    }

    #[test]
    fn file_types_match_in_any_case() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["scan.PDF", "notes.md", "photo.png"] {
            std::fs::write(dir.path().join(file), "a").unwrap();
        }

        let wanted = Some(vec!["pdf".to_string(), "md".to_string()]);
        let files = discover_files(dir.path(), true, wanted, &[]).unwrap();

        assert_eq!(
            names(&files, dir.path()),
            [PathBuf::from("notes.md"), PathBuf::from("scan.PDF")]
        );
    }

    #[test]
    fn a_changed_path_gives_what_a_full_walk_would_find_there() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for folder in ["new/deep", "Drafts/deep", "library/files", ".git"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        for file in [
            "new/a.md",
            "new/deep/b.md",
            "new/deep/b.tmp",
            "Drafts/deep/c.md",
            "library/files/d.md",
            ".git/e.md",
        ] {
            std::fs::write(root.join(file), "text").unwrap();
        }
        let folder = FolderFiles::new(
            root.to_path_buf(),
            true,
            None,
            &["*.tmp".to_string(), "Drafts/".to_string()],
        )
        .leaving_out(vec![root.join("library")]);
        let at = |path: &str| names(&folder.at(&root.join(path)), root);

        let new = [
            PathBuf::from("new").join("a.md"),
            PathBuf::from("new").join("deep").join("b.md"),
        ];
        assert_eq!(at("new"), new);
        assert_eq!(at("new/deep/b.md"), new[1..]);
        for left_out in [
            "new/deep/b.tmp",
            "Drafts/deep/c.md",
            "library",
            "library/files/d.md",
            ".git/e.md",
            "new/gone.md",
        ] {
            assert!(at(left_out).is_empty(), "{left_out}");
        }
        assert!(folder.at(Path::new("elsewhere.md")).is_empty());
        assert_eq!(names(&folder.all().unwrap(), root), new);
    }

    #[test]
    fn non_recursive_at_ignores_nested_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("top.md"), "top").unwrap();
        std::fs::write(root.join("sub/deep.md"), "deep").unwrap();

        let folder = FolderFiles::new(root.to_path_buf(), false, None, &[]);
        assert_eq!(
            names(&folder.at(&root.join("top.md")), root),
            [PathBuf::from("top.md")]
        );
        assert!(folder.at(&root.join("sub/deep.md")).is_empty());
    }
}
