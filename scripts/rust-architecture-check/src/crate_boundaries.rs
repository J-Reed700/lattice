//! Per-crate dependency and import boundaries: the Memory Hub crates (design
//! doc `docs/design/2026-12-20-memory-hub.md` §3), `lattice-core`,
//! `lattice-sync`, and the engine crates (`lattice-llm`, `lattice-audio`,
//! `lattice-indexing`, `lattice-store`, `lattice-chat`, `lattice-review`,
//! `lattice-web`), which must build without the desktop shell, unauthorized
//! `tauri` crates, or heavy crates owned by another adapter/engine (`candle-*`,
//! `gix`).
//!
//! Each rule is enforced on both the crate's `Cargo.toml` (all dependency
//! tables, including `dev-dependencies`, `build-dependencies`, `target.*`,
//! and `package = "..."` renames) and every `.rs` file below its `src/`,
//! `tests/`, `examples/`, and `build.rs` (when present).
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};
use syn::{
    visit::{self, Visit},
    Attribute, UseTree,
};

use crate::ratchet::token_paths;

type Error = Box<dyn std::error::Error>;

/// Dependency and import limits for one workspace crate.
#[derive(Debug, Clone, Copy)]
struct CrateRule {
    /// Directory name under `crates/` (e.g. `lattice-hub`).
    crate_name: &'static str,
    /// Exact Cargo package names forbidden in any dependency table.
    forbidden_packages: &'static [&'static str],
    /// Cargo package name prefixes forbidden in any dependency table.
    forbidden_package_prefixes: &'static [&'static str],
    /// Exact Cargo package names explicitly exempted from `forbidden_package_prefixes`.
    allowed_packages: &'static [&'static str],
    /// Exact Rust crate names (as written in paths) forbidden in source.
    forbidden_imports: &'static [&'static str],
    /// Rust crate name prefixes forbidden in source.
    forbidden_import_prefixes: &'static [&'static str],
    /// Exact Rust crate names explicitly exempted from `forbidden_import_prefixes`.
    allowed_imports: &'static [&'static str],
    /// Human-readable rationale printed with each violation.
    reason: &'static str,
}

