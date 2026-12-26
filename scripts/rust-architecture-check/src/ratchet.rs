//! Ratcheted rules. Today's violations live in `baseline.txt`; the check fails
//! when a count rises, a new (subject, target) pair appears, or a baselined
//! entry shrinks without the baseline being regenerated, so the list only
//! ever gets shorter.
//!
//! Feature cycles are derived from the feature edges rather than found in
//! source: every edge inside a strongly connected component is an entry,
//! counted by the component's size, so a new cycle or a cycle that pulls in
//! another feature fails exactly like a new reference does.
//!
//! `feature-edge` is held at zero: it has no baseline, so every reference
//! from one feature into another fails, `--write-baseline` included, unless
//! `feature-graph.txt` allows its edge. That file allows a few edges outright,
//! each with a reason: one feature built on a lower-level one (see
//! `feature_graph`). Their references leave `feature-edge` but still feed the
//! cycle check; the allowed edges must form no cycle, and one with no
//! references left is STALE. `feature-reexport` counts the `use` items through which a feature
//! hands out core's or another feature's items, since every caller that
//! imports through one becomes a feature edge of its own.
//!
//! `--list <rule> [subject]` prints every finding of a rule with its
//! location, whether or not the baseline or the allowlist covers it; a
//! normal run prints locations only for violations.
//!
//! Only production code counts: the walk follows `mod` declarations from the
//! crate roots and skips `#[cfg(test)]` modules and items, so test files are
//! never read. File length is the exception: it reads every `.rs` file below
//! the root and skips test-only files by name. The app, core and library
//! source roots are walked separately and their findings counted together; a
//! library root's subjects start with its crate directory, `lattice-learning/`.
//!
//! `adapter-crate-import` is held at zero as well (design §5.5 rule 2). Review's
//! adapters are the only crates that name gix and imara-diff (`lattice-git`)
//! or make forge HTTP calls (`lattice-forge`), and only `interfaces/di` names
//! the adapter crates themselves; the check reads their source roots like any
//! library root.
//!
//! The composition root (`bootstrap`) builds the app, so it names every
//! feature and the `Container`. It must stay a leaf: only the crate entry
//! points (`main.rs`, `lib.rs`, `bin/*`) and its own files may name it.
use proc_macro2::{Spacing, TokenStream, TokenTree};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
use syn::{
    spanned::Spanned,
    visit::{self, Visit},
    Attribute, ImplItem, Item, TraitItem, UseTree,
};

use crate::{feature_graph, item_attrs, model_calls, test_only};

pub const REGENERATE: &str = "bash scripts/check-rust-layer-boundaries.sh --write-baseline";

pub const INFRASTRUCTURE_IMPORTS_FEATURE: &str = "infrastructure-imports-feature";
pub const FEATURE_EDGE: &str = "feature-edge";
pub const FEATURE_CYCLE: &str = "feature-cycle";
pub const FEATURE_REEXPORT: &str = "feature-reexport";
pub const CONTAINER_IMPORT: &str = "container-import";
pub const RAW_SPAWN: &str = "raw-spawn";
pub const RAW_PROCESS: &str = "raw-process";
pub const GLOBAL_STATE: &str = "global-state";
pub const FILE_LENGTH: &str = "file-length";
pub const COMPOSITION_ROOT_IMPORT: &str = "composition-root-import";
pub const OLD_MODEL_CALL: &str = "old-model-call";
pub const LEGACY_ITEM_IMPORT: &str = "legacy-item-import";
pub const ADAPTER_CRATE_IMPORT: &str = "adapter-crate-import";
const RULES: [&str; 13] = [
    INFRASTRUCTURE_IMPORTS_FEATURE,
    FEATURE_EDGE,
    FEATURE_CYCLE,
    FEATURE_REEXPORT,
    CONTAINER_IMPORT,
    COMPOSITION_ROOT_IMPORT,
    RAW_SPAWN,
    RAW_PROCESS,
    GLOBAL_STATE,
    FILE_LENGTH,
    OLD_MODEL_CALL,
    LEGACY_ITEM_IMPORT,
    ADAPTER_CRATE_IMPORT,
];
/// Rules held at zero. They never appear in the baseline, so any finding
/// fails, even while the baseline is being written.
const ZERO_RULES: [&str; 4] = [
    FEATURE_EDGE,
    RAW_PROCESS,
    LEGACY_ITEM_IMPORT,
    ADAPTER_CRATE_IMPORT,
];

const RAW_SPAWNS: [&[&str]; 4] = [
    &["tokio", "spawn"],
    &["tokio", "task", "spawn"],
    &["tauri", "async_runtime", "spawn"],
    &["std", "thread", "spawn"],
];
const SPAWN_MARKER: &str = "raw-spawn:";
const SUPERVISOR: &str = "shared/runtime/";
const PROCESS_MARKER: &str = "detached-process:";
/// The one place that builds commands: `shared/process.rs` and `shared/process/`.
const PROCESS_BUILDER: &str = "shared/process";
/// Review's adapter crates and engine crate (design §5.5 rule 2), as a library
/// root's findings name them (`<crate directory>/`).
const GIT_ADAPTER: &str = "lattice-git/";
const FORGE_ADAPTER: &str = "lattice-forge/";
const REVIEW_CRATE: &str = "lattice-review/";
/// The crates the adapters own, and the crates that name the adapters, as
/// they are written in Rust paths.
const ADAPTER_NAMED: [&str; 5] = [
    "gix",
    "imara_diff",
    "reqwest",
    "lattice_git",
    "lattice_forge",
];
/// Where the app's composition root may name the adapter crates.
const ADAPTER_COMPOSITION: &str = "interfaces/di";
const CONTAINER_TARGET: &str = "interfaces::di";
/// The app's composition root module: startup wiring and shutdown.
const COMPOSITION_ROOT: &str = "bootstrap";
/// The app's library crate, as its binaries name it.
const APP_LIBRARY: &str = "lattice";
/// The core crate. Its paths are another crate's, outside the app's layers.
const CORE_LIBRARY: &str = "lattice_core";

const STATE_MARKER: &str = "global-state:";
/// Macros that declare statics the parser cannot see into. `task_local!` is
/// not among them: its value is scoped to one task by whoever sets it.
const STATE_MACROS: [&str; 2] = ["thread_local", "lazy_static"];
/// Scalar types: a static of these (or a reference, array or tuple of them)
/// is a constant, since only `static mut` could change it.
const SCALARS: [&str; 17] = [
    "bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64",
    "i128", "isize", "f32", "f64",
];
/// Wrappers that build their value from the initializer written beside them.
const LAZY_WRAPPERS: [&str; 2] = ["Lazy", "LazyLock"];
/// Types a lazily built static may hold and still be a derived constant: a
/// compiled pattern, a stemmer, or collections of them. Nothing here can
/// change behind a shared reference, so `Lazy<Regex>` needs no marker.
const IMMUTABLE_PAYLOADS: [&str; 10] = [
    "Regex", "RegexSet", "Stemmer", "Option", "Vec", "Box", "HashMap", "HashSet", "BTreeMap",
    "BTreeSet",
];

/// Lines a source file may have, counted like `wc -l`. Test-only files
/// (`tests.rs`, `*_tests.rs`, anything under a `tests/` directory) may be longer.
const MAX_LINES: usize = 1000;

const HEADER: &str = "\
# Architecture ratchet baseline, read by scripts/rust-architecture-check.
#
# Each line is `<rule> <subject> <target> <count>`: production-code violations
# that existed when the file was written. CI fails when a count rises or a new
# line would appear, and also when a count falls or a line disappears, so this
# file only shrinks. After removing violations, regenerate it (and the Tauri
# command-orphan baseline) with
#
#     bash scripts/check-rust-layer-boundaries.sh --write-baseline
#
# and commit the smaller file. Do not add lines to get a change through: fix
# the dependency, or mark a deliberate detached task with a
# `// raw-spawn: <reason>` comment directly above the statement or its fn.
# Production code starts a child process only through core's `BoundCommand`,
# which ends it with Lattice (raw-process, held at zero); a launch that must
# outlive Lattice carries a `// detached-process: <reason>` comment directly
# above the statement or its fn.
# Review reads git only through crates/lattice-git (the one crate that names
# gix and imara_diff) and talks to forges only through crates/lattice-forge;
# the app names those two crates only in interfaces/di (adapter-crate-import,
# held at zero).
# State a static holds belongs in a value the composition root builds and
# passes on; only a derived constant or a hook the process owns by nature
# (a panic hook, an OS callback target) may stay global, marked with a
# `// global-state: <reason>` comment directly above the static.
# Keep a file at or under 1000 lines: move inline tests to a sibling tests.rs,
# then split it by responsibility.
#
# feature-edge is held at zero and never appears here: a reference from one
# feature into another fails. Depend on a core port or move the code; only an
# edge that is one feature built on a lower-level one may instead be allowed in
# scripts/rust-architecture-check/feature-graph.txt, one
# `allow features::<a> features::<b>  # <reason>` line each. Its references
# leave feature-edge but still count toward feature-cycle. To see every site
# of a rule, baselined or not:
#
#     bash scripts/check-rust-layer-boundaries.sh --list <rule> [subject]
#
#   infrastructure-imports-feature <file> features::<b>   infrastructure naming crate::features
#   feature-edge <features::a> <features::b>              references from one feature into another,
#                                                         except edges in feature-graph.txt; held at
#                                                         zero, so never listed here
#   feature-cycle <features::a> <features::b> <n>         a feature-edge on a cycle; n features share
#                                                         its strongly connected component
#   feature-reexport <file> <lattice_core|features::b>    a `use` in a feature, visible outside it,
#                                                         that re-exports core or another feature;
#                                                         callers should import from the source
#   container-import <file> interfaces::di                the DI Container outside plugin, command,
#                                                         DI, desktop, bootstrap and interfaces files
#   composition-root-import <file> bootstrap              the composition root named outside itself
#                                                         and the entry points main.rs, lib.rs, bin/*
#   raw-spawn <file> <spawn fn>                           detached spawns outside shared/runtime
#   raw-process <file> <path>                             std/tokio process Command named outside
#                                                         shared/process; held at zero, so never
#                                                         listed here
#   global-state <file> <static>                          statics that hold mutable or lazily
#                                                         built state, unless a derived constant
#   file-length <file> max-1000-lines                     files over 1000 lines, except tests.rs,
#                                                         *_tests.rs and files under tests/
#   old-model-call <file> <legacy|answer>                 uses of model_contract::legacy (written
#                                                         `legacy::...`) and calls of model_contract's
#                                                         `answer`, outside test code; the legacy
#                                                         module's own file is not counted
#   legacy-item-import <file> legacy                      an item, glob or renamed import out of
#                                                         model_contract::legacy; held at zero, so
#                                                         never listed here. Import the module and
#                                                         write `legacy::...`
#   adapter-crate-import <file> <crate>                   gix or imara_diff named outside
#                                                         crates/lattice-git; reqwest named in
#                                                         Review's forge code (crates/lattice-review,
#                                                         features/git_review, core's git_review
#                                                         modules and ports) outside
#                                                         crates/lattice-forge; lattice_git or
#                                                         lattice_forge named outside interfaces/di;
#                                                         held at zero, so never listed here
";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    pub rule: String,
    pub subject: String,
    pub target: String,
}

impl Key {
    pub(crate) fn new(rule: &str, subject: impl Into<String>, target: impl Into<String>) -> Self {
        Self {
            rule: rule.to_string(),
            subject: subject.into(),
            target: target.into(),
        }
    }
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {} -> {}", self.rule, self.subject, self.target)
    }
}

#[derive(Debug)]
pub struct Finding {
    pub key: Key,
    pub location: String,
}

pub type Counts = BTreeMap<Key, usize>;

pub struct SourceFile {
    /// Path below the source root, `/`-separated.
    pub relative: String,
    /// The crate directory and `/` for a library root, else empty; put before
    /// `relative` in findings only.
    pub prefix: String,
    pub module: Vec<String>,
    /// False for the binary crates, whose `crate::` is not the library.
    pub library: bool,
    pub source: String,
    pub ast: syn::File,
}

type Error = Box<dyn std::error::Error>;

/// Production files reachable from the crate roots through `mod` declarations; examples,
/// tests, benches and `build.rs` are not production and stay unscanned.
pub fn production_files(root: &Path) -> Result<(Vec<SourceFile>, HashSet<Vec<String>>), Error> {
    let mut crates = vec![(root.join("lib.rs"), true), (root.join("main.rs"), false)];
    let bin = root.join("bin");
    if bin.is_dir() {
        let mut entries = fs::read_dir(&bin)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>()?;
        entries.sort();
        for path in entries {
            if path.is_dir() && path.join("main.rs").is_file() {
                crates.push((path.join("main.rs"), false));
            } else if path.extension().is_some_and(|e| e == "rs") {
                crates.push((path, false));
            }
        }
    }
    let mut walk = Walk {
        root: root.canonicalize()?,
        seen: HashSet::new(),
        files: Vec::new(),
        library_modules: HashSet::from([Vec::new()]),
    };
    for (path, library) in crates {
        if path.is_file() {
            walk.load(&path, Vec::new(), library, true)?;
        }
    }
    Ok((walk.files, walk.library_modules))
}

struct Walk {
    root: PathBuf,
    seen: HashSet<PathBuf>,
    files: Vec<SourceFile>,
    library_modules: HashSet<Vec<String>>,
}

impl Walk {
    fn load(
        &mut self,
        path: &Path,
        module: Vec<String>,
        library: bool,
        mod_rs: bool,
    ) -> Result<(), Error> {
        let path = path
            .canonicalize()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if !self.seen.insert(path.clone()) {
            return Ok(());
        }
        let source = fs::read_to_string(&path)?;
        let ast = syn::parse_file(&source).map_err(|e| format!("{}: {e}", path.display()))?;
        if test_only(&ast.attrs) {
            return Ok(());
        }
        let directory = path.parent().ok_or("source file has no parent")?;
        let child_directory = if mod_rs {
            directory.to_path_buf()
        } else {
            directory.join(path.file_stem().ok_or("source file has no name")?)
        };
        let mut children = Vec::new();
        declared_modules(
            &ast.items,
            &module,
            &child_directory,
            directory,
            &mut children,
        );
        if library {
            self.library_modules
                .extend(children.iter().map(|child| child.module.clone()));
        }
        let relative = path
            .strip_prefix(&self.root)
            .map_err(|_| format!("{} is outside the source root", path.display()))?
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        self.files.push(SourceFile {
            relative,
            prefix: String::new(),
            module: module.clone(),
            library,
            source,
            ast,
        });
        for child in children {
            if let Some((file, mod_rs)) = child.file {
                self.load(&file, child.module, library, mod_rs)?;
            }
        }
        Ok(())
    }
}

struct DeclaredModule {
    module: Vec<String>,
    /// The file and whether it resolves its own children like `mod.rs`.
    /// `None` for inline modules, whose items belong to the declaring file.
    file: Option<(PathBuf, bool)>,
}

fn declared_modules(
    items: &[Item],
    module: &[String],
    child_directory: &Path,
    attribute_directory: &Path,
    out: &mut Vec<DeclaredModule>,
) {
    for item in items {
        let Item::Mod(declaration) = item else {
            continue;
        };
        if test_only(&declaration.attrs) {
            continue;
        }
        let name = declaration.ident.to_string();
        let mut child = module.to_vec();
        child.push(name.clone());
        if let Some((_, inner)) = &declaration.content {
            let nested = child_directory.join(&name);
            declared_modules(inner, &child, &nested, &nested, out);
            out.push(DeclaredModule {
                module: child,
                file: None,
            });
            continue;
        }
        let file = match path_attribute(&declaration.attrs) {
            // A file named by #[path] resolves its own children like mod.rs.
            Some(explicit) => (attribute_directory.join(explicit), true),
            None => {
                let flat = child_directory.join(format!("{name}.rs"));
                if flat.exists() {
                    (flat, false)
                } else {
                    (child_directory.join(&name).join("mod.rs"), true)
                }
            }
        };
        out.push(DeclaredModule {
            module: child,
            file: Some(file),
        });
    }
}