const RULES: &[CrateRule] = &[
    CrateRule {
        crate_name: "lattice-hub",
        forbidden_packages: &[
            "tauri",
            "sqlx",
            "axum",
            "hyper",
            "reqwest",
            "rmcp",
            "lattice",
            "gix",
            "imara-diff",
        ],
        forbidden_package_prefixes: &["lattice-", "tauri-", "candle-"],
        allowed_packages: &[],
        forbidden_imports: &[
            "tauri",
            "sqlx",
            "axum",
            "hyper",
            "reqwest",
            "rmcp",
            // `lattice-desktop`'s library crate is named `lattice`.
            "lattice",
            "gix",
            "imara_diff",
        ],
        forbidden_import_prefixes: &["lattice_", "tauri_", "candle_"],
        allowed_imports: &[],
        reason: "lattice-hub has zero lattice-* dependencies (no I/O, Tauri, sqlx, HTTP, or MCP)",
    },
    CrateRule {
        crate_name: "lattice-mcp",
        forbidden_packages: &["lattice", "tauri", "sqlx", "gix", "imara-diff"],
        forbidden_package_prefixes: &["lattice-", "tauri-", "candle-"],
        allowed_packages: &["lattice-hub"],
        forbidden_imports: &["lattice", "tauri", "sqlx", "gix", "imara_diff"],
        forbidden_import_prefixes: &["lattice_", "tauri_", "candle_"],
        allowed_imports: &["lattice_hub"],
        reason: "lattice-mcp is transport only and may only depend on lattice-hub among lattice-* crates (no lattice-desktop, lattice-core, tauri, or sqlx)",
    },
    CrateRule {
        crate_name: "lattice-mcp-stdio",
        forbidden_packages: &["tauri", "gix", "imara-diff"],
        forbidden_package_prefixes: &["lattice-", "tauri-", "candle-"],
        allowed_packages: &[],
        forbidden_imports: &["lattice", "tauri", "gix", "imara_diff"],
        forbidden_import_prefixes: &["lattice_", "tauri_", "candle_"],
        allowed_imports: &[],
        reason: "lattice-mcp-stdio is a standalone bridge and may not depend on any lattice-* or tauri* crate",
    },
    CrateRule {
        crate_name: "lattice-core",
        forbidden_packages: &["tauri", "lattice", "gix", "imara-diff"],
        forbidden_package_prefixes: &["lattice-", "tauri-", "candle-"],
        allowed_packages: &[],
        forbidden_imports: &["tauri", "lattice", "gix", "imara_diff"],
        forbidden_import_prefixes: &["lattice_", "tauri_", "candle_"],
        allowed_imports: &[],
        reason: "lattice-core may not depend on any lattice-* crate, tauri*, candle-*, or git adapter crates",
    },
    CrateRule {
        crate_name: "lattice-learning",
        forbidden_packages: &["tauri", "lattice-desktop", "lattice", "gix", "imara-diff"],
        forbidden_package_prefixes: &["tauri-", "candle-"],
        allowed_packages: &[],
        forbidden_imports: &["tauri", "lattice_desktop", "lattice", "gix", "imara_diff"],
        forbidden_import_prefixes: &["tauri_", "candle_"],
        allowed_imports: &[],
        reason: "non-desktop crates may not depend on lattice-desktop, tauri*, candle-*, or git adapter crates",
    },
    CrateRule {
        crate_name: "lattice-index",
        forbidden_packages: &["tauri", "lattice-desktop", "lattice", "gix", "imara-diff"],
        forbidden_package_prefixes: &["tauri-", "candle-"],
        allowed_packages: &[],
        forbidden_imports: &["tauri", "lattice_desktop", "lattice", "gix", "imara_diff"],
        forbidden_import_prefixes: &["tauri_", "candle_"],
        allowed_imports: &[],
        reason: "non-desktop crates may not depend on lattice-desktop, tauri*, candle-*, or git adapter crates",
    },
    CrateRule {
        crate_name: "lattice-git",
        forbidden_packages: &["tauri", "lattice-desktop", "lattice"],
        forbidden_package_prefixes: &["tauri-", "candle-"],
        allowed_packages: &[],
        forbidden_imports: &["tauri", "lattice_desktop", "lattice"],
        forbidden_import_prefixes: &["tauri_", "candle_"],
        allowed_imports: &[],
        reason: "lattice-git may not depend on lattice-desktop, tauri*, or candle-* crates",
    },
    CrateRule {
        crate_name: "lattice-forge",
        forbidden_packages: &["tauri", "lattice-desktop", "lattice", "gix", "imara-diff"],
        forbidden_package_prefixes: &["tauri-", "candle-"],
        allowed_packages: &[],
        forbidden_imports: &["tauri", "lattice_desktop", "lattice", "gix", "imara_diff"],
        forbidden_import_prefixes: &["tauri_", "candle_"],
        allowed_imports: &[],
        reason: "non-desktop crates may not depend on lattice-desktop, tauri*, candle-*, or git adapter crates",
    },
    CrateRule {
        crate_name: "lattice-llm",
        forbidden_packages: &["tauri", "lattice-desktop", "lattice", "gix", "imara-diff"],
        forbidden_package_prefixes: &["tauri-", "candle-"],
        allowed_packages: &[],
        // `lattice-desktop`'s library crate is named `lattice`.
        forbidden_imports: &["tauri", "lattice_desktop", "lattice", "gix", "imara_diff"],
        forbidden_import_prefixes: &["tauri_", "candle_"],
        allowed_imports: &[],
        reason: "lattice-llm may not depend on lattice-desktop, tauri*, candle-*, or git adapter crates",
    },
    CrateRule {
        crate_name: "lattice-audio",
        // `lattice` is `lattice-desktop`'s library crate name.
        forbidden_packages: &[
            "lattice-desktop",
            "lattice",
            "tauri",
            "sqlx",
            "gix",
            "imara-diff",
        ],
        forbidden_package_prefixes: &["tauri-"],
        allowed_packages: &[],
        forbidden_imports: &[
            "lattice_desktop",
            "lattice",
            "tauri",
            "sqlx",
            "gix",
            "imara_diff",
        ],
        forbidden_import_prefixes: &["tauri_"],
        allowed_imports: &[],
        reason: "lattice-audio holds engines only and may not depend on lattice-desktop, tauri, sqlx, or git adapter crates",
    },
    CrateRule {
        crate_name: "lattice-indexing",
        forbidden_packages: &["tauri", "lattice-desktop", "lattice", "gix", "imara-diff"],
        forbidden_package_prefixes: &["tauri-", "candle-"],
        allowed_packages: &[],
        // `lattice-desktop`'s library crate is named `lattice`.
        forbidden_imports: &["tauri", "lattice_desktop", "lattice", "gix", "imara_diff"],
        forbidden_import_prefixes: &["tauri_", "candle_"],
        allowed_imports: &[],
        reason: "lattice-indexing may not depend on lattice-desktop, tauri*, candle-*, or git adapter crates",
    },
    CrateRule {
        crate_name: "lattice-store",
        forbidden_packages: &["tauri", "lattice-desktop", "lattice", "gix", "imara-diff"],
        forbidden_package_prefixes: &["tauri-", "candle-"],
        allowed_packages: &[],
        forbidden_imports: &["tauri", "lattice_desktop", "lattice", "gix", "imara_diff"],
        forbidden_import_prefixes: &["tauri_", "candle_"],
        allowed_imports: &[],
        reason: "lattice-store may not depend on lattice-desktop, tauri*, candle-*, or git adapter crates",
    },
    CrateRule {
        crate_name: "lattice-chat",
        forbidden_packages: &["tauri", "lattice-desktop", "lattice", "gix", "imara-diff"],
        forbidden_package_prefixes: &["tauri-", "candle-"],
        allowed_packages: &[],
        forbidden_imports: &["tauri", "lattice_desktop", "lattice", "gix", "imara_diff"],
        forbidden_import_prefixes: &["tauri_", "candle_"],
        allowed_imports: &[],
        reason: "lattice-chat may not depend on lattice-desktop, tauri*, candle-*, or git adapter crates",
    },
    CrateRule {
        crate_name: "lattice-review",
        forbidden_packages: &[
            "tauri",
            "lattice-desktop",
            "lattice",
            "gix",
            "imara-diff",
            "reqwest",
            "lattice-git",
            "lattice-forge",
        ],
        forbidden_package_prefixes: &["tauri-", "candle-"],
        allowed_packages: &[],
        forbidden_imports: &[
            "tauri",
            "lattice_desktop",
            "lattice",
            "gix",
            "imara_diff",
            "reqwest",
            "lattice_git",
            "lattice_forge",
        ],
        forbidden_import_prefixes: &["tauri_", "candle_"],
        allowed_imports: &[],
        reason: "lattice-review may not depend on lattice-desktop, tauri*, candle-*, reqwest, or git/forge adapter crates",
    },
    CrateRule {
        crate_name: "lattice-web",
        forbidden_packages: &["tauri", "lattice-desktop", "lattice", "gix", "imara-diff"],
        forbidden_package_prefixes: &["tauri-", "candle-"],
        allowed_packages: &[],
        forbidden_imports: &["tauri", "lattice_desktop", "lattice", "gix", "imara_diff"],
        forbidden_import_prefixes: &["tauri_", "candle_"],
        allowed_imports: &[],
        reason: "lattice-web may not depend on lattice-desktop, tauri*, candle-*, or git adapter crates",
    },
    CrateRule {
        crate_name: "lattice-sync",
        forbidden_packages: &["tauri", "lattice", "gix", "imara-diff"],
        forbidden_package_prefixes: &["lattice-", "tauri-", "candle-"],
        allowed_packages: &[],
        forbidden_imports: &["tauri", "lattice", "gix", "imara_diff"],
        forbidden_import_prefixes: &["lattice_", "tauri_", "candle_"],
        allowed_imports: &[],
        reason: "lattice-sync is a standalone service and may not depend on any lattice-* crate, tauri*, candle-*, or git adapter crates",
    },
];

impl CrateRule {
    fn forbids_package(&self, name: &str) -> bool {
        if self.allowed_packages.contains(&name) {
            return false;
        }
        self.forbidden_packages.contains(&name)
            || self
                .forbidden_package_prefixes
                .iter()
                .any(|prefix| name.starts_with(prefix))
    }

    fn is_self_crate_import(&self, name: &str) -> bool {
        self.crate_name.len() == name.len()
            && self
                .crate_name
                .bytes()
                .zip(name.bytes())
                .all(|(pkg, ident)| pkg == ident || (pkg == b'-' && ident == b'_'))
    }

    fn forbids_import(&self, name: &str) -> bool {
        if self.is_self_crate_import(name) || self.allowed_imports.contains(&name) {
            return false;
        }
        self.forbidden_imports.contains(&name)
            || self
                .forbidden_import_prefixes
                .iter()
                .any(|prefix| name.starts_with(prefix))
    }
}

/// Checks every crate source root whose parent directory matches one of `RULES`.
pub fn check(roots: &[PathBuf], failures: &mut usize) -> Result<(), Error> {
    let mut seen = HashSet::new();
    for src_root in roots {
        let canonical = src_root
            .canonicalize()
            .map_err(|e| format!("{}: {e}", src_root.display()))?;
        let Some(crate_dir) = canonical.parent() else {
            continue;
        };
        if !seen.insert(crate_dir.to_path_buf()) {
            continue;
        }
        let Some(crate_name) = crate_dir.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(rule) = RULES.iter().find(|rule| rule.crate_name == crate_name) else {
            continue;
        };
        let manifest = crate_dir.join("Cargo.toml");
        let manifest_text =
            fs::read_to_string(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
        for (line, pkg) in forbidden_manifest_deps(&manifest_text, rule) {
            eprintln!(
                "VIOLATION: {}:{} depends on {pkg} ({})",
                manifest.display(),
                line,
                rule.reason
            );
            *failures += 1;
        }
        for dir_name in ["src", "tests", "examples"] {
            let dir = crate_dir.join(dir_name);
            if dir.is_dir() {
                check_source_dir(&dir, rule, failures)?;
            }
        }
        let build_script = crate_dir.join("build.rs");
        if build_script.is_file() {
            check_source_file(&build_script, rule, failures)?;
        }
    }
    Ok(())
}

fn check_source_dir(dir: &Path, rule: &CrateRule, failures: &mut usize) -> Result<(), Error> {
    let mut directories = vec![dir.to_path_buf()];
    while let Some(current) = directories.pop() {
        let mut entries = fs::read_dir(&current)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>()?;
        entries.sort();
        for path in entries {
            if path.is_dir() {
                directories.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                check_source_file(&path, rule, failures)?;
            }
        }
    }
    Ok(())
}

fn check_source_file(path: &Path, rule: &CrateRule, failures: &mut usize) -> Result<(), Error> {
    let source = fs::read_to_string(path)?;
    let violations =
        inspect_imports(&source, rule).map_err(|e| format!("{}: {e}", path.display()))?;
    for (line, imported) in violations {
        eprintln!(
            "VIOLATION: {}:{} imports {imported} ({})",
            path.display(),
            line,
            rule.reason
        );
        *failures += 1;
    }
    Ok(())
}

/// Active TOML section while scanning a `Cargo.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Other,
    /// `[dependencies]`, `[dev-dependencies]`, `[build-dependencies]`, or
    /// `[target.<cfg>.<kind>]`.
    DepTable,
    /// `[dependencies.<name>]` or `[target.<cfg>.<kind>.<name>]`.
    DepSubtable,
}

fn is_dep_kind(segment: &str) -> bool {
    matches!(
        segment,
        "dependencies" | "dev-dependencies" | "build-dependencies"
    )
}