fn path_attribute(attrs: &[Attribute]) -> Option<String> {
    attrs.iter().find_map(|attribute| {
        if !attribute.path().is_ident("path") {
            return None;
        }
        let syn::Meta::NameValue(value) = &attribute.meta else {
            return None;
        };
        let syn::Expr::Lit(value) = &value.value else {
            return None;
        };
        let syn::Lit::Str(value) = &value.lit else {
            return None;
        };
        Some(value.value())
    })
}

/// Findings below every source root and library root. A root named twice, as
/// the app root is while it still holds core, counts once. A library root's
/// subjects and locations start with its crate directory's name.
pub fn findings(roots: &[&Path], libraries: &[&Path]) -> Result<Vec<Finding>, Error> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    let all = roots
        .iter()
        .map(|root| (*root, false))
        .chain(libraries.iter().map(|root| (*root, true)));
    for (root, is_library) in all {
        let canonical = root
            .canonicalize()
            .map_err(|e| format!("{}: {e}", root.display()))?;
        let prefix = if is_library {
            crate_prefix(&canonical)?
        } else {
            String::new()
        };
        if !seen.insert(canonical) {
            continue;
        }
        let (mut files, modules) = production_files(root)?;
        for file in &mut files {
            file.prefix.clone_from(&prefix);
        }
        found.extend(files.iter().flat_map(|file| file_findings(file, &modules)));
        found.extend(length_findings(root, &prefix)?);
    }
    Ok(found)
}

/// The name of the directory above a source root, and `/`.
fn crate_prefix(source_root: &Path) -> Result<String, Error> {
    let name = source_root
        .parent()
        .and_then(Path::file_name)
        .ok_or_else(|| format!("{}: no crate directory above it", source_root.display()))?;
    Ok(format!("{}/", name.to_string_lossy()))
}

/// Every `.rs` file below the root (and a sibling `examples/` directory, when
/// `root` is a crate's `src/`) that is too long. Unlike the other rules this
/// reads files from disk rather than following `mod` declarations, so a file
/// no module reaches still counts.
pub fn length_findings(root: &Path, prefix: &str) -> Result<Vec<Finding>, Error> {
    let mut found = Vec::new();
    scan_length_dir(root, root, prefix, &mut found)?;
    if root.file_name().is_some_and(|name| name == "src") {
        if let Some(crate_dir) = root.parent() {
            let examples = crate_dir.join("examples");
            if examples.is_dir() {
                scan_length_dir(&examples, crate_dir, prefix, &mut found)?;
            }
        }
    }
    Ok(found)
}

fn scan_length_dir(
    dir: &Path,
    strip_root: &Path,
    prefix: &str,
    found: &mut Vec<Finding>,
) -> Result<(), Error> {
    let mut directories = vec![dir.to_path_buf()];
    while let Some(directory) = directories.pop() {
        let mut entries = fs::read_dir(&directory)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>()?;
        entries.sort();
        for path in entries {
            if path.is_dir() {
                directories.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let relative = path
                    .strip_prefix(strip_root)?
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                if !test_only_file(&relative) {
                    found.extend(file_length(prefix, &relative, &fs::read_to_string(&path)?));
                }
            }
        }
    }
    Ok(())
}

/// Test-only by name: `tests.rs`, `*_tests.rs`, or a file under `tests/`.
pub(crate) fn test_only_file(relative: &str) -> bool {
    let mut parts = relative.rsplit('/');
    let name = parts.next().unwrap_or_default();
    name == "tests.rs" || name.ends_with("_tests.rs") || parts.any(|part| part == "tests")
}

/// One finding when a non-test file has more than `MAX_LINES` lines.
pub fn file_length(prefix: &str, relative: &str, source: &str) -> Option<Finding> {
    let lines = source.matches('\n').count();
    let shown = format!("{prefix}{relative}");
    (lines > MAX_LINES && !test_only_file(relative)).then(|| Finding {
        key: Key::new(FILE_LENGTH, &shown, format!("max-{MAX_LINES}-lines")),
        location: format!("{shown} ({lines} lines)"),
    })
}

/// A path the file names, resolved to the library crate where possible.
struct Reference {
    path: Vec<String>,
    /// Original path segments for display when `path` was mapped from an
    /// extracted feature crate (otherwise `None`, displaying `path`).
    written: Option<Vec<String>>,
    glob: bool,
    line: usize,
}

pub fn file_findings(file: &SourceFile, modules: &HashSet<Vec<String>>) -> Vec<Finding> {
    let mut aliases = UseAliases::default();
    aliases.visit_file(&file.ast);
    let lines: Vec<&str> = file.source.lines().collect();
    let mut collector = Collector {
        module: file.module.clone(),
        library: file.library,
        desktop_library: file.library && file.prefix.is_empty(),
        modules,
        aliases: &aliases.0,
        lines: &lines,
        anchors: Vec::new(),
        references: Vec::new(),
        reexporting: false,
        reexports: Vec::new(),
        spawns: Vec::new(),
        processes: Vec::new(),
        adapters: Vec::new(),
        statics: Vec::new(),
    };
    collector.visit_file(&file.ast);

    let relative = &file.relative;
    let shown = format!("{}{relative}", file.prefix);
    let at = |line: usize| format!("{shown}:{line}");
    let mut found = Vec::new();
    for reference in &collector.references {
        let path = &reference.path;
        if file.library && path.first().is_some_and(|s| s == "features") {
            let target = path.get(1).map_or_else(
                || "features".to_string(),
                |feature| format!("features::{feature}"),
            );
            // The site and the path it names, so a list shows what to move.
            let display_path = reference.written.as_deref().unwrap_or(path);
            let named = format!(
                "{} {}{}",
                at(reference.line),
                display_path.join("::"),
                if reference.glob { "::*" } else { "" }
            );
            if file.module.first().is_some_and(|s| s == "infrastructure") {
                found.push(Finding {
                    key: Key::new(INFRASTRUCTURE_IMPORTS_FEATURE, &shown, target.clone()),
                    location: named.clone(),
                });
            }
            if let (Some(owner), Some(other)) = (feature_of(&file.module), path.get(1)) {
                if owner != other {
                    found.push(Finding {
                        key: Key::new(FEATURE_EDGE, format!("features::{owner}"), target),
                        location: named,
                    });
                }
            }
        }
        if names_container(path, reference.glob) && !may_import_container(relative) {
            found.push(Finding {
                key: Key::new(CONTAINER_IMPORT, &shown, CONTAINER_TARGET),
                location: at(reference.line),
            });
        }
        if names_composition_root(path, reference.glob) && !may_import_composition_root(relative) {
            found.push(Finding {
                key: Key::new(COMPOSITION_ROOT_IMPORT, &shown, COMPOSITION_ROOT),
                location: at(reference.line),
            });
        }
    }
    for (target, line, named) in collector.reexports {
        found.push(Finding {
            key: Key::new(FEATURE_REEXPORT, &shown, target),
            location: format!("{} {named}", at(line)),
        });
    }
    if !relative.starts_with(SUPERVISOR) {
        for (target, line) in collector.spawns {
            found.push(Finding {
                key: Key::new(RAW_SPAWN, &shown, target),
                location: at(line),
            });
        }
    }
    if !(*relative == format!("{PROCESS_BUILDER}.rs")
        || relative.starts_with(&format!("{PROCESS_BUILDER}/")))
    {
        for (target, line) in collector.processes {
            found.push(Finding {
                key: Key::new(RAW_PROCESS, &shown, target),
                location: at(line),
            });
        }
    }
    for (name, line) in collector.adapters {
        if adapter_named_outside_its_place(name, &file.prefix, relative) {
            found.push(Finding {
                key: Key::new(ADAPTER_CRATE_IMPORT, &shown, name),
                location: at(line),
            });
        }
    }
    for (name, line) in collector.statics {
        found.push(Finding {
            key: Key::new(GLOBAL_STATE, &shown, name),
            location: at(line),
        });
    }
    found.extend(model_calls::findings(file));
    found
}

/// Whether `name` is written where it may not be (design §5.5 rule 2).
/// `prefix` is the library root's crate directory (empty for the app and core
/// roots) and `relative` the file's path below its root.
///
/// - `gix` and `imara_diff` belong to `crates/lattice-git` alone.
/// - `reqwest` belongs to `crates/lattice-forge` alone as far as Review's
///   forge code goes: `features/git_review` and core's git_review modules and
///   ports. Other code uses reqwest for its own reasons.
/// - `lattice_git` and `lattice_forge` are named by the composition root,
///   `interfaces/di`, alone.
fn adapter_named_outside_its_place(name: &str, prefix: &str, relative: &str) -> bool {
    match name {
        "gix" | "imara_diff" => prefix != GIT_ADAPTER,
        "reqwest" => prefix != FORGE_ADAPTER && is_review_code(prefix, relative),
        _ => {
            !(prefix.is_empty()
                && (relative == format!("{ADAPTER_COMPOSITION}.rs")
                    || relative.starts_with(&format!("{ADAPTER_COMPOSITION}/"))))
        }
    }
}

/// Review's own code: the extracted `lattice-review` crate, the desktop
/// `features/git_review` shell, core's `git_review` modules, and the ports
/// Review adds to core.
fn is_review_code(prefix: &str, relative: &str) -> bool {
    const REVIEW_PORTS: [&str; 3] = [
        "application/ports/forge.rs",
        "application/ports/git_repository.rs",
        "application/ports/text_diff.rs",
    ];
    prefix == REVIEW_CRATE
        || (prefix.is_empty()
            && (relative
                .split('/')
                .any(|part| part == "git_review" || part.trim_end_matches(".rs") == "git_review")
                || REVIEW_PORTS.contains(&relative)))
}

/// Maps an extracted feature crate path (`lattice_{audio,chat,hub,indexing,
/// learning,llm,mcp,review,web}::...`) to the desktop `features::<name>` it
/// owns, or `None` for shared infrastructure modules housed in those crates
/// (`compute_device`, `metadata_extraction`, `file_cleanup`, `llama_server`,
/// `ml`, `model_paths`).
///
/// Desktop code in `features/` or `infrastructure/` naming an extracted feature
/// crate directly participates in `feature-edge`, `feature-cycle`,
/// `infrastructure-imports-feature`, and `feature-reexport` just like
/// `crate::features::<name>`.
fn extracted_feature(segments: &[String]) -> Option<&'static str> {
    let crate_name = segments.first()?.as_str();
    let second = segments.get(1).map(String::as_str);
    match crate_name {
        "lattice_audio" => match second {
            Some("compute_device") => None,
            Some("speech") => Some("speech"),
            Some("transcription") => Some("transcription"),
            _ => Some("audio"),
        },
        "lattice_chat" => match second {
            Some("conversation") => Some("conversation"),
            Some("search") => Some("search"),
            Some("function_calling") => Some("function_calling"),
            _ => Some("chat"),
        },
        "lattice_hub" | "lattice_mcp" => Some("hub"),
        "lattice_indexing" => match second {
            Some("metadata_extraction") => None,
            Some("ocr") => Some("ocr"),
            _ => Some("indexing"),
        },
        "lattice_learning" => Some("learning"),
        "lattice_llm" => match second {
            Some("file_cleanup" | "llama_server" | "ml" | "model_paths") => None,
            Some("download") => Some("download"),
            Some("embedding") => Some("embedding"),
            Some("llm") => Some("llm"),
            _ => Some("llm"),
        },
        "lattice_review" => Some("git_review"),
        "lattice_web" => Some("web"),
        _ => None,
    }
}

/// Whether a static of this type is a constant: a scalar, or a reference,
/// array, slice or tuple of constants.
fn plain_data(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::Reference(_) => true,
        syn::Type::Array(array) => plain_data(&array.elem),
        syn::Type::Slice(slice) => plain_data(&slice.elem),
        syn::Type::Tuple(tuple) => tuple.elems.iter().all(plain_data),
        syn::Type::Paren(inner) => plain_data(&inner.elem),
        syn::Type::Group(inner) => plain_data(&inner.elem),
        syn::Type::Path(path) => {
            path.qself.is_none()
                && path.path.segments.len() == 1
                && path.path.segments.iter().all(|segment| {
                    segment.arguments.is_empty()
                        && SCALARS.contains(&segment.ident.to_string().as_str())
                })
        }
        _ => false,
    }
}

/// Whether a static of this type is a derived constant: a `Lazy` or
/// `LazyLock` whose initializer sits beside it and whose value cannot change
/// once built.
fn derived_constant(ty: &syn::Type) -> bool {
    let syn::Type::Path(path) = ty else {
        return false;
    };
    let Some(wrapper) = path.path.segments.last() else {
        return false;
    };
    LAZY_WRAPPERS.contains(&wrapper.ident.to_string().as_str())
        && type_arguments(&wrapper.arguments).is_some_and(|arguments| {
            !arguments.is_empty() && arguments.into_iter().all(immutable_payload)
        })
}

/// The type arguments of a path segment; `None` when it takes anything else.
fn type_arguments(arguments: &syn::PathArguments) -> Option<Vec<&syn::Type>> {
    match arguments {
        syn::PathArguments::None => Some(Vec::new()),
        syn::PathArguments::AngleBracketed(bracketed) => bracketed
            .args
            .iter()
            .filter(|argument| !matches!(argument, syn::GenericArgument::Lifetime(_)))
            .map(|argument| match argument {
                syn::GenericArgument::Type(ty) => Some(ty),
                _ => None,
            })
            .collect(),
        syn::PathArguments::Parenthesized(_) => None,
    }
}

fn immutable_payload(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::Reference(reference) => immutable_payload(&reference.elem),
        syn::Type::Array(array) => immutable_payload(&array.elem),
        syn::Type::Slice(slice) => immutable_payload(&slice.elem),
        syn::Type::Tuple(tuple) => tuple.elems.iter().all(immutable_payload),
        syn::Type::Paren(inner) => immutable_payload(&inner.elem),
        syn::Type::Group(inner) => immutable_payload(&inner.elem),
        syn::Type::Path(path) if path.qself.is_none() => {
            path.path.segments.last().is_some_and(|segment| {
                let name = segment.ident.to_string();
                (IMMUTABLE_PAYLOADS.contains(&name.as_str()) || SCALARS.contains(&name.as_str()))
                    && type_arguments(&segment.arguments)
                        .is_some_and(|arguments| arguments.into_iter().all(immutable_payload))
            })
        }
        _ => false,
    }
}

fn feature_of(module: &[String]) -> Option<&String> {
    match module {
        [features, owner, ..] if features == "features" => Some(owner),
        _ => None,
    }
}

fn names_container(path: &[String], glob: bool) -> bool {
    let starts = |prefix: &[&str]| {
        path.len() >= prefix.len() && path.iter().zip(prefix).all(|(a, b)| a == b)
    };
    starts(&["interfaces", "di"])
        || starts(&["interfaces", "Container"])
        || starts(&["Container"])
        || (glob && (path.is_empty() || path == ["interfaces"]))
}

/// Adapters may hold the Container; business code receives what it needs.
pub fn may_import_container(relative: &str) -> bool {
    let parts: Vec<&str> = relative.split('/').collect();
    let Some((file, directories)) = parts.split_last() else {
        return false;
    };
    let stem = file.trim_end_matches(".rs");
    stem.starts_with("plugin")
        || stem.starts_with("commands")
        || matches!(*file, "di.rs" | "desktop.rs" | "main.rs" | "lib.rs")
        || directories
            .iter()
            .any(|d| d.starts_with("plugin") || d.starts_with("commands") || *d == "di")
        || matches!(
            directories.first(),
            Some(&"interfaces" | &"desktop_e2e" | &COMPOSITION_ROOT)
        )
}

fn names_composition_root(path: &[String], glob: bool) -> bool {
    path.first().is_some_and(|s| s == COMPOSITION_ROOT) || (glob && path.is_empty())
}

/// The composition root is a leaf: the entry points start it, and nothing
/// else may depend on the code that wires everything together.
pub fn may_import_composition_root(relative: &str) -> bool {
    let first = relative.split('/').next().unwrap_or_default();
    matches!(relative, "main.rs" | "lib.rs")
        || first == "bin"
        || first.trim_end_matches(".rs") == COMPOSITION_ROOT
}

/// Local names that `use` declarations bind, mapped to the path they import.
#[derive(Default)]
struct UseAliases(HashMap<String, Vec<String>>);

impl UseAliases {
    fn tree(&mut self, tree: &UseTree, mut prefix: Vec<String>) {
        match tree {
            UseTree::Path(p) => {
                prefix.push(p.ident.to_string());
                self.tree(&p.tree, prefix);
            }
            UseTree::Group(g) => {
                for item in &g.items {
                    self.tree(item, prefix.clone());
                }
            }
            UseTree::Name(n) if n.ident == "self" => {
                if let Some(last) = prefix.last() {
                    self.0.insert(last.clone(), prefix);
                }
            }
            UseTree::Name(n) => {
                prefix.push(n.ident.to_string());
                self.0.insert(n.ident.to_string(), prefix);
            }
            UseTree::Rename(r) => {
                if r.ident != "self" {
                    prefix.push(r.ident.to_string());
                }
                self.0.insert(r.rename.to_string(), prefix);
            }
            UseTree::Glob(_) => {}
        }
    }
}

impl<'ast> Visit<'ast> for UseAliases {
    fn visit_item(&mut self, item: &'ast Item) {
        if !item_attrs(item).is_some_and(test_only) {
            visit::visit_item(self, item);
        }
    }
    fn visit_impl_item(&mut self, item: &'ast ImplItem) {
        if !impl_item_attrs(item).is_some_and(test_only) {
            visit::visit_impl_item(self, item);
        }
    }
    fn visit_trait_item(&mut self, item: &'ast TraitItem) {
        if !trait_item_attrs(item).is_some_and(test_only) {
            visit::visit_trait_item(self, item);
        }
    }
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        self.tree(&item.tree, Vec::new());
    }
}

pub(crate) fn impl_item_attrs(item: &ImplItem) -> Option<&[Attribute]> {
    match item {
        ImplItem::Const(i) => Some(&i.attrs),
        ImplItem::Fn(i) => Some(&i.attrs),
        ImplItem::Type(i) => Some(&i.attrs),
        ImplItem::Macro(i) => Some(&i.attrs),
        _ => None,
    }
}

pub(crate) fn trait_item_attrs(item: &TraitItem) -> Option<&[Attribute]> {
    match item {
        TraitItem::Const(i) => Some(&i.attrs),
        TraitItem::Fn(i) => Some(&i.attrs),
        TraitItem::Type(i) => Some(&i.attrs),
        TraitItem::Macro(i) => Some(&i.attrs),
        _ => None,
    }
}

struct Collector<'a> {
    module: Vec<String>,
    library: bool,
    desktop_library: bool,
    modules: &'a HashSet<Vec<String>>,
    aliases: &'a HashMap<String, Vec<String>>,
    lines: &'a [&'a str],
    /// First lines of the enclosing statements and fns, innermost last.
    anchors: Vec<usize>,
    references: Vec<Reference>,
    /// Whether the `use` being walked is visible outside the owning feature.
    reexporting: bool,
    /// Re-exports of core or another feature: target, line and the path named.
    reexports: Vec<(String, usize, String)>,
    spawns: Vec<(String, usize)>,
    /// Unmarked names of a process `Command`: target and line.
    processes: Vec<(String, usize)>,
    /// Names of the crates Review's adapters own or that name them, and the
    /// line: which of them is allowed here is decided per file.
    adapters: Vec<(&'static str, usize)>,
    /// Unmarked statics that hold state, by name, with their lines.
    statics: Vec<(String, usize)>,
}

impl Collector<'_> {
    /// Resolves a path to the library crate, or `None` for external crates,
    /// local items and anything the file's own scope would have to decide.
    fn resolve(&self, segments: &[String], leading_colon: bool) -> Option<Vec<String>> {
        let (first, rest) = segments.split_first()?;
        if first == APP_LIBRARY {
            return Some(rest.to_vec());
        }
        if first == CORE_LIBRARY {
            return None;
        }
        if leading_colon || !self.library {
            return None;
        }
        match first.as_str() {
            "crate" => Some(rest.to_vec()),
            "self" => Some([self.module.as_slice(), rest].concat()),
            "super" => {
                let mut base = self.module.clone();
                let mut remaining = segments;
                while let Some((head, tail)) = remaining.split_first() {
                    if head != "super" {
                        break;
                    }
                    base.pop()?;
                    remaining = tail;
                }
                Some([base.as_slice(), remaining].concat())
            }
            _ => {
                let mut child = self.module.clone();
                child.push(first.clone());
                self.modules
                    .contains(&child)
                    .then(|| [self.module.as_slice(), segments].concat())
            }
        }
    }

    /// Resolves a path to the library crate, also mapping extracted feature
    /// crates (`lattice_{audio,chat,indexing,learning,llm,review,web}`) into
    /// their logical `features::<name>` path when referenced from the desktop
    /// library crate. Returns `(resolved_path, from_extracted)`.
    fn resolve_with_extracted(
        &self,
        segments: &[String],
        leading_colon: bool,
        in_use: bool,
    ) -> Option<(Vec<String>, bool)> {
        if self.desktop_library && (in_use || leading_colon || segments.len() >= 2) {
            if let Some(feature) = extracted_feature(segments) {
                let mut path = Vec::with_capacity(segments.len() + 1);
                path.push("features".to_string());
                path.push(feature.to_string());
                path.extend(segments.iter().skip(1).cloned());
                return Some((path, true));
            }
        }
        self.resolve(segments, leading_colon)
            .map(|path| (path, false))
    }

    fn reference(
        &mut self,
        segments: &[String],
        leading_colon: bool,
        glob: bool,
        in_use: bool,
        line: usize,
    ) {
        if let Some((path, from_extracted)) =
            self.resolve_with_extracted(segments, leading_colon, in_use)
        {
            let written = from_extracted.then(|| segments.to_vec());
            self.references.push(Reference {
                path,
                written,
                glob,
                line,
            });
        }
    }

    /// A name a `use` imports: a reference, and a re-export when the `use` is
    /// visible outside the owning feature and names core or another feature.
    fn use_leaf(&mut self, segments: &[String], leading_colon: bool, glob: bool, line: usize) {
        self.reference(segments, leading_colon, glob, true, line);
        self.process_command(segments, glob, line);
        self.adapter_crate(segments, true, line);
        if !self.reexporting {
            return;
        }
        let target = if segments.first().is_some_and(|s| s == CORE_LIBRARY) {
            Some(CORE_LIBRARY.to_string())
        } else {
            match self.resolve_with_extracted(segments, leading_colon, true) {
                Some((path, _)) => match (path.as_slice(), feature_of(&self.module)) {
                    ([features, other, ..], Some(owner))
                        if features == "features" && other != owner =>
                    {
                        Some(format!("features::{other}"))
                    }
                    _ => None,
                },
                None => None,
            }
        };
        if let Some(target) = target {
            let named = format!("{}{}", segments.join("::"), if glob { "::*" } else { "" });
            self.reexports.push((target, line, named));
        }
    }

    /// Whether code outside the owning feature may name what a `use` with
    /// this visibility imports: `pub`, `pub(crate)`, or a `pub(in ..)` or
    /// `pub(super)` whose scope reaches past the feature.
    fn visible_outside_feature(&self, visibility: &syn::Visibility) -> bool {
        let Some(owner) = feature_of(&self.module) else {
            return false;
        };
        match visibility {
            syn::Visibility::Inherited => false,
            syn::Visibility::Public(_) => true,
            syn::Visibility::Restricted(restricted) => {
                let scope: Vec<String> = restricted
                    .path
                    .segments
                    .iter()
                    .map(|segment| segment.ident.to_string())
                    .collect();
                self.resolve(&scope, false)
                    .is_none_or(|scope| feature_of(&scope) != Some(owner))
            }
        }
    }

    /// A non-`use` path: a reference, and possibly a spawn call.
    fn expression_path(&mut self, segments: &[String], leading_colon: bool, line: usize) {
        self.reference(segments, leading_colon, false, false, line);
        let (expanded, single_crate_alias) = match segments.split_first() {
            Some((first, rest)) if !leading_colon => match self.aliases.get(first) {
                Some(alias) => {
                    let expanded = [alias.as_slice(), rest].concat();
                    let expanded_feature = extracted_feature(&expanded);
                    let cross_feature_crate_alias = alias.len() == 1
                        && expanded.len() >= 2
                        && expanded_feature.is_some()
                        && expanded_feature != extracted_feature(alias);
                    (expanded, cross_feature_crate_alias)
                }
                None => (segments.to_vec(), false),
            },
            _ => (segments.to_vec(), false),
        };
        if single_crate_alias {
            self.reference(&expanded, false, false, false, line);
        }
        self.process_command(&expanded, false, line);
        self.adapter_crate(&expanded, false, line);
        let Some(spawn) = RAW_SPAWNS.iter().find(|spawn| {
            spawn.len() == expanded.len() && spawn.iter().zip(&expanded).all(|(a, b)| a == b)
        }) else {
            return;
        };
        if !self.marked(line, SPAWN_MARKER) {
            self.spawns.push((spawn.join("::"), line));
        }
    }

    /// Whether the site, or a statement or fn around it, carries the marker.
    fn marked(&self, line: usize, marker: &str) -> bool {
        self.anchors
            .iter()
            .chain(std::iter::once(&line))
            .any(|&anchor| marked_above(self.lines, anchor, marker))
    }

    /// A path (already expanded through the file's `use`s) that names a
    /// process `Command`, unless marked as a launch that outlives Lattice.
    fn process_command(&mut self, path: &[String], glob: bool, line: usize) {
        if let Some(target) = process_command_target(path, glob) {
            if !self.marked(line, PROCESS_MARKER) {
                self.processes.push((target, line));
            }
        }
    }

    /// A path (already expanded through the file's `use`s) that starts at one
    /// of the adapter crates. A bare name in an expression is a local that
    /// happens to share it, so only a `use` or a path of two or more segments
    /// counts.
    fn adapter_crate(&mut self, path: &[String], in_use: bool, line: usize) {
        if path.len() < 2 && !in_use {
            return;
        }
        let named = path.first().and_then(|first| {
            ADAPTER_NAMED
                .iter()
                .copied()
                .find(|name| *name == first.as_str())
        });
        if let Some(name) = named {
            self.adapters.push((name, line));
        }
    }

    /// A static that holds state, unless marked as deliberately global.
    fn state(&mut self, name: String, line: usize) {
        if !marked_above(self.lines, line, STATE_MARKER) {
            self.statics.push((name, line));
        }
    }

    fn use_tree(&mut self, tree: &UseTree, mut prefix: Vec<String>, leading_colon: bool) {
        match tree {
            UseTree::Path(p) => {
                prefix.push(p.ident.to_string());
                self.use_tree(&p.tree, prefix, leading_colon);
            }
            UseTree::Group(g) => {
                for item in &g.items {
                    self.use_tree(item, prefix.clone(), leading_colon);
                }
            }
            UseTree::Name(n) => {
                if n.ident != "self" {
                    prefix.push(n.ident.to_string());
                }
                self.use_leaf(&prefix, leading_colon, false, n.ident.span().start().line);
            }
            UseTree::Rename(r) => {
                if r.ident != "self" {
                    prefix.push(r.ident.to_string());
                }
                self.use_leaf(&prefix, leading_colon, false, r.ident.span().start().line);
            }
            UseTree::Glob(g) => {
                self.use_leaf(&prefix, leading_colon, true, g.star_token.span.start().line);
            }
        }
    }

    fn anchored(&mut self, line: usize, visit: impl FnOnce(&mut Self)) {
        self.anchors.push(line);
        visit(self);
        self.anchors.pop();
    }
}

/// `std::process::Command` or `tokio::process::Command` when the path names it
/// (or anything below it), or the module's glob import, which brings it in.
fn process_command_target(path: &[String], glob: bool) -> Option<String> {
    let [root, module, rest @ ..] = path else {
        return None;
    };
    if !(root == "std" || root == "tokio") || module != "process" {
        return None;
    }
    match (glob, rest.first()) {
        (true, None) => Some(format!("{root}::process::*")),
        (false, Some(name)) if name == "Command" => Some(format!("{root}::process::Command")),
        _ => None,
    }
}

/// True when the comment and attribute lines directly above `line` (1-based)
/// include `// <marker> <reason>`, such as `// raw-spawn: <reason>`.
fn marked_above(lines: &[&str], line: usize, marker: &str) -> bool {
    let mut index = line.saturating_sub(1);
    while index > 0 {
        index -= 1;
        let text = lines.get(index).map_or("", |l| l.trim_start());
        if let Some(comment) = text.strip_prefix("//") {
            if comment
                .trim_start()
                .strip_prefix(marker)
                .is_some_and(|reason| !reason.trim().is_empty())
            {
                return true;
            }
        } else if !text.starts_with("#[") {
            return false;
        }
    }
    false
}

impl<'ast> Visit<'ast> for Collector<'_> {
    fn visit_item(&mut self, item: &'ast Item) {
        if !item_attrs(item).is_some_and(test_only) {
            visit::visit_item(self, item);
        }
    }
    fn visit_impl_item(&mut self, item: &'ast ImplItem) {
        if !impl_item_attrs(item).is_some_and(test_only) {
            visit::visit_impl_item(self, item);
        }
    }
    fn visit_trait_item(&mut self, item: &'ast TraitItem) {
        if !trait_item_attrs(item).is_some_and(test_only) {
            visit::visit_trait_item(self, item);
        }
    }
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if item.content.is_some() {
            self.module.push(item.ident.to_string());
            visit::visit_item_mod(self, item);
            self.module.pop();
        }
    }
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        let line = item.sig.span().start().line;
        self.anchored(line, |this| visit::visit_item_fn(this, item));
    }
    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        let line = item.sig.span().start().line;
        self.anchored(line, |this| visit::visit_impl_item_fn(this, item));
    }
    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        let line = item.sig.span().start().line;
        self.anchored(line, |this| visit::visit_trait_item_fn(this, item));
    }
    fn visit_stmt(&mut self, stmt: &'ast syn::Stmt) {
        if let syn::Stmt::Local(local) = stmt {
            if test_only(&local.attrs) {
                return;
            }
        }
        let line = stmt.span().start().line;
        self.anchored(line, |this| visit::visit_stmt(this, stmt));
    }
    fn visit_item_extern_crate(&mut self, item: &'ast syn::ItemExternCrate) {
        let segments = [item.ident.to_string()];
        let line = item.ident.span().start().line;
        self.reference(&segments, false, false, true, line);
        self.adapter_crate(&segments, true, line);
    }
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        self.reexporting = self.visible_outside_feature(&item.vis);
        self.use_tree(&item.tree, Vec::new(), item.leading_colon.is_some());
        self.reexporting = false;
    }
    fn visit_item_static(&mut self, item: &'ast syn::ItemStatic) {
        let mutable = matches!(item.mutability, syn::StaticMutability::Mut(_));
        if mutable || !(plain_data(&item.ty) || derived_constant(&item.ty)) {
            // The `static` keyword's line, so a marker may sit between the
            // static and its doc comment.
            self.state(item.ident.to_string(), item.static_token.span.start().line);
        }
        visit::visit_item_static(self, item);
    }
    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        self.expression_path(
            &segments,
            path.leading_colon.is_some(),
            path.span().start().line,
        );
        visit::visit_path(self, path);
    }
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        visit::visit_macro(self, mac);
        if let Some(name) = mac
            .path
            .segments
            .last()
            .map(|segment| segment.ident.to_string())
            .filter(|name| STATE_MACROS.contains(&name.as_str()))
        {
            self.state(format!("{name}!"), mac.path.span().start().line);
        }
        for (segments, leading_colon, line) in token_paths(mac.tokens.clone()) {
            self.expression_path(&segments, leading_colon, line);
        }
    }
}