/// Returns `(line_number, package_name)` for every forbidden dependency found in
/// a crate `Cargo.toml`.
fn forbidden_manifest_deps(text: &str, rule: &CrateRule) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    let mut section = Section::Other;

    for (index, raw_line) in text.lines().enumerate() {
        let line_no = index + 1;
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            if rest.starts_with('[') {
                // Array-of-tables header such as `[[bin]]`.
                section = Section::Other;
                continue;
            }
            let Some(header) = rest.strip_suffix(']') else {
                section = Section::Other;
                continue;
            };
            let segments = split_toml_dotted(header.trim());
            let (next_section, subtable_dep) = classify_header(&segments);
            section = next_section;
            if let Some(dep) = subtable_dep {
                if rule.forbids_package(&dep) {
                    found.push((line_no, dep));
                }
            }
            continue;
        }

        let Some((raw_key, raw_val)) = split_once_unquoted(line, '=') else {
            continue;
        };
        let key_segments = split_toml_dotted(raw_key.trim());
        let val = raw_val.trim();

        match section {
            Section::Other => {}
            Section::DepTable => {
                if let Some(first) = key_segments.first() {
                    if rule.forbids_package(first) {
                        found.push((line_no, first.clone()));
                    }
                }
                if key_segments.len() >= 2 && key_segments.get(1).is_some_and(|s| s == "package") {
                    if let Some(pkg) = parse_toml_string(val) {
                        if rule.forbids_package(&pkg) {
                            found.push((line_no, pkg));
                        }
                    }
                } else if let Some(pkg) = inline_table_package(val) {
                    if rule.forbids_package(&pkg) {
                        found.push((line_no, pkg));
                    }
                }
            }
            Section::DepSubtable => {
                if key_segments.len() == 1 && key_segments[0] == "package" {
                    if let Some(pkg) = parse_toml_string(val) {
                        if rule.forbids_package(&pkg) {
                            found.push((line_no, pkg));
                        }
                    }
                }
            }
        }
    }
    found
}

fn classify_header(segments: &[String]) -> (Section, Option<String>) {
    match segments {
        [kind] if is_dep_kind(kind) => (Section::DepTable, None),
        [kind, dep] if is_dep_kind(kind) => (Section::DepSubtable, Some(dep.clone())),
        [target, _cfg, kind] if target == "target" && is_dep_kind(kind) => {
            (Section::DepTable, None)
        }
        [target, _cfg, kind, dep] if target == "target" && is_dep_kind(kind) => {
            (Section::DepSubtable, Some(dep.clone()))
        }
        _ => (Section::Other, None),
    }
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                '#' => return &line[..idx],
                _ => {}
            }
        }
    }
    line
}

fn split_once_unquoted(text: &str, needle: char) -> Option<(&str, &str)> {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in text.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else if ch == '"' {
            in_double = true;
        } else if ch == '\'' {
            in_single = true;
        } else if ch == needle {
            return Some((&text[..idx], &text[idx + ch.len_utf8()..]));
        }
    }
    None
}

fn split_toml_dotted(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = text;
    while let Some((head, tail)) = split_once_unquoted(rest, '.') {
        let trimmed = head.trim();
        if !trimmed.is_empty() {
            parts.push(unquote_toml_key(trimmed));
        }
        rest = tail;
    }
    let trimmed = rest.trim();
    if !trimmed.is_empty() {
        parts.push(unquote_toml_key(trimmed));
    }
    parts
}

fn unquote_toml_key(key: &str) -> String {
    parse_toml_string(key).unwrap_or_else(|| key.to_string())
}

fn parse_toml_string(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            } else {
                out.push(ch);
            }
        }
        return Some(out);
    }
    if let Some(inner) = trimmed
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
    {
        return Some(inner.to_string());
    }
    None
}

fn inline_table_package(value: &str) -> Option<String> {
    let inner = value
        .trim()
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))?;
    for entry in split_inline_entries(inner) {
        let Some((key, val)) = split_once_unquoted(entry, '=') else {
            continue;
        };
        if unquote_toml_key(key.trim()) == "package" {
            return parse_toml_string(val);
        }
    }
    None
}

fn split_inline_entries(text: &str) -> Vec<&str> {
    let mut entries = Vec::new();
    let mut start = 0;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut depth = 0usize;
    for (idx, ch) in text.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                '{' | '[' => depth += 1,
                '}' | ']' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    entries.push(&text[start..idx]);
                    start = idx + 1;
                }
                _ => {}
            }
        }
    }
    entries.push(&text[start..]);
    entries
}

struct ImportVisitor<'a> {
    rule: &'a CrateRule,
    violations: Vec<(usize, String)>,
}

impl ImportVisitor<'_> {
    fn check_root(&mut self, segments: &[String], line: usize, allow_single: bool) {
        let Some(first) = segments.first() else {
            return;
        };
        if !allow_single && segments.len() < 2 {
            return;
        }
        if self.rule.forbids_import(first) {
            self.violations.push((line, segments.join("::")));
        }
    }

    fn use_tree(&mut self, tree: &UseTree, mut prefix: Vec<String>) {
        match tree {
            UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                self.use_tree(&path.tree, prefix);
            }
            UseTree::Group(group) => {
                for item in &group.items {
                    self.use_tree(item, prefix.clone());
                }
            }
            UseTree::Name(name) => {
                prefix.push(name.ident.to_string());
                self.check_root(&prefix, name.ident.span().start().line, true);
            }
            UseTree::Rename(rename) => {
                prefix.push(rename.ident.to_string());
                self.check_root(&prefix, rename.ident.span().start().line, true);
            }
            UseTree::Glob(glob) => {
                self.check_root(&prefix, glob.star_token.span.start().line, true);
            }
        }
    }
}