/// `a::b::c` sequences in unparsed macro input, with their first line.
pub(crate) fn token_paths(tokens: TokenStream) -> Vec<(Vec<String>, bool, usize)> {
    struct Paths {
        out: Vec<(Vec<String>, bool, usize)>,
        current: Vec<String>,
        leading_colon: bool,
        line: usize,
        half_separator: bool,
        separator: bool,
    }
    impl Paths {
        fn flush(&mut self) {
            if !self.current.is_empty() {
                self.out.push((
                    std::mem::take(&mut self.current),
                    self.leading_colon,
                    self.line,
                ));
            }
            self.leading_colon = false;
            self.half_separator = false;
            self.separator = false;
        }
        fn walk(&mut self, tokens: TokenStream) {
            for tree in tokens {
                match tree {
                    TokenTree::Ident(ident) => {
                        let continues =
                            self.separator && (!self.current.is_empty() || self.leading_colon);
                        if !continues {
                            self.flush();
                            self.line = ident.span().start().line;
                        }
                        self.current.push(ident.to_string());
                        self.separator = false;
                    }
                    TokenTree::Punct(punct) if punct.as_char() == ':' => {
                        if self.half_separator {
                            self.half_separator = false;
                            if self.current.is_empty() {
                                self.leading_colon = true;
                                self.line = punct.span().start().line;
                            }
                            self.separator = true;
                        } else if punct.spacing() == Spacing::Joint && !self.separator {
                            self.half_separator = true;
                        } else {
                            self.flush();
                        }
                    }
                    TokenTree::Group(group) => {
                        self.flush();
                        self.walk(group.stream());
                    }
                    _ => self.flush(),
                }
            }
            self.flush();
        }
    }
    let mut paths = Paths {
        out: Vec::new(),
        current: Vec::new(),
        leading_colon: false,
        line: 0,
        half_separator: false,
        separator: false,
    };
    paths.walk(tokens);
    paths.out
}

pub fn counts(findings: &[Finding]) -> Counts {
    let mut counts = Counts::new();
    for finding in findings {
        *counts.entry(finding.key.clone()).or_default() += 1;
    }
    counts
}

/// The feature-edge graph: each feature and the features it references.
fn feature_graph(counts: &Counts) -> BTreeMap<&str, BTreeSet<&str>> {
    let mut graph: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for key in counts.keys().filter(|key| key.rule == FEATURE_EDGE) {
        graph
            .entry(key.subject.as_str())
            .or_default()
            .insert(key.target.as_str());
    }
    graph
}

/// Every feature `from` reaches through one or more edges. `from` itself is
/// included only when a cycle leads back to it.
fn reachable<'a>(graph: &BTreeMap<&'a str, BTreeSet<&'a str>>, from: &'a str) -> BTreeSet<&'a str> {
    let mut seen = BTreeSet::new();
    let mut queue = vec![from];
    while let Some(node) = queue.pop() {
        for &next in graph.get(node).into_iter().flatten() {
            if seen.insert(next) {
                queue.push(next);
            }
        }
    }
    seen
}

/// `feature-cycle` entries for the feature edges in `counts`: one per edge
/// whose target reaches back to its subject, counted by how many features
/// share the subject's strongly connected component.
pub fn cycle_counts(counts: &Counts) -> Counts {
    let graph = feature_graph(counts);
    let reach: BTreeMap<&str, BTreeSet<&str>> = graph
        .keys()
        .map(|&node| (node, reachable(&graph, node)))
        .collect();
    let reaches = |from: &str, to: &str| reach.get(from).is_some_and(|nodes| nodes.contains(to));
    let mut cycles = Counts::new();
    for (&from, targets) in &graph {
        for &to in targets {
            if !reaches(to, from) {
                continue;
            }
            let component = reach
                .get(from)
                .into_iter()
                .flatten()
                .filter(|&&node| reaches(node, from))
                .count();
            cycles.insert(Key::new(FEATURE_CYCLE, from, to), component);
        }
    }
    cycles
}

/// The shortest route the edge `from -> to` takes back to `from`, written out
/// as `from -> to -> ... -> from`, or `None` when the edge closes no cycle.
pub fn cycle_route(counts: &Counts, from: &str, to: &str) -> Option<String> {
    let graph = feature_graph(counts);
    let mut parent: BTreeMap<&str, &str> = BTreeMap::new();
    let mut queue = std::collections::VecDeque::from([to]);
    let mut seen = BTreeSet::from([to]);
    while let Some(node) = queue.pop_front() {
        if node == from {
            let mut route = vec![from];
            let mut step = from;
            while step != to {
                step = parent.get(step)?;
                route.push(step);
            }
            route.push(from);
            route.reverse();
            return Some(route.join(" -> "));
        }
        for &next in graph.get(node).into_iter().flatten() {
            if seen.insert(next) {
                parent.insert(next, node);
                queue.push_back(next);
            }
        }
    }
    None
}

pub fn parse_baseline(text: &str) -> Result<Counts, String> {
    let mut counts = Counts::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [rule, subject, target, count] = fields[..] else {
            return Err(format!(
                "baseline line {}: expected `<rule> <subject> <target> <count>`",
                index + 1
            ));
        };
        if !RULES.contains(&rule) {
            return Err(format!("baseline line {}: unknown rule {rule}", index + 1));
        }
        if ZERO_RULES.contains(&rule) {
            return Err(format!(
                "baseline line {}: {rule} is held at zero and cannot be baselined",
                index + 1
            ));
        }
        let count = count
            .parse::<usize>()
            .ok()
            .filter(|&count| count > 0)
            .ok_or_else(|| format!("baseline line {}: count must be positive", index + 1))?;
        if counts
            .insert(Key::new(rule, subject, target), count)
            .is_some()
        {
            return Err(format!("baseline line {}: duplicate entry", index + 1));
        }
    }
    Ok(counts)
}

pub fn render_baseline(counts: &Counts) -> String {
    let mut text = HEADER.to_string();
    for rule in RULES.iter().filter(|rule| !ZERO_RULES.contains(rule)) {
        let lines: Vec<String> = counts
            .iter()
            .filter(|(key, _)| key.rule == *rule)
            .map(|(key, count)| format!("{} {} {} {count}\n", key.rule, key.subject, key.target))
            .collect();
        if !lines.is_empty() {
            text.push('\n');
            text.extend(lines);
        }
    }
    text
}

#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    New { now: usize },
    Rose { was: usize, now: usize },
    Shrank { was: usize, now: usize },
}

pub fn compare(baseline: &Counts, current: &Counts) -> Vec<(Key, Change)> {
    let mut changes = Vec::new();
    for (key, &now) in current {
        match baseline.get(key) {
            None => changes.push((key.clone(), Change::New { now })),
            Some(&was) if now > was => changes.push((key.clone(), Change::Rose { was, now })),
            Some(&was) if now < was => changes.push((key.clone(), Change::Shrank { was, now })),
            Some(_) => {}
        }
    }
    for (key, &was) in baseline {
        if !current.contains_key(key) {
            changes.push((key.clone(), Change::Shrank { was, now: 0 }));
        }
    }
    changes.sort_by(|a, b| a.0.cmp(&b.0));
    changes
}