impl<'ast> Visit<'ast> for ImportVisitor<'_> {
    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        if attr.path().is_ident("derive") {
            if let Ok(paths) = attr.parse_args_with(
                syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
            ) {
                for path in paths {
                    let segments: Vec<String> =
                        path.segments.iter().map(|s| s.ident.to_string()).collect();
                    let line = path
                        .segments
                        .first()
                        .map_or(1, |s| s.ident.span().start().line);
                    self.check_root(&segments, line, path.leading_colon.is_some());
                }
            }
        }
        visit::visit_attribute(self, attr);
    }

    fn visit_item_extern_crate(&mut self, item: &'ast syn::ItemExternCrate) {
        let name = item.ident.to_string();
        if self.rule.forbids_import(&name) {
            self.violations.push((
                item.ident.span().start().line,
                format!("extern crate {name}"),
            ));
        }
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        self.use_tree(&item.tree, Vec::new());
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        let line = path
            .segments
            .first()
            .map_or(1, |s| s.ident.span().start().line);
        self.check_root(&segments, line, path.leading_colon.is_some());
        visit::visit_path(self, path);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        visit::visit_macro(self, mac);
        for (segments, leading_colon, line) in token_paths(mac.tokens.clone()) {
            self.check_root(&segments, line, leading_colon);
        }
    }
}

/// Checks every item in `source` (including `#[cfg(test)]`, since forbidden
/// crates are also forbidden in `[dev-dependencies]`).
fn inspect_imports(source: &str, rule: &CrateRule) -> Result<Vec<(usize, String)>, syn::Error> {
    let ast = syn::parse_file(source)?;
    let mut visitor = ImportVisitor {
        rule,
        violations: Vec::new(),
    };
    visitor.visit_file(&ast);
    Ok(visitor.violations)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule_for(name: &str) -> &'static CrateRule {
        RULES
            .iter()
            .find(|rule| rule.crate_name == name)
            .expect("rule exists")
    }

    #[test]
    fn manifest_check_catches_direct_renamed_subtable_target_and_ignores_comments() {
        let manifest = r#"
[package]
name = "lattice-hub"

[dependencies]
# sqlx = "0.8"
lattice-core = { path = "../lattice-core" }
db = { package = "sqlx", version = "0.8" }
axum.workspace = true
"reqwest" = "0.12"
serde = "1.0" # package = "tauri"

[dev-dependencies.rmcp]
version = "0.1"

[target.'cfg(unix)'.dependencies]
hyper = "1"
alias = { package = "lattice-desktop", path = "../lattice-desktop" }

[dependencies.custom_alias]
package = "tauri"
version = "2"

[features]
default = []
"#;
        let found: Vec<String> = forbidden_manifest_deps(manifest, rule_for("lattice-hub"))
            .into_iter()
            .map(|(_, pkg)| pkg)
            .collect();
        assert_eq!(
            found,
            vec![
                "lattice-core",
                "sqlx",
                "axum",
                "reqwest",
                "rmcp",
                "hyper",
                "lattice-desktop",
                "tauri",
            ]
        );
    }

    #[test]
    fn manifest_check_enforces_mcp_and_stdio_rules() {
        let mcp_manifest = r#"
[dependencies]
lattice-hub = { path = "../lattice-hub" }
axum = { workspace = true }
sqlx = { workspace = true }
tauri = "2"
lattice-desktop = { path = "../lattice-desktop" }
"#;
        let found: Vec<String> = forbidden_manifest_deps(mcp_manifest, rule_for("lattice-mcp"))
            .into_iter()
            .map(|(_, pkg)| pkg)
            .collect();
        assert_eq!(found, vec!["sqlx", "tauri", "lattice-desktop"]);

        let stdio_manifest = r#"
[dependencies]
reqwest = "0.12"
lattice-core = { path = "../lattice-core" }
hub = { package = "lattice-hub", path = "../lattice-hub" }
lattice-mcp = { path = "../lattice-mcp" }
"#;
        let found: Vec<String> =
            forbidden_manifest_deps(stdio_manifest, rule_for("lattice-mcp-stdio"))
                .into_iter()
                .map(|(_, pkg)| pkg)
                .collect();
        assert_eq!(found, vec!["lattice-core", "lattice-hub", "lattice-mcp"]);
    }

    #[test]
    fn manifest_check_keeps_llm_off_all_tauri_and_desktop() {
        let manifest = r#"
[dependencies]
lattice-core = { path = "../lattice-core" }
sqlx = { workspace = true }
tauri-utils = "2.9.3"
tauri = "2"

[dev-dependencies]
shell = { package = "lattice-desktop", path = "../lattice-desktop" }
"#;
        let found: Vec<String> = forbidden_manifest_deps(manifest, rule_for("lattice-llm"))
            .into_iter()
            .map(|(_, pkg)| pkg)
            .collect();
        assert_eq!(found, vec!["tauri-utils", "tauri", "lattice-desktop"]);
    }

    #[test]
    fn import_check_keeps_llm_off_all_tauri_and_desktop() {
        let source = r#"
use lattice_core::shared::error::AppError;
use sqlx::SqlitePool;
use tauri_utils::platform;
use tauri::AppHandle;
use lattice_desktop::features;
fn paths() {
    let _ = tauri_utils::platform::current_exe();
    let _ = lattice::container();
}
"#;
        let found: Vec<String> = inspect_imports(source, rule_for("lattice-llm"))
            .unwrap()
            .into_iter()
            .map(|(_, item)| item)
            .collect();
        assert_eq!(
            found,
            vec![
                "tauri_utils::platform",
                "tauri::AppHandle",
                "lattice_desktop::features",
                "tauri_utils::platform::current_exe",
                "lattice::container",
            ]
        );
    }

    #[test]
    fn audio_rule_catches_app_tauri_and_sqlx_dependencies_and_imports() {
        let manifest = r#"
[dependencies]
lattice-core = { path = "../lattice-core" }
lattice-desktop = { path = "../lattice-desktop" }
app = { package = "lattice", path = "../lattice-desktop" }
tauri = "2"
tauri-plugin-shell = "2.0"
sqlx = { workspace = true }
"#;
        let found: Vec<String> = forbidden_manifest_deps(manifest, rule_for("lattice-audio"))
            .into_iter()
            .map(|(_, pkg)| pkg)
            .collect();
        assert_eq!(
            found,
            vec![
                "lattice-desktop",
                "lattice",
                "tauri",
                "tauri-plugin-shell",
                "sqlx",
            ]
        );

        let source = r#"
use lattice_core::domain::DocumentId;
use lattice_desktop::container;
use lattice::features;
use tauri::AppHandle;
use tauri_plugin_shell::ShellExt;
use sqlx::SqlitePool;
"#;
        let found: Vec<String> = inspect_imports(source, rule_for("lattice-audio"))
            .unwrap()
            .into_iter()
            .map(|(_, item)| item)
            .collect();
        assert_eq!(
            found,
            vec![
                "lattice_desktop::container",
                "lattice::features",
                "tauri::AppHandle",
                "tauri_plugin_shell::ShellExt",
                "sqlx::SqlitePool",
            ]
        );
    }

    #[test]
    fn import_check_catches_use_extern_path_derive_macro_and_allows_locals() {
        let source = r#"
use lattice_core::domain::DocumentId;
use sqlx::{Pool, query as q};
use ::tauri::Window;
use axum as web;
extern crate reqwest as client;
#[derive(rmcp::Schemars)]
struct Req;
fn local_vars() {
    let axum = 1;
    let _ = axum;
    let _ = hyper::StatusCode::OK;
    wrap!(lattice_desktop::foo);
}
#[cfg(test)]
mod tests {
    use lattice::container;
}
"#;
        let found: Vec<String> = inspect_imports(source, rule_for("lattice-hub"))
            .unwrap()
            .into_iter()
            .map(|(_, item)| item)
            .collect();
        assert_eq!(
            found,
            vec![
                "lattice_core::domain::DocumentId",
                "sqlx::Pool",
                "sqlx::query",
                "tauri::Window",
                "axum",
                "extern crate reqwest",
                "rmcp::Schemars",
                "hyper::StatusCode::OK",
                "lattice_desktop::foo",
                "lattice::container",
            ]
        );
    }

    #[test]
    fn import_check_forbids_all_lattice_crates_in_stdio_bridge() {
        let source = r#"
use std::io;
use lattice_core::x;
use lattice_hub::y;
use lattice_mcp::z;
use lattice::w;
"#;
        let found: Vec<String> = inspect_imports(source, rule_for("lattice-mcp-stdio"))
            .unwrap()
            .into_iter()
            .map(|(_, item)| item)
            .collect();
        assert_eq!(
            found,
            vec![
                "lattice_core::x",
                "lattice_hub::y",
                "lattice_mcp::z",
                "lattice::w",
            ]
        );
    }

    #[test]
    fn non_desktop_crates_forbid_tauri_and_tauri_prefixed_deps_and_imports() {
        let manifest = r#"
[dependencies]
tauri = "2"
tauri-utils = "2.9.3"
serde = "1"
"#;
        let source = r#"
use tauri::Manager;
use tauri_utils::platform::current_exe;
"#;
        for crate_name in [
            "lattice-core",
            "lattice-learning",
            "lattice-index",
            "lattice-indexing",
            "lattice-store",
            "lattice-llm",
            "lattice-audio",
            "lattice-git",
            "lattice-forge",
            "lattice-hub",
            "lattice-mcp",
            "lattice-mcp-stdio",
            "lattice-chat",
            "lattice-review",
            "lattice-web",
            "lattice-sync",
        ] {
            let rule = rule_for(crate_name);
            let deps: Vec<String> = forbidden_manifest_deps(manifest, rule)
                .into_iter()
                .map(|(_, pkg)| pkg)
                .collect();
            assert_eq!(deps, vec!["tauri", "tauri-utils"], "{crate_name} manifest");

            let imports: Vec<String> = inspect_imports(source, rule)
                .unwrap()
                .into_iter()
                .map(|(_, item)| item)
                .collect();
            assert_eq!(
                imports,
                vec!["tauri::Manager", "tauri_utils::platform::current_exe"],
                "{crate_name} imports"
            );
        }
    }

    #[test]
    fn llm_forbids_all_tauri_crates_and_heavy_non_owned_crates() {
        let manifest = r#"
[dependencies]
tauri-utils = "2.9.3"
tauri-plugin-shell = "2"
tauri-runtime = "2"
tauri-specta = "2"
tauri-build = "2"
candle-core = "0.11"
gix = "0.91"
imara-diff = "0.2"
lattice = { path = "../lattice-desktop" }
"#;
        let found: Vec<String> = forbidden_manifest_deps(manifest, rule_for("lattice-llm"))
            .into_iter()
            .map(|(_, pkg)| pkg)
            .collect();
        assert_eq!(
            found,
            vec![
                "tauri-utils",
                "tauri-plugin-shell",
                "tauri-runtime",
                "tauri-specta",
                "tauri-build",
                "candle-core",
                "gix",
                "imara-diff",
                "lattice",
            ]
        );

        let source = r#"
use tauri_utils::platform::current_exe;
use tauri_plugin_shell::ShellExt;
use tauri_runtime::Runtime;
use tauri_specta::Builder;
use candle_core::Device;
use gix::Repository;
"#;
        let found: Vec<String> = inspect_imports(source, rule_for("lattice-llm"))
            .unwrap()
            .into_iter()
            .map(|(_, item)| item)
            .collect();
        assert_eq!(
            found,
            vec![
                "tauri_utils::platform::current_exe",
                "tauri_plugin_shell::ShellExt",
                "tauri_runtime::Runtime",
                "tauri_specta::Builder",
                "candle_core::Device",
                "gix::Repository",
            ]
        );
    }

    #[test]
    fn chat_review_and_web_forbid_desktop_tauri_and_unauthorized_heavy_crates() {
        let manifest = r#"
[dependencies]
lattice-core = { path = "../lattice-core" }
tauri = "2"
tauri-plugin-dialog = "2"
lattice-desktop = { path = "../lattice-desktop" }
app = { package = "lattice", path = "../lattice-desktop" }
candle-core = "0.11"
gix = "0.91"
imara-diff = "0.2"
"#;
        let source = r#"
use lattice_core::domain::DocumentId;
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;
use lattice_desktop::container;
use lattice::features;
use candle_nn::VarBuilder;
use gix::Repository;
use imara_diff::Diff;
"#;
        for name in ["lattice-chat", "lattice-review", "lattice-web"] {
            let deps: Vec<String> = forbidden_manifest_deps(manifest, rule_for(name))
                .into_iter()
                .map(|(_, pkg)| pkg)
                .collect();
            assert_eq!(
                deps,
                vec![
                    "tauri",
                    "tauri-plugin-dialog",
                    "lattice-desktop",
                    "lattice",
                    "candle-core",
                    "gix",
                    "imara-diff",
                ],
                "{name} manifest"
            );

            let imports: Vec<String> = inspect_imports(source, rule_for(name))
                .unwrap()
                .into_iter()
                .map(|(_, item)| item)
                .collect();
            assert_eq!(
                imports,
                vec![
                    "tauri::AppHandle",
                    "tauri_plugin_dialog::DialogExt",
                    "lattice_desktop::container",
                    "lattice::features",
                    "candle_nn::VarBuilder",
                    "gix::Repository",
                    "imara_diff::Diff",
                ],
                "{name} imports"
            );
        }
    }

    #[test]
    fn review_rule_forbids_reqwest_and_direct_git_or_forge_adapters() {
        let manifest = r#"
[dependencies]
lattice-core = { path = "../lattice-core" }
reqwest = "0.12"
lattice-git = { path = "../lattice-git" }
lattice-forge = { path = "../lattice-forge" }
"#;
        let deps: Vec<String> = forbidden_manifest_deps(manifest, rule_for("lattice-review"))
            .into_iter()
            .map(|(_, pkg)| pkg)
            .collect();
        assert_eq!(deps, vec!["reqwest", "lattice-git", "lattice-forge"]);

        let source = r#"
use reqwest::Client;
use lattice_git::GixOpener;
use lattice_forge::ForgeRegistry;
"#;
        let imports: Vec<String> = inspect_imports(source, rule_for("lattice-review"))
            .unwrap()
            .into_iter()
            .map(|(_, item)| item)
            .collect();
        assert_eq!(
            imports,
            vec![
                "reqwest::Client",
                "lattice_git::GixOpener",
                "lattice_forge::ForgeRegistry",
            ]
        );
    }

    #[test]
    fn check_enforces_lattice_core_rule_and_deduplicates_roots() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "lattice-crate-boundaries-core-{}-{unique}",
            std::process::id()
        ));
        let core_dir = base.join("lattice-core");
        let core_src = core_dir.join("src");
        fs::create_dir_all(&core_src).unwrap();
        fs::write(
            core_dir.join("Cargo.toml"),
            "[package]\nname = \"lattice-core\"\n[dependencies]\ntauri = \"2\"\n",
        )
        .unwrap();
        fs::write(core_src.join("lib.rs"), "use tauri::Manager;\n").unwrap();

        let mut failures = 0;
        let result = check(&[core_src.clone(), core_src], &mut failures);
        fs::remove_dir_all(&base).unwrap();
        result.unwrap();
        assert_eq!(failures, 2, "manifest + source, checked once");
    }

    #[test]
    fn manifest_check_keeps_the_app_and_tauri_out_of_indexing_and_store() {
        let manifest = r#"
[dependencies]
lattice-core = { path = "../lattice-core" }
lattice-store = { path = "../lattice-store" }
sqlx = { workspace = true }
tauri = "2"

[dev-dependencies]
app = { package = "lattice-desktop", path = "../lattice-desktop" }
"#;
        for name in ["lattice-indexing", "lattice-store"] {
            let found: Vec<String> = forbidden_manifest_deps(manifest, rule_for(name))
                .into_iter()
                .map(|(_, pkg)| pkg)
                .collect();
            assert_eq!(found, vec!["tauri", "lattice-desktop"], "{name}");
        }
    }

    #[test]
    fn import_check_keeps_the_app_and_tauri_out_of_indexing_and_store() {
        let source = r#"
use lattice_core::domain::DocumentId;
use lattice_store::document::DocumentRepository;
use sqlx::SqlitePool;
use tauri::AppHandle;
use lattice::container;
fn run() {
    let _ = lattice_desktop::run;
}
"#;
        for name in ["lattice-indexing", "lattice-store"] {
            let found: Vec<String> = inspect_imports(source, rule_for(name))
                .unwrap()
                .into_iter()
                .map(|(_, item)| item)
                .collect();
            assert_eq!(
                found,
                vec![
                    "tauri::AppHandle",
                    "lattice::container",
                    "lattice_desktop::run",
                ],
                "{name}"
            );
        }
    }

    #[test]
    fn leaf_crates_forbid_all_lattice_prefix_deps_and_mcp_allows_only_hub() {
        let manifest = r#"
[dependencies]
lattice-core = { path = "../lattice-core" }
lattice-hub = { path = "../lattice-hub" }
lattice-store = { path = "../lattice-store" }
lattice-chat = { path = "../lattice-chat" }
lattice-sync = { path = "../lattice-sync" }
"#;
        let source = r#"
use lattice_core::domain::DocumentId;
use lattice_hub::Hub;
use lattice_mcp::router;
use lattice_store::document::DocumentRepository;
use lattice_chat::conversation::dto::MessageDto;
use lattice_sync::config::AppConfig;
"#;
        for (crate_name, expected_imports) in [
            (
                "lattice-core",
                vec![
                    "lattice_hub::Hub",
                    "lattice_mcp::router",
                    "lattice_store::document::DocumentRepository",
                    "lattice_chat::conversation::dto::MessageDto",
                    "lattice_sync::config::AppConfig",
                ],
            ),
            (
                "lattice-hub",
                vec![
                    "lattice_core::domain::DocumentId",
                    "lattice_mcp::router",
                    "lattice_store::document::DocumentRepository",
                    "lattice_chat::conversation::dto::MessageDto",
                    "lattice_sync::config::AppConfig",
                ],
            ),
            (
                "lattice-sync",
                vec![
                    "lattice_core::domain::DocumentId",
                    "lattice_hub::Hub",
                    "lattice_mcp::router",
                    "lattice_store::document::DocumentRepository",
                    "lattice_chat::conversation::dto::MessageDto",
                ],
            ),
        ] {
            let deps: Vec<String> = forbidden_manifest_deps(manifest, rule_for(crate_name))
                .into_iter()
                .map(|(_, pkg)| pkg)
                .collect();
            assert_eq!(
                deps,
                vec![
                    "lattice-core",
                    "lattice-hub",
                    "lattice-store",
                    "lattice-chat",
                    "lattice-sync",
                ],
                "{crate_name} manifest"
            );
            let imports: Vec<String> = inspect_imports(source, rule_for(crate_name))
                .unwrap()
                .into_iter()
                .map(|(_, item)| item)
                .collect();
            assert_eq!(imports, expected_imports, "{crate_name} imports");
        }

        let mcp_deps: Vec<String> = forbidden_manifest_deps(manifest, rule_for("lattice-mcp"))
            .into_iter()
            .map(|(_, pkg)| pkg)
            .collect();
        assert_eq!(
            mcp_deps,
            vec![
                "lattice-core",
                "lattice-store",
                "lattice-chat",
                "lattice-sync"
            ]
        );

        let mcp_imports: Vec<String> = inspect_imports(source, rule_for("lattice-mcp"))
            .unwrap()
            .into_iter()
            .map(|(_, item)| item)
            .collect();
        assert_eq!(
            mcp_imports,
            vec![
                "lattice_core::domain::DocumentId",
                "lattice_store::document::DocumentRepository",
                "lattice_chat::conversation::dto::MessageDto",
                "lattice_sync::config::AppConfig",
            ]
        );
    }

    #[test]
    fn check_scans_examples_and_build_rs_in_addition_to_src_and_tests() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "lattice-crate-boundaries-examples-build-{}-{unique}",
            std::process::id()
        ));
        let crate_dir = base.join("lattice-core");
        let src_dir = crate_dir.join("src");
        let examples_dir = crate_dir.join("examples");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&examples_dir).unwrap();
        fs::write(
            crate_dir.join("Cargo.toml"),
            "[package]\nname = \"lattice-core\"\n",
        )
        .unwrap();
        fs::write(src_dir.join("lib.rs"), "pub fn ok() {}\n").unwrap();
        fs::write(
            examples_dir.join("demo.rs"),
            "use lattice_hub::Hub;\nfn main() {}\n",
        )
        .unwrap();
        fs::write(
            crate_dir.join("build.rs"),
            "use tauri_build::build;\nfn main() { build(); }\n",
        )
        .unwrap();

        let mut failures = 0;
        let result = check(&[src_dir], &mut failures);
        fs::remove_dir_all(&base).unwrap();
        result.unwrap();
        assert_eq!(failures, 2, "one in examples/demo.rs and one in build.rs");
    }
}