fn summary(counts: &Counts) -> String {
    RULES
        .iter()
        .map(|rule| {
            let (entries, total) = counts
                .iter()
                .filter(|(key, _)| key.rule == *rule)
                .fold((0, 0), |(entries, total), (_, count)| {
                    (entries + 1, total + count)
                });
            if *rule == FEATURE_CYCLE {
                format!("{rule} {entries} edges")
            } else {
                format!("{rule} {total} in {entries} entries")
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// The checker's data files.
pub struct Files<'a> {
    pub baseline: &'a Path,
    /// The feature graph allowlist.
    pub feature_graph: &'a Path,
    /// Library crates' source roots, checked with their directory name as prefix.
    pub libraries: &'a [&'a Path],
}

/// What the rules find in the tree, before and after the allowlist.
struct Current {
    found: Vec<Finding>,
    /// Counts the baseline is compared with: allowed edges removed, cycles
    /// derived from every edge, allowed or not.
    counts: Counts,
    allowed: Vec<feature_graph::Allowed>,
    /// The references each allowed edge still has.
    allowed_counts: Counts,
}

fn current(
    roots: &[&Path],
    libraries: &[&Path],
    feature_graph_path: &Path,
) -> Result<Current, Error> {
    let allowed = feature_graph::load(feature_graph_path)?;
    let found = findings(roots, libraries)?;
    let mut counts = counts(&found);
    let cycles = cycle_counts(&counts);
    let allowed_counts = feature_graph::take_allowed(&mut counts, &allowed);
    counts.extend(cycles);
    Ok(Current {
        found,
        counts,
        allowed,
        allowed_counts,
    })
}

fn read_baseline(path: &Path) -> Result<Counts, Error> {
    let text = fs::read_to_string(path)
        .map_err(|e| format!("{}: {e}; run `{REGENERATE}` to create it", path.display()))?;
    Ok(parse_baseline(&text).map_err(|e| format!("{}: {e}", path.display()))?)
}

/// Fails each allowed edge on a cycle of allowed edges, and each allowed edge
/// with no references left.
fn check_feature_graph(current: &Current, path: &Path, failures: &mut usize) {
    for route in feature_graph::cycles(&current.allowed) {
        *failures += 1;
        eprintln!(
            "VIOLATION: {}: the allowed edges form a cycle: {route}",
            path.display()
        );
    }
    for edge in &current.allowed {
        if !current.allowed_counts.contains_key(&edge.key()) {
            *failures += 1;
            eprintln!(
                "STALE: {}: allowed edge {} -> {} has no references left; delete its line",
                path.display(),
                edge.subject,
                edge.target
            );
        }
    }
}

/// Fails every entry of a rule held at zero, with its sites. Nothing is
/// baselined for these rules, so a write reports them too.
fn check_zero_rules(current: &Counts, found: &[Finding], failures: &mut usize) {
    for (key, count) in current.iter().filter(|(key, _)| held_at_zero(key)) {
        *failures += 1;
        if key.rule == LEGACY_ITEM_IMPORT {
            eprintln!(
                "VIOLATION: {key}: {count} import(s); import the module \
                 (`use ...::model_contract::legacy;`) and write `legacy::...` at every use, \
                 never an item, a glob or `legacy as other`: those hide uses from old-model-call"
            );
        } else if key.rule == ADAPTER_CRATE_IMPORT {
            eprintln!(
                "VIOLATION: {key}: {count} reference(s); gix and imara_diff belong to \
                 crates/lattice-git, reqwest in Review's forge code to crates/lattice-forge, \
                 and only interfaces/di may name lattice_git or lattice_forge. Go through the \
                 core port instead"
            );
        } else {
            eprintln!(
                "VIOLATION: {key}: {count} reference(s); {} is held at zero. Depend on a core \
                 port or move the code; only one feature built on a lower-level one may be \
                 allowed in feature-graph.txt",
                key.rule
            );
        }
        for finding in found.iter().filter(|finding| finding.key == *key) {
            eprintln!("    at {}", finding.location);
        }
    }
}

fn held_at_zero(key: &Key) -> bool {
    ZERO_RULES.contains(&key.rule.as_str())
}

pub fn check(
    roots: &[&Path],
    files: &Files,
    write: bool,
    failures: &mut usize,
) -> Result<(), Error> {
    let baseline_path = files.baseline;
    let current_tree = current(roots, files.libraries, files.feature_graph)?;
    check_feature_graph(&current_tree, files.feature_graph, failures);
    let Current {
        found,
        counts: current,
        allowed_counts,
        ..
    } = current_tree;
    check_zero_rules(&current, &found, failures);
    if write {
        fs::write(baseline_path, render_baseline(&current))?;
        println!("Wrote {} ({}).", baseline_path.display(), summary(&current));
        return Ok(());
    }
    let baseline = read_baseline(baseline_path)?;
    let ratcheted: Counts = current
        .iter()
        .filter(|(key, _)| !held_at_zero(key))
        .map(|(key, &count)| (key.clone(), count))
        .collect();
    let mut shrank = 0;
    for (key, change) in compare(&baseline, &ratcheted) {
        *failures += 1;
        let cycle = key.rule == FEATURE_CYCLE;
        match change {
            Change::New { now } if cycle => {
                eprintln!(
                    "VIOLATION: {key}: closes a cycle through {now} features, not in the baseline"
                );
            }
            Change::Rose { was, now } if cycle => {
                eprintln!(
                    "VIOLATION: {key}: its cycle now spans {now} features, baseline allows {was}"
                );
            }
            Change::New { now } => {
                eprintln!("VIOLATION: {key}: {now} new reference(s), not in the baseline");
            }
            Change::Rose { was, now } => {
                eprintln!("VIOLATION: {key}: {now} references, baseline allows {was}");
            }
            Change::Shrank { was, now } => {
                shrank += 1;
                eprintln!("STALE: {key}: baseline records {was}, the code now has {now}");
                continue;
            }
        }
        // A cycle entry points at the references behind its edge.
        let site = if cycle {
            if let Some(route) = cycle_route(&current, &key.subject, &key.target) {
                eprintln!("    cycle {route}");
            }
            Key::new(FEATURE_EDGE, key.subject.clone(), key.target.clone())
        } else {
            key
        };
        for finding in found.iter().filter(|finding| finding.key == site) {
            eprintln!("    at {}", finding.location);
        }
    }
    if shrank != 0 {
        eprintln!(
            "{shrank} baseline entr{} shrank. Run `{REGENERATE}` and commit the smaller baseline.",
            if shrank == 1 { "y" } else { "ies" }
        );
    }
    println!(
        "Ratchet: {}; feature-graph allows {} edges ({} references).",
        summary(&current),
        allowed_counts.len(),
        allowed_counts.values().sum::<usize>()
    );
    Ok(())
}

/// Whether a key's subject is the one `--list` asked for: the exact subject,
/// a feature by its bare name, or a directory of files.
fn subject_matches(subject: &str, wanted: &str) -> bool {
    let directory = format!("{}/", wanted.trim_end_matches('/'));
    subject == wanted
        || subject.strip_prefix("features::") == Some(wanted)
        || subject.starts_with(&directory)
}

/// Every finding of `rule`, grouped by entry with its locations, and whether
/// the baseline or the allowlist covers it. Returns the text to print.
pub fn list(
    roots: &[&Path],
    files: &Files,
    rule: &str,
    subject: Option<&str>,
) -> Result<String, Error> {
    if !RULES.contains(&rule) {
        return Err(format!("unknown rule {rule}; the rules are {}", RULES.join(", ")).into());
    }
    let current = current(roots, files.libraries, files.feature_graph)?;
    let baseline = read_baseline(files.baseline)?;
    let wanted =
        |key: &Key| key.rule == rule && subject.is_none_or(|s| subject_matches(&key.subject, s));
    let mut entries: BTreeMap<&Key, usize> = BTreeMap::new();
    for (key, &count) in current.counts.iter().chain(&current.allowed_counts) {
        if wanted(key) {
            entries.insert(key, count);
        }
    }
    let mut text = String::new();
    let mut total = 0;
    for (key, count) in &entries {
        total += count;
        let status = if current.allowed_counts.contains_key(*key) {
            "allowed by feature-graph.txt".to_string()
        } else if held_at_zero(key) {
            "held at zero".to_string()
        } else {
            baseline
                .get(*key)
                .map_or("not in the baseline".to_string(), |was| {
                    format!("baseline {was}")
                })
        };
        text.push_str(&format!("{key}: {count} ({status})\n"));
        // A cycle entry's sites are the references behind its edge.
        let site = if key.rule == FEATURE_CYCLE {
            // Every edge, allowed or not, as the cycles were derived.
            let edges = counts(&current.found);
            if let Some(route) = cycle_route(&edges, &key.subject, &key.target) {
                text.push_str(&format!("    cycle {route}\n"));
            }
            Key::new(FEATURE_EDGE, key.subject.clone(), key.target.clone())
        } else {
            (*key).clone()
        };
        for finding in current.found.iter().filter(|finding| finding.key == site) {
            text.push_str(&format!("    at {}\n", finding.location));
        }
    }
    text.push_str(&if rule == FEATURE_CYCLE {
        format!("{rule}: {} edges.\n", entries.len())
    } else {
        format!("{rule}: {total} in {} entries.\n", entries.len())
    });
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(relative: &str, module: &[&str], text: &str) -> SourceFile {
        SourceFile {
            relative: relative.to_string(),
            prefix: String::new(),
            module: module.iter().map(|s| s.to_string()).collect(),
            library: true,
            source: text.to_string(),
            ast: syn::parse_file(text).unwrap(),
        }
    }

    fn modules(paths: &[&[&str]]) -> HashSet<Vec<String>> {
        paths
            .iter()
            .map(|path| path.iter().map(|s| s.to_string()).collect())
            .collect()
    }

    fn counted(
        file: &SourceFile,
        known: &HashSet<Vec<String>>,
    ) -> Vec<(String, String, String, usize)> {
        counts(&file_findings(file, known))
            .into_iter()
            .map(|(key, count)| (key.rule, key.subject, key.target, count))
            .collect()
    }

    fn row(
        rule: &str,
        subject: &str,
        target: &str,
        count: usize,
    ) -> (String, String, String, usize) {
        (rule.into(), subject.into(), target.into(), count)
    }

    #[test]
    fn infrastructure_naming_a_feature_counts_per_feature_and_skips_tests() {
        let file = source(
            "infrastructure/events/mod.rs",
            &["infrastructure", "events"],
            r#"
            pub use crate::features::conversation::ChatEvent;
            use crate::{features::{search::Hit, search::Query}, shared::Error};
            fn emit() { super::super::features::web::fetch(); }
            #[cfg(test)] mod tests { use crate::features::qa::Fixture; }
            "#,
        );
        assert_eq!(
            counted(
                &file,
                &modules(&[&["infrastructure"], &["infrastructure", "events"]])
            ),
            vec![
                row(
                    INFRASTRUCTURE_IMPORTS_FEATURE,
                    "infrastructure/events/mod.rs",
                    "features::conversation",
                    1
                ),
                row(
                    INFRASTRUCTURE_IMPORTS_FEATURE,
                    "infrastructure/events/mod.rs",
                    "features::search",
                    2
                ),
                row(
                    INFRASTRUCTURE_IMPORTS_FEATURE,
                    "infrastructure/events/mod.rs",
                    "features::web",
                    1
                ),
            ]
        );
    }

    #[test]
    fn feature_edges_count_cross_feature_references_including_relative_ones() {
        let file = source(
            "features/conversation/chat/turn.rs",
            &["features", "conversation", "chat", "turn"],
            r#"
            use crate::features::{qa::Starter, conversation::Own, web::{Page, Fetch}};
            use super::super::super::web::Archive;
            fn run() { crate::features::qa::answer(); let _ = format!("{}", crate::features::web::NAME); }
            #[cfg(test)] fn helper() { crate::features::search::query(); }
            "#,
        );
        assert_eq!(
            counted(&file, &HashSet::new()),
            vec![
                row(FEATURE_EDGE, "features::conversation", "features::qa", 2),
                row(FEATURE_EDGE, "features::conversation", "features::web", 4),
            ]
        );
    }

    #[test]
    fn container_imports_are_violations_outside_adapter_files() {
        let text = r#"
            use crate::interfaces::di::Container;
            use crate::interfaces::{dto::Request, Container as Wired};
            fn build(c: &crate::Container) {}
        "#;
        let business = source(
            "features/conversation/synthesis.rs",
            &["features", "conversation", "synthesis"],
            text,
        );
        assert_eq!(
            counted(&business, &HashSet::new()),
            vec![row(
                CONTAINER_IMPORT,
                "features/conversation/synthesis.rs",
                CONTAINER_TARGET,
                3
            )]
        );
        let plugin = source(
            "features/conversation/plugin.rs",
            &["features", "conversation", "plugin"],
            text,
        );
        assert!(counted(&plugin, &HashSet::new()).is_empty());
    }

    #[test]
    fn container_allowlist_covers_plugin_command_di_desktop_bootstrap_and_interfaces_files() {
        for allowed in [
            "features/backup/plugin.rs",
            "features/learning/plugin/sources.rs",
            "features/learning/plugin_commands.rs",
            "features/tags/commands.rs",
            "features/backup/commands/create.rs",
            "features/backup/di.rs",
            "features/conversation/di/mod.rs",
            "features/explorer/desktop.rs",
            "bootstrap/app.rs",
            "bootstrap/shutdown.rs",
            "interfaces/di/modules.rs",
            "main.rs",
            "lib.rs",
            "bin/export_bindings/main.rs",
            "desktop_e2e/learning_runtime_self_test.rs",
        ] {
            assert!(may_import_container(allowed), "{allowed} should be allowed");
        }
        for denied in [
            "features/conversation/synthesis.rs",
            "features/qa/starters.rs",
            "infrastructure/services/mod.rs",
            "infrastructure/setup/database.rs",
            "features/explorer/folders.rs",
            "shared/runtime/background.rs",
        ] {
            assert!(!may_import_container(denied), "{denied} should be denied");
        }
    }

    #[test]
    fn composition_root_references_are_violations_outside_entry_points() {
        let text = r#"
            use crate::bootstrap::graceful_shutdown;
            use crate::{bootstrap as root, interfaces::dto::Request};
            fn quit(app: &AppHandle) { crate::bootstrap::graceful_shutdown(app); }
            #[cfg(test)] mod tests { use crate::bootstrap::initialize_app; }
        "#;
        for (relative, module) in [
            (
                "features/download/plugin.rs",
                &["features", "download", "plugin"][..],
            ),
            (
                "infrastructure/setup/database.rs",
                &["infrastructure", "setup", "database"],
            ),
            (
                "interfaces/di/container.rs",
                &["interfaces", "di", "container"],
            ),
        ] {
            assert_eq!(
                counted(&source(relative, module, text), &HashSet::new()),
                vec![row(COMPOSITION_ROOT_IMPORT, relative, COMPOSITION_ROOT, 3)],
                "{relative}"
            );
        }
        let wiring = source("bootstrap/app.rs", &["bootstrap", "app"], text);
        assert!(counted(&wiring, &HashSet::new()).is_empty());

        let entry = "use lattice::bootstrap; fn main() { bootstrap::initialize_app(); }";
        for relative in ["main.rs", "bin/tool.rs"] {
            let mut binary = source(relative, &[], entry);
            binary.library = false;
            assert!(counted(&binary, &HashSet::new()).is_empty(), "{relative}");
        }
        let mut e2e = source(
            "desktop_e2e/self_test.rs",
            &["desktop_e2e", "self_test"],
            "use lattice::bootstrap::graceful_shutdown;",
        );
        e2e.library = false;
        assert_eq!(
            counted(&e2e, &HashSet::new()),
            vec![row(
                COMPOSITION_ROOT_IMPORT,
                "desktop_e2e/self_test.rs",
                COMPOSITION_ROOT,
                1
            )]
        );
    }

    #[test]
    fn composition_root_allowlist_is_the_entry_points_and_the_root_itself() {
        for allowed in [
            "main.rs",
            "lib.rs",
            "bin/tool.rs",
            "bin/export_bindings/main.rs",
            "bootstrap/mod.rs",
            "bootstrap/app.rs",
            "bootstrap.rs",
        ] {
            assert!(
                may_import_composition_root(allowed),
                "{allowed} should be allowed"
            );
        }
        for denied in [
            "features/backup/plugin.rs",
            "features/conversation/di/mod.rs",
            "features/bootstrap/mod.rs",
            "interfaces/di/container.rs",
            "infrastructure/setup/database.rs",
            "desktop_e2e/learning_runtime_self_test.rs",
            "plugins.rs",
        ] {
            assert!(
                !may_import_composition_root(denied),
                "{denied} should be denied"
            );
        }
    }

    #[test]
    fn raw_spawns_are_found_through_imports_and_macros_unless_marked() {
        let file = source(
            "features/search/engine/profiler.rs",
            &["features", "search", "engine", "profiler"],
            r#"
use std::thread;
use tokio::task::{self, JoinHandle};
use tauri::async_runtime::spawn as detach;

fn unmarked() {
    thread::spawn(|| {});
    task::spawn(async {});
    detach(async {});
    tokio::select! { _ = async { tokio::spawn(async {}) } => {} }
}

fn statement_marked() {
    // raw-spawn: the watcher outlives every caller
    let handle = tokio::spawn(async {});
}

/// Docs stay between the marker and the signature.
// raw-spawn: process-wide sampler
#[inline]
fn function_marked() {
    std::thread::spawn(|| {});
}

fn empty_reason_is_not_a_marker() {
    // raw-spawn:
    tokio::spawn(async {});
}

#[cfg(test)]
mod tests { fn run() { tokio::spawn(async {}); } }
            "#,
        );
        let spawns: Vec<_> = file_findings(&file, &HashSet::new())
            .into_iter()
            .map(|finding| format!("{} {}", finding.key.target, finding.location))
            .collect();
        assert_eq!(
            spawns,
            vec![
                "std::thread::spawn features/search/engine/profiler.rs:7",
                "tokio::task::spawn features/search/engine/profiler.rs:8",
                "tauri::async_runtime::spawn features/search/engine/profiler.rs:9",
                "tokio::spawn features/search/engine/profiler.rs:10",
                "tokio::spawn features/search/engine/profiler.rs:27",
            ]
        );
    }

    #[test]
    fn direct_spawn_paths_are_violations_but_test_modules_are_not() {
        let targets = |text: &str| -> Vec<String> {
            file_findings(
                &source("features/x.rs", &["features", "x"], text),
                &HashSet::new(),
            )
            .into_iter()
            .map(|finding| finding.key.target)
            .collect()
        };
        assert_eq!(
            targets("fn run() { tokio::spawn(async {}); }"),
            vec!["tokio::spawn"]
        );
        assert_eq!(
            targets("fn run() { tauri::async_runtime::spawn(async {}); }"),
            vec!["tauri::async_runtime::spawn"]
        );
        assert!(
            targets("#[cfg(test)] mod tests { fn run() { tokio::spawn(async {}); } }").is_empty()
        );
    }

    #[test]
    fn the_shared_runtime_may_spawn_directly() {
        let file = source(
            "shared/runtime/background.rs",
            &["shared", "runtime", "background"],
            "fn run() { tokio::spawn(async {}); }",
        );
        assert!(file_findings(&file, &HashSet::new()).is_empty());
    }

    fn process_commands(relative: &str, text: &str) -> Vec<String> {
        file_findings(&source(relative, &["features", "x"], text), &HashSet::new())
            .into_iter()
            .filter(|finding| finding.key.rule == RAW_PROCESS)
            .map(|finding| format!("{} {}", finding.key.target, finding.location))
            .collect()
    }

    #[test]
    fn process_commands_are_found_through_every_way_of_naming_them() {
        let found = process_commands(
            "features/x.rs",
            r#"
use std::process::Command;
use std::process::Command as Cmd;
use std::process;
use tokio::process::{self as tp, Child};
use std::process::*;
use tokio::process::*;

fn run() {
    std::process::Command::new("a");
    tokio::process::Command::new("b");
    Command::new("c");
    Cmd::new("d");
    process::Command::new("e");
    tp::Command::new("f");
    let _ = std::process::exit;
    let _ = std::process::id();
    let _: Option<std::process::Stdio> = None;
    let _: Option<Child> = None;
}
            "#,
        );
        assert_eq!(
            found,
            vec![
                "std::process::Command features/x.rs:2",
                "std::process::Command features/x.rs:3",
                "std::process::* features/x.rs:6",
                "tokio::process::* features/x.rs:7",
                "std::process::Command features/x.rs:10",
                "tokio::process::Command features/x.rs:11",
                "std::process::Command features/x.rs:12",
                "std::process::Command features/x.rs:13",
                "std::process::Command features/x.rs:14",
                "tokio::process::Command features/x.rs:15",
            ]
        );
    }

    #[test]
    fn process_commands_may_be_marked_as_launches_that_outlive_lattice() {
        let found = process_commands(
            "infrastructure/reveal.rs",
            r#"
fn statement_marked() {
    // detached-process: the file manager keeps running after Lattice quits
    let _ = std::process::Command::new("open").spawn();
}

/// Docs stay between the marker and the signature.
// detached-process: the opened app keeps running after Lattice quits
#[cfg(unix)]
fn function_marked() {
    use std::process::Command;
    Command::new("xdg-open").spawn().ok();
}

fn empty_reason_is_not_a_marker() {
    // detached-process:
    std::process::Command::new("x");
}

fn other_marker_is_not_a_marker() {
    // raw-spawn: not this rule's marker
    std::process::Command::new("y");
}
            "#,
        );
        assert_eq!(
            found,
            vec![
                "std::process::Command infrastructure/reveal.rs:17",
                "std::process::Command infrastructure/reveal.rs:22",
            ]
        );
    }

    #[test]
    fn process_commands_are_exempt_in_test_code_and_the_process_builder() {
        let text = "fn run() { std::process::Command::new(\"a\"); }";
        assert_eq!(process_commands("features/x.rs", text).len(), 1);
        assert!(process_commands(
            "features/x.rs",
            "#[cfg(test)] mod tests { use std::process::Command; fn run() { Command::new(\"a\"); } }"
        )
        .is_empty());
        assert!(process_commands(
            "features/x.rs",
            "#[cfg(test)] fn run() { std::process::Command::new(\"a\"); }"
        )
        .is_empty());
        for builder in [
            "shared/process.rs",
            "shared/process/windows.rs",
            "shared/process/tests.rs",
        ] {
            assert!(process_commands(builder, text).is_empty(), "{builder}");
        }
        assert_eq!(process_commands("shared/processing.rs", text).len(), 1);
    }

    #[test]
    fn raw_process_is_held_at_zero() {
        assert!(ZERO_RULES.contains(&RAW_PROCESS));
        assert!(RULES.contains(&RAW_PROCESS));
        assert!(parse_baseline("raw-process features/x.rs std::process::Command 1").is_err());
    }

    fn adapter_imports(prefix: &str, relative: &str, text: &str) -> Vec<String> {
        let mut file = source(relative, &["x"], text);
        file.prefix = prefix.to_string();
        file_findings(&file, &HashSet::new())
            .into_iter()
            .filter(|finding| finding.key.rule == ADAPTER_CRATE_IMPORT)
            .map(|finding| format!("{} {}", finding.key.target, finding.location))
            .collect()
    }

    #[test]
    fn gix_and_imara_diff_are_named_only_inside_lattice_git() {
        let text = "use gix::bstr::ByteSlice;
use imara_diff::{Algorithm, Diff};
fn run() {
    gix::open(\"x\");
    let _: Option<gix::Repository> = None;
}";
        assert_eq!(
            adapter_imports("", "features/x.rs", text),
            vec![
                "gix features/x.rs:1",
                "imara_diff features/x.rs:2",
                "imara_diff features/x.rs:2",
                "gix features/x.rs:4",
                "gix features/x.rs:5",
            ]
        );
        // Core, and the other library crates, may not either.
        assert_eq!(adapter_imports("", "domain/x.rs", text).len(), 5);
        assert_eq!(adapter_imports("lattice-index/", "lib.rs", text).len(), 5);
        assert!(adapter_imports("lattice-git/", "repo.rs", text).is_empty());
        assert!(adapter_imports("lattice-git/", "lib.rs", text).is_empty());
    }

    #[test]
    fn a_local_that_shares_a_crate_name_is_not_a_reference() {
        let text = "fn run() { let gix = 1; let _ = gix + gix; let reqwest = 2; reqwest.max(3); }";
        assert!(adapter_imports("", "features/git_review/x.rs", text).is_empty());
    }

    #[test]
    fn renamed_and_glob_imports_of_an_adapter_crate_are_found() {
        let text = "use gix as g;
use imara_diff::*;
use gix::Repository as Repo;";
        assert_eq!(
            adapter_imports("", "features/x.rs", text),
            vec![
                "gix features/x.rs:1",
                "imara_diff features/x.rs:2",
                "gix features/x.rs:3",
            ]
        );
    }

    #[test]
    fn reqwest_is_for_the_forge_adapter_only_in_reviews_own_code() {
        let text = "use reqwest::Client;
fn go() { reqwest::get(\"u\"); }";
        for review in [
            "features/git_review/forge.rs",
            "features/git_review/mod.rs",
            "domain/git_review/forge.rs",
            "application/contracts/git_review/forge.rs",
            "application/ports/forge.rs",
            "application/ports/git_repository.rs",
            "application/ports/text_diff.rs",
        ] {
            assert_eq!(
                adapter_imports("", review, text),
                vec![format!("reqwest {review}:1"), format!("reqwest {review}:2")],
                "{review}"
            );
        }
        for elsewhere in [
            "features/web/client.rs",
            "features/git_review_notes/x.rs",
            "application/ports/web_service.rs",
            "shared/http/client.rs",
        ] {
            assert!(
                adapter_imports("", elsewhere, text).is_empty(),
                "{elsewhere}"
            );
        }
        assert!(adapter_imports("lattice-forge/", "client.rs", text).is_empty());
        assert!(adapter_imports("lattice-learning/", "lib.rs", text).is_empty());
        for review_file in ["forge/sync.rs", "lib.rs"] {
            assert_eq!(
                adapter_imports("lattice-review/", review_file, text),
                vec![
                    format!("reqwest lattice-review/{review_file}:1"),
                    format!("reqwest lattice-review/{review_file}:2"),
                ],
                "lattice-review/{review_file}"
            );
        }
    }

    #[test]
    fn only_the_composition_root_names_the_adapter_crates() {
        let text = "use lattice_git::GixOpener;
fn build() { let _ = lattice_forge::ForgeRegistry::new(); }";
        for allowed in [
            "interfaces/di/modules/review.rs",
            "interfaces/di/mod.rs",
            "interfaces/di.rs",
        ] {
            assert!(adapter_imports("", allowed, text).is_empty(), "{allowed}");
        }
        for denied in [
            "features/git_review/di.rs",
            "features/git_review/plugin.rs",
            "interfaces/container.rs",
            "bootstrap/app.rs",
            "interfaces/dictionary.rs",
        ] {
            assert_eq!(
                adapter_imports("", denied, text),
                vec![
                    format!("lattice_git {denied}:1"),
                    format!("lattice_forge {denied}:2")
                ],
                "{denied}"
            );
        }
        // A library crate has no composition root.
        assert_eq!(
            adapter_imports("lattice-learning/", "interfaces/di/x.rs", text).len(),
            2
        );
    }

    #[test]
    fn adapter_crates_may_be_named_in_test_code() {
        assert!(adapter_imports(
            "",
            "features/x.rs",
            "#[cfg(test)] mod tests { use gix::Repository; fn run() { gix::open(\"x\"); } }"
        )
        .is_empty());
        assert!(adapter_imports(
            "",
            "features/git_review/x.rs",
            "#[cfg(test)] fn run() { reqwest::get(\"u\"); }"
        )
        .is_empty());
    }

    #[test]
    fn adapter_crate_import_is_held_at_zero() {
        assert!(ZERO_RULES.contains(&ADAPTER_CRATE_IMPORT));
        assert!(RULES.contains(&ADAPTER_CRATE_IMPORT));
        assert!(parse_baseline("adapter-crate-import features/x.rs gix 1").is_err());
        let rendered = render_baseline(&Counts::from([(
            Key::new(ADAPTER_CRATE_IMPORT, "features/x.rs", "gix"),
            1,
        )]));
        assert!(
            !rendered.contains("adapter-crate-import features/x.rs"),
            "a rule held at zero is never written to the baseline"
        );
    }

    #[test]
    fn library_roots_are_checked_with_their_crate_directory_as_the_prefix() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!(
            "lattice-ratchet-adapters-{}-{unique}",
            std::process::id()
        ));
        let app = scratch.join("app");
        let git = scratch.join("lattice-git/src");
        let learning = scratch.join("lattice-learning/src");
        for directory in [&app, &git, &learning] {
            fs::create_dir_all(directory).unwrap();
        }
        let text = "pub fn run() { gix::open(\"x\"); }";
        for directory in [&app, &git, &learning] {
            fs::write(directory.join("lib.rs"), text).unwrap();
        }
        let found = findings(&[&app], &[&git, &learning]).unwrap();
        fs::remove_dir_all(&scratch).unwrap();
        let mut subjects: Vec<String> = found
            .iter()
            .filter(|finding| finding.key.rule == ADAPTER_CRATE_IMPORT)
            .map(|finding| finding.key.subject.clone())
            .collect();
        subjects.sort();
        assert_eq!(subjects, vec!["lattice-learning/lib.rs", "lib.rs"]);
    }

    #[test]
    fn documentation_examples_are_excluded_from_production_spawns() {
        let spawns = |text: &str| {
            file_findings(
                &source("features/x.rs", &["features", "x"], text),
                &HashSet::new(),
            )
            .len()
        };
        assert_eq!(
            spawns("#[cfg(any(test, doc))] mod examples { fn run() { tokio::spawn(async {}); } }"),
            0
        );
        assert_eq!(
            spawns("#[cfg(any(test, unix))] mod platform { fn run() { tokio::spawn(async {}); } }"),
            1
        );
        assert_eq!(
            spawns("impl Job { #[cfg(test)] fn run() { tokio::spawn(async {}); } }"),
            0
        );
    }

    fn global_state(text: &str) -> Vec<String> {
        file_findings(
            &source("features/x.rs", &["features", "x"], text),
            &HashSet::new(),
        )
        .into_iter()
        .filter(|finding| finding.key.rule == GLOBAL_STATE)
        .map(|finding| format!("{} {}", finding.key.target, finding.location))
        .collect()
    }

    #[test]
    fn statics_that_hold_state_are_found_wherever_they_are_declared() {
        assert_eq!(
            global_state(
                r#"
static REGISTRY: Lazy<Mutex<HashMap<String, u64>>> = Lazy::new(Default::default);
pub(crate) static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
static APP: OnceLock<AppHandle> = OnceLock::new();
static HEALTH: PlannerHealth = PlannerHealth::new();
static mut COUNT: u32 = 0;
fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
thread_local! { static SCRATCH: RefCell<Vec<u8>> = RefCell::new(Vec::new()); }
"#
            ),
            vec![
                "REGISTRY features/x.rs:2",
                "SLOTS features/x.rs:3",
                "APP features/x.rs:4",
                "HEALTH features/x.rs:5",
                "COUNT features/x.rs:6",
                "NEXT features/x.rs:8",
                "thread_local! features/x.rs:11",
            ]
        );
    }

    #[test]
    fn constants_and_lazily_compiled_patterns_are_not_state() {
        assert!(global_state(
            r#"
static NAMES: &[&str] = &["a", "b"];
static TABLE: [(u8, char); 2] = [(1, 'a'), (2, 'b')];
static LIMIT: usize = 4;
static PATTERN: Lazy<Regex> = Lazy::new(|| Regex::new("a").unwrap());
static OPTIONAL: once_cell::sync::Lazy<Option<regex::Regex>> = Lazy::new(|| None);
static WORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(HashSet::new);
fn stem() { static STEMMER: Lazy<Stemmer> = Lazy::new(stemmer); }
#[cfg(test)]
static FIXTURE: Mutex<u8> = Mutex::new(0);
"#
        )
        .is_empty());
        // Built lazily, but what it builds can still change or hides a handle.
        assert_eq!(
            global_state(
                r#"
static CACHE: Lazy<Mutex<Vec<u8>>> = Lazy::new(Default::default);
static PROXIES: Lazy<Option<Vec<String>>> = Lazy::new(load);
static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
"#
            ),
            vec![
                "CACHE features/x.rs:2",
                "PROXIES features/x.rs:3",
                "SET features/x.rs:4",
            ]
        );
    }

    #[test]
    fn a_marker_above_the_static_keeps_it_global() {
        assert_eq!(
            global_state(
                r#"
/// The panic hook reads this; nothing can hand it state.
// global-state: the panic hook is process-wide
static CRASHES_DIR: RwLock<Option<PathBuf>> = RwLock::new(None);

// global-state: AppKit calls this target with no user data
#[cfg(target_os = "macos")]
static APP: OnceLock<AppHandle> = OnceLock::new();

fn warn_once() {
    // global-state:
    static WARNED: Once = Once::new();
}

// raw-spawn: a different marker
static PENDING: AtomicBool = AtomicBool::new(false);

// global-state: per-thread scratch for the tokenizer
thread_local! { static SCRATCH: RefCell<Vec<u8>> = RefCell::new(Vec::new()); }
"#
            ),
            vec!["WARNED features/x.rs:12", "PENDING features/x.rs:16"]
        );
    }

    fn too_long(relative: &str, lines: usize) -> Vec<String> {
        file_length("", relative, &"fn f() {}\n".repeat(lines))
            .into_iter()
            .map(|finding| {
                format!(
                    "{} {} {}",
                    finding.key.rule, finding.key.subject, finding.key.target
                )
            })
            .collect()
    }

    #[test]
    fn a_file_over_1000_lines_is_found_and_one_at_1000_is_not() {
        assert_eq!(
            too_long("features/x.rs", 1001),
            vec!["file-length features/x.rs max-1000-lines"]
        );
        assert!(too_long("features/x.rs", 1000).is_empty());
        let finding = file_length("", "x.rs", &"\n".repeat(1001)).unwrap();
        assert_eq!(
            counts(&[finding]).into_values().collect::<Vec<_>>(),
            vec![1]
        );
    }

    #[test]
    fn test_only_files_may_be_any_length() {
        for relative in [
            "features/x/tests.rs",
            "tests.rs",
            "features/x/loop_tests.rs",
            "features/x/tests/fixtures.rs",
            "features/x/tests/cases/long.rs",
        ] {
            assert!(too_long(relative, 2000).is_empty(), "{relative}");
        }
        assert_eq!(too_long("features/x/contests.rs", 1001).len(), 1);
        assert_eq!(too_long("features/tests_support.rs", 1001).len(), 1);
    }

    #[test]
    fn length_walk_reads_every_rust_file_below_the_root() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "lattice-ratchet-length-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("unreached/tests")).unwrap();
        let long = "\n".repeat(1001);
        fs::write(root.join("unreached/orphan.rs"), &long).unwrap();
        fs::write(root.join("unreached/tests/case.rs"), &long).unwrap();
        fs::write(root.join("unreached/notes.txt"), &long).unwrap();
        fs::write(root.join("short.rs"), "\n".repeat(1000)).unwrap();
        let found: Vec<_> = length_findings(&root, "")
            .unwrap()
            .into_iter()
            .map(|finding| finding.location)
            .collect();
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, vec!["unreached/orphan.rs (1001 lines)"]);
    }

    #[test]
    fn production_walk_follows_declared_modules_and_skips_test_files() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "lattice-ratchet-walk-{}-{unique}",
            std::process::id()
        ));
        for directory in ["features/conversation", "bin/tool", "elsewhere"] {
            fs::create_dir_all(root.join(directory)).unwrap();
        }
        fs::write(
            root.join("lib.rs"),
            "pub mod features; #[cfg(test)] mod tests; mod inline { mod nested; }",
        )
        .unwrap();
        fs::write(root.join("features/mod.rs"), "pub mod conversation;").unwrap();
        fs::write(
            root.join("features/conversation/mod.rs"),
            "mod turn; #[cfg(test)] mod tests; #[path = \"../../elsewhere/mapped.rs\"] mod mapped;",
        )
        .unwrap();
        fs::write(root.join("features/conversation/turn.rs"), "").unwrap();
        fs::write(root.join("features/conversation/tests.rs"), "").unwrap();
        fs::write(root.join("elsewhere/mapped.rs"), "").unwrap();
        fs::create_dir_all(root.join("inline")).unwrap();
        fs::write(root.join("inline/nested.rs"), "").unwrap();
        fs::write(root.join("tests.rs"), "").unwrap();
        fs::write(root.join("main.rs"), "fn main() {}").unwrap();
        fs::write(root.join("bin/tool/main.rs"), "fn main() {}").unwrap();
        let (files, modules) = production_files(&root).unwrap();
        let mut found: Vec<_> = files
            .iter()
            .map(|file| format!("{} {}", file.relative, file.module.join("::")))
            .collect();
        found.sort();
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            found,
            vec![
                "bin/tool/main.rs ",
                "elsewhere/mapped.rs features::conversation::mapped",
                "features/conversation/mod.rs features::conversation",
                "features/conversation/turn.rs features::conversation::turn",
                "features/mod.rs features",
                "inline/nested.rs inline::nested",
                "lib.rs ",
                "main.rs ",
            ]
        );
        assert!(modules.contains(&vec!["inline".to_string()]));
        assert!(!modules.contains(&vec!["tests".to_string()]));
    }

    #[test]
    fn child_module_paths_resolve_relative_to_the_declaring_module() {
        let file = source(
            "lib.rs",
            &[],
            "pub use features::search::HybridSearch; pub use tokio::spawn as unused;",
        );
        let known = modules(&[&["features"]]);
        let mut aliases = UseAliases::default();
        aliases.visit_file(&file.ast);
        let mut collector = Collector {
            module: Vec::new(),
            library: true,
            desktop_library: true,
            modules: &known,
            aliases: &aliases.0,
            lines: &[],
            anchors: Vec::new(),
            references: Vec::new(),
            reexporting: false,
            reexports: Vec::new(),
            spawns: Vec::new(),
            processes: Vec::new(),
            adapters: Vec::new(),
            statics: Vec::new(),
        };
        collector.visit_file(&file.ast);
        let paths: Vec<_> = collector
            .references
            .iter()
            .map(|r| r.path.join("::"))
            .collect();
        assert_eq!(paths, vec!["features::search::HybridSearch"]);
    }

    fn key(rule: &str, subject: &str, target: &str) -> Key {
        Key::new(rule, subject, target)
    }

    #[test]
    fn ratchet_fails_new_pairs_and_rises_and_reports_shrinkage_as_stale() {
        let baseline = Counts::from([
            (key(FEATURE_EDGE, "features::a", "features::b"), 3),
            (key(FEATURE_EDGE, "features::a", "features::c"), 2),
            (key(RAW_SPAWN, "features/a/gone.rs", "tokio::spawn"), 1),
            (
                key(CONTAINER_IMPORT, "features/a/x.rs", CONTAINER_TARGET),
                1,
            ),
        ]);
        let current = Counts::from([
            (key(FEATURE_EDGE, "features::a", "features::b"), 4),
            (key(FEATURE_EDGE, "features::a", "features::c"), 1),
            (key(FEATURE_EDGE, "features::a", "features::d"), 1),
            (
                key(CONTAINER_IMPORT, "features/a/x.rs", CONTAINER_TARGET),
                1,
            ),
        ]);
        assert_eq!(
            compare(&baseline, &current),
            vec![
                (
                    key(FEATURE_EDGE, "features::a", "features::b"),
                    Change::Rose { was: 3, now: 4 }
                ),
                (
                    key(FEATURE_EDGE, "features::a", "features::c"),
                    Change::Shrank { was: 2, now: 1 }
                ),
                (
                    key(FEATURE_EDGE, "features::a", "features::d"),
                    Change::New { now: 1 }
                ),
                (
                    key(RAW_SPAWN, "features/a/gone.rs", "tokio::spawn"),
                    Change::Shrank { was: 1, now: 0 }
                ),
            ]
        );
        assert!(compare(&current, &current).is_empty());
    }

    fn edges(pairs: &[(&str, &str)]) -> Counts {
        pairs
            .iter()
            .map(|(from, to)| {
                (
                    key(
                        FEATURE_EDGE,
                        &format!("features::{from}"),
                        &format!("features::{to}"),
                    ),
                    1,
                )
            })
            .collect()
    }

    fn cycle(from: &str, to: &str) -> Key {
        key(
            FEATURE_CYCLE,
            &format!("features::{from}"),
            &format!("features::{to}"),
        )
    }

    #[test]
    fn feature_cycles_are_the_edges_inside_each_strongly_connected_component() {
        let mut counts = edges(&[
            ("a", "b"),
            ("b", "c"),
            ("c", "a"),
            ("c", "d"),
            ("d", "e"),
            ("e", "d"),
            ("f", "a"),
        ]);
        counts.insert(key(RAW_SPAWN, "features/a/x.rs", "tokio::spawn"), 1);
        assert_eq!(
            cycle_counts(&counts),
            Counts::from([
                (cycle("a", "b"), 3),
                (cycle("b", "c"), 3),
                (cycle("c", "a"), 3),
                (cycle("d", "e"), 2),
                (cycle("e", "d"), 2),
            ])
        );
        assert!(cycle_counts(&edges(&[("a", "b"), ("b", "c"), ("a", "c")])).is_empty());
    }

    #[test]
    fn ratchet_fails_a_new_or_growing_cycle_and_reports_a_broken_one_as_stale() {
        let compare_cycles =
            |baseline: &[(&str, &str)], current: &[(&str, &str)]| -> Vec<(Key, Change)> {
                compare(
                    &cycle_counts(&edges(baseline)),
                    &cycle_counts(&edges(current)),
                )
            };
        assert_eq!(
            compare_cycles(&[("a", "b")], &[("a", "b"), ("b", "a")]),
            vec![
                (cycle("a", "b"), Change::New { now: 2 }),
                (cycle("b", "a"), Change::New { now: 2 }),
            ]
        );
        assert_eq!(
            compare_cycles(
                &[("a", "b"), ("b", "a"), ("b", "c")],
                &[("a", "b"), ("b", "a"), ("b", "c"), ("c", "a")]
            ),
            vec![
                (cycle("a", "b"), Change::Rose { was: 2, now: 3 }),
                (cycle("b", "a"), Change::Rose { was: 2, now: 3 }),
                (cycle("b", "c"), Change::New { now: 3 }),
                (cycle("c", "a"), Change::New { now: 3 }),
            ]
        );
        assert_eq!(
            compare_cycles(&[("a", "b"), ("b", "a")], &[("a", "b")]),
            vec![
                (cycle("a", "b"), Change::Shrank { was: 2, now: 0 }),
                (cycle("b", "a"), Change::Shrank { was: 2, now: 0 }),
            ]
        );
    }

    #[test]
    fn a_cycle_violation_names_the_shortest_route_back() {
        let counts = edges(&[("a", "b"), ("b", "c"), ("c", "a"), ("b", "a"), ("c", "d")]);
        assert_eq!(
            cycle_route(&counts, "features::b", "features::c").as_deref(),
            Some("features::b -> features::c -> features::a -> features::b")
        );
        assert_eq!(
            cycle_route(&counts, "features::a", "features::b").as_deref(),
            Some("features::a -> features::b -> features::a")
        );
        assert_eq!(cycle_route(&counts, "features::c", "features::d"), None);
    }

    #[test]
    fn check_writes_feature_cycles_and_fails_a_cycle_missing_from_the_baseline() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "lattice-ratchet-cycle-{}-{unique}",
            std::process::id()
        ));
        for feature in ["a", "b"] {
            fs::create_dir_all(root.join("features").join(feature)).unwrap();
        }
        fs::write(root.join("lib.rs"), "pub mod features;").unwrap();
        fs::write(root.join("features/mod.rs"), "pub mod a; pub mod b;").unwrap();
        fs::write(
            root.join("features/a/mod.rs"),
            "pub fn run() { crate::features::b::run(); }",
        )
        .unwrap();
        fs::write(
            root.join("features/b/mod.rs"),
            "pub fn run() { crate::features::a::run(); }",
        )
        .unwrap();
        let baseline = root.join("baseline.txt");
        let feature_graph = root.join("feature-graph.txt");
        fs::write(&feature_graph, "# nothing allowed\n").unwrap();
        let files = Files {
            baseline: &baseline,
            feature_graph: &feature_graph,
            libraries: &[],
        };

        // The two edges are held at zero, so every run fails them; only the
        // cycle entries are ratcheted.
        let mut writing = 0;
        check(&[&root], &files, true, &mut writing).unwrap();
        let written = fs::read_to_string(&baseline).unwrap();
        let mut recorded = 0;
        check(&[&root], &files, false, &mut recorded).unwrap();

        // A baseline that records nothing but its header: the cycle is missing.
        let without_cycles: String = written
            .lines()
            .filter(|line| !line.starts_with(FEATURE_CYCLE))
            .map(|line| format!("{line}\n"))
            .collect();
        fs::write(&baseline, without_cycles).unwrap();
        let mut missing = 0;
        check(&[&root], &files, false, &mut missing).unwrap();
        fs::remove_dir_all(&root).unwrap();

        assert!(written.contains("feature-cycle features::a features::b 2\n"));
        assert!(written.contains("feature-cycle features::b features::a 2\n"));
        assert!(!written
            .lines()
            .any(|line| line.starts_with("feature-edge ")));
        assert_eq!(writing, 2);
        assert_eq!(recorded, 2);
        assert_eq!(missing, 4);
    }

    #[test]
    fn findings_cover_the_app_and_core_roots_and_count_a_shared_root_once() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!(
            "lattice-ratchet-roots-{}-{unique}",
            std::process::id()
        ));
        let app = scratch.join("app");
        let core = scratch.join("core");
        for directory in ["features/a", "features/b"] {
            fs::create_dir_all(app.join(directory)).unwrap();
        }
        fs::create_dir_all(core.join("shared")).unwrap();
        fs::write(app.join("lib.rs"), "pub mod features;").unwrap();
        fs::write(app.join("features/mod.rs"), "pub mod a; pub mod b;").unwrap();
        fs::write(
            app.join("features/a/mod.rs"),
            "pub fn run() { crate::features::b::run(); }",
        )
        .unwrap();
        fs::write(app.join("features/b/mod.rs"), "pub fn run() {}").unwrap();
        fs::write(core.join("lib.rs"), "pub mod shared;").unwrap();
        fs::write(
            core.join("shared/mod.rs"),
            "static APP: OnceLock<u32> = OnceLock::new();",
        )
        .unwrap();

        let both = counts(&findings(&[&app, &core], &[]).unwrap());
        let shared_root = counts(&findings(&[&app, &app], &[]).unwrap());
        fs::remove_dir_all(&scratch).unwrap();

        assert_eq!(
            both,
            Counts::from([
                (key(FEATURE_EDGE, "features::a", "features::b"), 1),
                (key(GLOBAL_STATE, "shared/mod.rs", "APP"), 1),
            ])
        );
        assert_eq!(
            shared_root,
            Counts::from([(key(FEATURE_EDGE, "features::a", "features::b"), 1)])
        );
    }

    #[test]
    fn library_roots_prefix_their_subjects_with_the_crate_directory() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!(
            "lattice-ratchet-libraries-{}-{unique}",
            std::process::id()
        ));
        let [a, b] = ["lattice-a", "lattice-b"].map(|name| scratch.join(name).join("src"));
        for directory in [&a, &b] {
            fs::create_dir_all(directory).unwrap();
            fs::write(
                directory.join("lib.rs"),
                "pub static CACHE: Mutex<u32> = Mutex::new(0);",
            )
            .unwrap();
        }

        let libraries = counts(&findings(&[], &[&a, &b]).unwrap());
        let as_app = counts(&findings(&[&a], &[]).unwrap());
        fs::remove_dir_all(&scratch).unwrap();

        assert_eq!(
            libraries,
            Counts::from([
                (key(GLOBAL_STATE, "lattice-a/lib.rs", "CACHE"), 1),
                (key(GLOBAL_STATE, "lattice-b/lib.rs", "CACHE"), 1),
            ])
        );
        assert_eq!(
            as_app,
            Counts::from([(key(GLOBAL_STATE, "lib.rs", "CACHE"), 1)])
        );
    }

    #[test]
    fn binaries_name_the_app_library_and_core_paths_belong_to_another_crate() {
        let mut binary = source(
            "bin/tool.rs",
            &[],
            r#"
            use lattice::interfaces::di::Container;
            use lattice_core::interfaces::di::Wired;
            use lattice_desktop::interfaces::di::Stale;
            fn main() { lattice_core::Container::build(); }
        "#,
        );
        binary.library = false;
        assert_eq!(
            counted(&binary, &HashSet::new()),
            vec![row(CONTAINER_IMPORT, "bin/tool.rs", CONTAINER_TARGET, 1)]
        );

        let feature = source(
            "features/a/mod.rs",
            &["features", "a"],
            "fn run() { lattice_core::features::b::run(); crate::features::b::run(); }",
        );
        let known = modules(&[&["features", "a", "lattice_core"]]);
        assert_eq!(
            counted(&feature, &known),
            vec![row(FEATURE_EDGE, "features::a", "features::b", 1)]
        );
    }

    #[test]
    fn baseline_round_trips_and_rejects_malformed_lines() {
        let counts = Counts::from([
            (key(RAW_SPAWN, "features/a.rs", "tokio::spawn"), 2),
            (
                key(
                    INFRASTRUCTURE_IMPORTS_FEATURE,
                    "infrastructure/x.rs",
                    "features::a",
                ),
                1,
            ),
        ]);
        let text = render_baseline(&counts);
        assert!(text.starts_with("# Architecture ratchet baseline"));
        assert_eq!(parse_baseline(&text).unwrap(), counts);
        assert!(parse_baseline("raw-spawn features/a.rs tokio::spawn").is_err());
        assert!(parse_baseline("raw-spawn features/a.rs tokio::spawn 0").is_err());
        assert!(parse_baseline("raw-spawns features/a.rs tokio::spawn 1").is_err());
        assert!(parse_baseline("raw-spawn a b 1\nraw-spawn a b 2").is_err());
        let edge = parse_baseline("feature-edge features::a features::b 1").unwrap_err();
        assert!(edge.contains("held at zero"), "{edge}");
        assert!(!render_baseline(&Counts::from([(
            key(FEATURE_EDGE, "features::a", "features::b"),
            1
        )]))
        .contains("feature-edge features::a"));
        assert_eq!(
            parse_baseline("global-state shared/runtime/background.rs REGISTRY 1").unwrap(),
            Counts::from([(
                key(GLOBAL_STATE, "shared/runtime/background.rs", "REGISTRY"),
                1
            )])
        );
        assert_eq!(
            parse_baseline("feature-cycle features::a features::b 2").unwrap(),
            Counts::from([(key(FEATURE_CYCLE, "features::a", "features::b"), 2)])
        );
        assert_eq!(
            parse_baseline("composition-root-import features/a.rs bootstrap 1").unwrap(),
            Counts::from([(
                key(COMPOSITION_ROOT_IMPORT, "features/a.rs", "bootstrap"),
                1
            )])
        );
    }

    #[test]
    fn feature_reexports_count_uses_visible_outside_the_feature_that_name_core_or_another_feature()
    {
        let file = source(
            "features/settings/dto/mod.rs",
            &["features", "settings", "dto"],
            r#"
            pub use lattice_core::application::contracts::settings::*;
            pub(crate) use ::lattice_core::domain::{Model, Role as ModelRole};
            pub use crate::features::llm::dto::LlmDto;
            pub(crate) use super::super::web::Page;
            pub use lattice::features::qa::SourceDto;
            pub(in crate::features) use crate::features::search::Hit;
            pub use crate::features::settings::repository::Store;
            pub use super::types::*;
            pub(super) use crate::features::tags::Tag;
            pub(in crate::features::settings) use lattice_core::shared::Text;
            use lattice_core::shared::error::Result;
            use crate::features::download::Progress;
            pub use serde::Serialize;
            #[cfg(test)] pub use crate::features::embedding::Mock;
            mod inner { pub(super) use crate::features::vault::Note; }
            "#,
        );
        let reexports: Vec<_> = file_findings(&file, &HashSet::new())
            .into_iter()
            .filter(|finding| finding.key.rule == FEATURE_REEXPORT)
            .map(|finding| format!("{} {}", finding.key.target, finding.location))
            .collect();
        let at = "features/settings/dto/mod.rs";
        assert_eq!(
            reexports,
            vec![
                format!("lattice_core {at}:2 lattice_core::application::contracts::settings::*"),
                format!("lattice_core {at}:3 lattice_core::domain::Model"),
                format!("lattice_core {at}:3 lattice_core::domain::Role"),
                format!("features::llm {at}:4 crate::features::llm::dto::LlmDto"),
                format!("features::web {at}:5 super::super::web::Page"),
                format!("features::qa {at}:6 lattice::features::qa::SourceDto"),
                format!("features::search {at}:7 crate::features::search::Hit"),
            ]
        );
        let outside = source(
            "interfaces/di/mod.rs",
            &["interfaces", "di"],
            "pub use lattice_core::application::ports::*; pub use crate::features::llm::Engine;",
        );
        assert!(file_findings(&outside, &HashSet::new())
            .iter()
            .all(|finding| finding.key.rule != FEATURE_REEXPORT));
    }

    #[test]
    fn extracted_feature_crates_enforce_feature_edges_and_reexports_while_allowing_own_facades() {
        // Cross-feature direct imports and re-exports of extracted crates must be caught.
        let hub = source(
            "features/hub/service.rs",
            &["features", "hub", "service"],
            r#"
            use lattice_indexing::use_cases::IndexFileUseCase;
            use ::lattice_web::dto::WebPage;
            pub use lattice_review::service::ReviewService;
            use lattice_chat::conversation::dto::MessageDto;
            use lattice_audio::speech::engine::KokoroSpeech;
            use lattice_learning::dto::LearningProgramDto;
            use lattice_llm::embedding::dto::EmbeddingDto;
            extern crate lattice_web;
            fn run() {
                let lattice_web = 1;
                let _ = lattice_web;
                let _ = lattice_chat::search::dto::SearchResult;
                let _ = format!("{:?}", lattice_indexing::ocr::OcrEngine);
                // Shared infrastructure modules inside extracted crates stay allowed.
                let _ = lattice_llm::llama_server::RunningLlamaServer;
                let _ = lattice_audio::compute_device::Device;
                let _ = lattice_indexing::metadata_extraction::MetadataExtractor;
            }
            "#,
        );
        assert_eq!(
            counted(&hub, &HashSet::new()),
            vec![
                row(FEATURE_EDGE, "features::hub", "features::conversation", 1),
                row(FEATURE_EDGE, "features::hub", "features::embedding", 1),
                row(FEATURE_EDGE, "features::hub", "features::git_review", 1),
                row(FEATURE_EDGE, "features::hub", "features::indexing", 1),
                row(FEATURE_EDGE, "features::hub", "features::learning", 1),
                row(FEATURE_EDGE, "features::hub", "features::ocr", 1),
                row(FEATURE_EDGE, "features::hub", "features::search", 1),
                row(FEATURE_EDGE, "features::hub", "features::speech", 1),
                row(FEATURE_EDGE, "features::hub", "features::web", 2),
                row(
                    FEATURE_REEXPORT,
                    "features/hub/service.rs",
                    "features::git_review",
                    1,
                ),
            ]
        );

        // Owning desktop shells may re-export their own extracted feature crate.
        for (relative, module, code) in [
            (
                "features/conversation/mod.rs",
                &["features", "conversation"][..],
                "pub use lattice_chat::conversation::{dto, service};",
            ),
            (
                "features/search/mod.rs",
                &["features", "search"],
                "pub use lattice_chat::search::engine;",
            ),
            (
                "features/learning/mod.rs",
                &["features", "learning"],
                "pub use lattice_learning::*;",
            ),
            (
                "features/ocr/mod.rs",
                &["features", "ocr"],
                "pub use lattice_indexing::ocr::*;",
            ),
            (
                "features/indexing/mod.rs",
                &["features", "indexing"],
                "pub use lattice_indexing::{activity, use_cases};",
            ),
            (
                "features/git_review/mod.rs",
                &["features", "git_review"],
                "pub use lattice_review::{forge, service};",
            ),
            (
                "features/web/mod.rs",
                &["features", "web"],
                "pub use lattice_web::{domain, dto};",
            ),
            (
                "features/llm/mod.rs",
                &["features", "llm"],
                "pub use lattice_llm::llm::engine;",
            ),
            (
                "features/speech/mod.rs",
                &["features", "speech"],
                "pub use lattice_audio::speech::{dto, engine};",
            ),
        ] {
            assert!(
                counted(&source(relative, module, code), &HashSet::new()).is_empty(),
                "{relative}"
            );
        }

        // Sibling features inside the same extracted crate cannot cross over either,
        // including via a crate alias.
        let sibling_bypass = source(
            "features/llm/mod.rs",
            &["features", "llm"],
            r#"
            pub use lattice_llm::embedding::dto;
            use lattice_llm as l;
            fn sneak() { let _ = l::download::manager::DownloadManager; }
            "#,
        );
        assert_eq!(
            counted(&sibling_bypass, &HashSet::new()),
            vec![
                row(FEATURE_EDGE, "features::llm", "features::download", 1),
                row(FEATURE_EDGE, "features::llm", "features::embedding", 1),
                row(
                    FEATURE_REEXPORT,
                    "features/llm/mod.rs",
                    "features::embedding",
                    1,
                ),
            ]
        );
    }

    #[test]
    fn infrastructure_cannot_import_extracted_feature_crates_but_keeps_shared_infra_shims() {
        let allowed_shims = source(
            "infrastructure/mod.rs",
            &["infrastructure"],
            r#"
            pub use lattice_audio::compute_device;
            pub use lattice_indexing::metadata_extraction;
            pub use lattice_llm::file_cleanup;
            pub use lattice_llm::llama_server;
            pub use lattice_llm::ml::artifact_identity;
            pub use lattice_llm::model_paths;
            "#,
        );
        assert!(counted(&allowed_shims, &HashSet::new()).is_empty());

        let violations = source(
            "infrastructure/events/bridge.rs",
            &["infrastructure", "events", "bridge"],
            r#"
            use lattice_audio::speech::engine::KokoroSpeech;
            use lattice_chat::conversation::dto::MessageDto;
            use lattice_indexing::use_cases::IndexFileUseCase;
            use lattice_learning::dto::LearningProgramDto;
            use lattice_llm::llm::engine::LlmEngine;
            use lattice_review::service::ReviewService;
            use lattice_web::dto::WebPage;
            use lattice_llm::*;
            "#,
        );
        assert_eq!(
            counted(&violations, &HashSet::new()),
            vec![
                row(
                    INFRASTRUCTURE_IMPORTS_FEATURE,
                    "infrastructure/events/bridge.rs",
                    "features::conversation",
                    1,
                ),
                row(
                    INFRASTRUCTURE_IMPORTS_FEATURE,
                    "infrastructure/events/bridge.rs",
                    "features::git_review",
                    1,
                ),
                row(
                    INFRASTRUCTURE_IMPORTS_FEATURE,
                    "infrastructure/events/bridge.rs",
                    "features::indexing",
                    1,
                ),
                row(
                    INFRASTRUCTURE_IMPORTS_FEATURE,
                    "infrastructure/events/bridge.rs",
                    "features::learning",
                    1,
                ),
                row(
                    INFRASTRUCTURE_IMPORTS_FEATURE,
                    "infrastructure/events/bridge.rs",
                    "features::llm",
                    2,
                ),
                row(
                    INFRASTRUCTURE_IMPORTS_FEATURE,
                    "infrastructure/events/bridge.rs",
                    "features::speech",
                    1,
                ),
                row(
                    INFRASTRUCTURE_IMPORTS_FEATURE,
                    "infrastructure/events/bridge.rs",
                    "features::web",
                    1,
                ),
            ]
        );
    }

    /// An allowlist covering every edge of `graph_tree` but `c -> a`.
    const LAYERED: &str = "\
allow features::a features::b # a is built on b
allow features::a features::c # a is built on c
allow features::b features::c # b is built on c
";

    /// A tree where `a` uses `b` and `c`, `b` uses `c`, and `c` uses `a`
    /// only when `back` is set.
    fn graph_tree(name: &str, back: bool) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "lattice-ratchet-{name}-{}-{unique}",
            std::process::id()
        ));
        for feature in ["a", "b", "c"] {
            fs::create_dir_all(root.join("features").join(feature)).unwrap();
        }
        fs::write(root.join("lib.rs"), "pub mod features;").unwrap();
        fs::write(
            root.join("features/mod.rs"),
            "pub mod a; pub mod b; pub mod c;",
        )
        .unwrap();
        fs::write(
            root.join("features/a/mod.rs"),
            "pub fn run() { crate::features::b::run(); crate::features::b::stop(); crate::features::c::run(); }",
        )
        .unwrap();
        fs::write(
            root.join("features/b/mod.rs"),
            "pub fn run() { crate::features::c::run(); } pub fn stop() {}",
        )
        .unwrap();
        let c = if back {
            "pub fn run() { crate::features::a::run(); }"
        } else {
            "pub fn run() {}"
        };
        fs::write(root.join("features/c/mod.rs"), c).unwrap();
        root
    }

    #[test]
    fn feature_edges_are_held_at_zero_even_while_the_baseline_is_written() {
        let root = graph_tree("zero", false);
        let baseline = root.join("baseline.txt");
        let feature_graph = root.join("feature-graph.txt");
        let files = Files {
            baseline: &baseline,
            feature_graph: &feature_graph,
            libraries: &[],
        };
        fs::write(&feature_graph, "allow features::a features::b # r\n").unwrap();
        let mut writing = 0;
        check(&[&root], &files, true, &mut writing).unwrap();
        let written = fs::read_to_string(&baseline).unwrap();
        let mut checking = 0;
        check(&[&root], &files, false, &mut checking).unwrap();
        // A hand-edited baseline cannot excuse an edge either.
        fs::write(
            &baseline,
            format!("{written}feature-edge features::a features::c 1\n"),
        )
        .unwrap();
        let mut excused = 0;
        let excuse = check(&[&root], &files, false, &mut excused).map_err(|e| e.to_string());
        fs::remove_dir_all(&root).unwrap();

        assert!(!written
            .lines()
            .any(|line| line.starts_with("feature-edge ")));
        // a -> c and b -> c, on both runs; the allowed a -> b is not counted.
        assert_eq!(writing, 2);
        assert_eq!(checking, 2);
        assert!(excuse.unwrap_err().contains("held at zero"));
    }

    #[test]
    fn allowed_edges_leave_feature_edge_but_still_close_cycles() {
        let root = graph_tree("allowed", false);
        let baseline = root.join("baseline.txt");
        let feature_graph = root.join("feature-graph.txt");
        let files = Files {
            baseline: &baseline,
            feature_graph: &feature_graph,
            libraries: &[],
        };
        fs::write(&feature_graph, LAYERED).unwrap();
        let mut failures = 0;
        check(&[&root], &files, true, &mut failures).unwrap();
        let written = fs::read_to_string(&baseline).unwrap();
        check(&[&root], &files, false, &mut failures).unwrap();
        let clean = failures;

        // c now uses a: the allowed a -> b edge is on the new cycle too.
        fs::write(
            root.join("features/c/mod.rs"),
            "pub fn run() { crate::features::a::run(); }",
        )
        .unwrap();
        let cyclic = current(&[&root], &[], &feature_graph).unwrap().counts;
        fs::remove_dir_all(&root).unwrap();

        assert!(!written
            .lines()
            .any(|line| line.starts_with("feature-edge ")));
        assert_eq!(clean, 0);
        assert_eq!(
            cyclic.get(&key(FEATURE_EDGE, "features::a", "features::b")),
            None
        );
        assert_eq!(
            cyclic.get(&key(FEATURE_EDGE, "features::c", "features::a")),
            Some(&1)
        );
        assert_eq!(cyclic.get(&cycle("a", "b")), Some(&3));
        assert_eq!(cyclic.get(&cycle("c", "a")), Some(&3));
    }

    #[test]
    fn an_allowlist_that_forms_a_cycle_or_has_a_stale_edge_fails() {
        let root = graph_tree("allowlist", false);
        let baseline = root.join("baseline.txt");
        let feature_graph = root.join("feature-graph.txt");
        let files = Files {
            baseline: &baseline,
            feature_graph: &feature_graph,
            libraries: &[],
        };
        let run = |allowlist: &str| {
            fs::write(&feature_graph, allowlist).unwrap();
            let mut failures = 0;
            check(&[&root], &files, true, &mut failures)
                .map(|()| failures)
                .map_err(|e| e.to_string())
        };
        let clean = run(LAYERED);
        // c -> a has no references, so it is stale as well as putting all
        // four allowed edges on one cycle.
        let tangled = run(&format!("{LAYERED}allow features::c features::a # r\n"));
        let stale = run(&format!("{LAYERED}allow features::a features::d # r\n"));
        // a -> c and b -> c are not allowed, so they fail as feature edges.
        let partial = run("allow features::a features::b # a is built on b\n");
        let unexplained = run("allow features::a features::b\n");
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(clean, Ok(0));
        assert_eq!(tangled, Ok(5));
        assert_eq!(stale, Ok(1));
        assert_eq!(partial, Ok(2));
        assert!(unexplained.unwrap_err().contains("reason"));
    }

    #[test]
    fn list_prints_every_site_with_its_baseline_or_allowlist_status() {
        let root = graph_tree("list", true);
        let baseline = root.join("baseline.txt");
        let feature_graph = root.join("feature-graph.txt");
        let files = Files {
            baseline: &baseline,
            feature_graph: &feature_graph,
            libraries: &[],
        };
        fs::write(&feature_graph, "allow features::a features::b # r\n").unwrap();
        fs::write(&baseline, "# nothing baselined\n").unwrap();
        let edges = list(&[&root], &files, FEATURE_EDGE, None).unwrap();
        let from_a = list(&[&root], &files, FEATURE_EDGE, Some("a")).unwrap();
        let cycles = list(&[&root], &files, FEATURE_CYCLE, Some("features::c")).unwrap();
        let unknown = list(&[&root], &files, "feature-edges", None);
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(
            edges,
            "\
[feature-edge] features::a -> features::b: 2 (allowed by feature-graph.txt)
    at features/a/mod.rs:1 features::b::run
    at features/a/mod.rs:1 features::b::stop
[feature-edge] features::a -> features::c: 1 (held at zero)
    at features/a/mod.rs:1 features::c::run
[feature-edge] features::b -> features::c: 1 (held at zero)
    at features/b/mod.rs:1 features::c::run
[feature-edge] features::c -> features::a: 1 (held at zero)
    at features/c/mod.rs:1 features::a::run
feature-edge: 5 in 4 entries.
"
        );
        assert!(from_a.starts_with("[feature-edge] features::a -> features::b"));
        assert!(from_a.ends_with("feature-edge: 3 in 2 entries.\n"));
        assert_eq!(
            cycles,
            "\
[feature-cycle] features::c -> features::a: 3 (not in the baseline)
    cycle features::c -> features::a -> features::c
    at features/c/mod.rs:1 features::a::run
feature-cycle: 1 edges.
"
        );
        assert!(unknown.unwrap_err().to_string().contains("unknown rule"));
    }

    #[test]
    fn lattice_hub_and_mcp_participate_in_feature_edges_reexports_and_infra_rules() {
        let other_feature = source(
            "features/chat/service.rs",
            &["features", "chat", "service"],
            r#"
            use lattice_hub::Hub;
            pub use lattice_mcp::OriginHostPolicy;
            "#,
        );
        assert_eq!(
            counted(&other_feature, &HashSet::new()),
            vec![
                row(FEATURE_EDGE, "features::chat", "features::hub", 2),
                row(
                    FEATURE_REEXPORT,
                    "features/chat/service.rs",
                    "features::hub",
                    1,
                ),
            ]
        );

        let infra = source(
            "infrastructure/net/bridge.rs",
            &["infrastructure", "net", "bridge"],
            r#"
            use lattice_hub::domain::InstanceId;
            use lattice_mcp::router;
            "#,
        );
        assert_eq!(
            counted(&infra, &HashSet::new()),
            vec![row(
                INFRASTRUCTURE_IMPORTS_FEATURE,
                "infrastructure/net/bridge.rs",
                "features::hub",
                2,
            )]
        );

        let own_hub = source(
            "features/hub/di.rs",
            &["features", "hub", "di"],
            r#"
            use lattice_hub::Hub;
            pub use lattice_mcp::OriginHostPolicy;
            "#,
        );
        assert!(counted(&own_hub, &HashSet::new()).is_empty());
    }

    #[test]
    fn length_findings_scans_sibling_examples_and_skips_example_tests() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "lattice-length-examples-{}-{unique}",
            std::process::id()
        ));
        let src = base.join("src");
        let examples = base.join("examples/demo");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&examples).unwrap();
        fs::write(src.join("lib.rs"), "pub fn ok() {}\n").unwrap();
        fs::write(examples.join("main.rs"), "\n".repeat(MAX_LINES + 1)).unwrap();
        fs::write(examples.join("tests.rs"), "\n".repeat(MAX_LINES + 50)).unwrap();

        let found: Vec<_> = length_findings(&src, "")
            .unwrap()
            .into_iter()
            .map(|f| (f.key.rule, f.key.subject))
            .collect();
        fs::remove_dir_all(&base).unwrap();
        assert_eq!(
            found,
            vec![(FILE_LENGTH.to_string(), "examples/demo/main.rs".to_string())]
        );
    }
}
