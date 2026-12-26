//! Read-only filesystem work inside a scope: listing, reading, searching and
//! finding files. Nothing here writes to the folder; saving a file is `edit`.
//!
//! Walking honours `.gitignore` (inside a git repository or not) and always
//! skips `.git`. Symlinks are never followed by a walk; a listing shows one
//! only when it resolves inside the scope.

use super::dto::{
    ExplorerEntryDto, ExplorerEntryKind, ExplorerFileDto, ExplorerListingDto,
    ExplorerSearchMatchDto, ExplorerSearchResultDto,
};
use crate::infrastructure::services::memory_admission::{
    check_read_bytes_admission, MemoryOperation, MemoryProbe, SysinfoMemoryProbe,
};
use ignore::WalkBuilder;
use lattice_core::domain::file_edit::{self, split_bom, DiskText, Fingerprint};
use lattice_core::shared::fs::language::language_for;
use lattice_core::shared::fs::scope::{Scope, ScopedPath};
use lattice_core::shared::path_safety::reject_parent_components;
use lattice_core::shared::{AppError, Result};
use regex::{Regex, RegexBuilder};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Files over this are not opened as text: the viewer and the model get the
/// size and a `too_large` flag instead. It is the limit of what can be edited
/// and saved too, which the domain owns, so a file a save writes is always one
/// that opens again.
pub const MAX_TEXT_BYTES: u64 = file_edit::MAX_TEXT_BYTES as u64;

/// A NUL byte in this prefix marks a file as binary, as git decides it.
const BINARY_SNIFF_BYTES: usize = 8 * 1024;

const PREVIEW_CHARS: usize = 200;

/// How far one interactive search or find walks before stopping and setting
/// `truncated`. Bounded by `time_budget` so a synchronous query over a slow or
/// network-mounted volume stays responsive without imposing an arbitrary file
/// count ceiling (`max_files` defaults to `usize::MAX` and is only lowered in
/// unit tests).
#[derive(Debug, Clone, Copy)]
pub struct WalkBounds {
    pub max_files: usize,
    pub time_budget: Duration,
}

impl Default for WalkBounds {
    fn default() -> Self {
        Self {
            max_files: usize::MAX,
            time_budget: Duration::from_secs(2),
        }
    }
}

fn walker(start: &Path) -> WalkBuilder {
    let mut builder = WalkBuilder::new(start);
    // Dotfiles are ordinary files here (`.github`, `.env.example`); only
    // `.gitignore` decides what is dimmed. `require_git(false)` honours a
    // `.gitignore` in a folder that is not a repository.
    builder.hidden(false).require_git(false).follow_links(false);
    builder
}

pub(super) fn is_git_dir(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == ".git")
}

/// Whether `target` (a lexical path under the root) is ignored, itself or
/// through an ignored ancestor. Walks only the chain of directories leading to
/// it, so the cost is one directory read per level.
pub(super) fn is_ignored(scope: &Scope, target: &Path) -> bool {
    if target == scope.root() {
        return false;
    }
    let wanted = target.to_path_buf();
    let mut builder = walker(scope.root());
    builder
        .filter_entry(move |entry| !is_git_dir(entry.path()) && wanted.starts_with(entry.path()));
    !builder
        .build()
        .filter_map(|entry| entry.ok())
        .any(|entry| entry.path() == target)
}

pub fn list_dir(scope: &Scope, path: &str) -> Result<ExplorerListingDto> {
    let dir = scope.resolve(path)?;
    if !dir.canonical.is_dir() {
        return Err(AppError::InvalidInput(format!(
            "Not a folder: {}",
            dir.relative
        )));
    }
    // Children of an ignored directory are ignored too, though no pattern
    // names them; the walker alone would call them clean.
    let parent_ignored = is_ignored(scope, &dir.lexical);
    let kept: HashSet<OsString> = {
        let mut builder = walker(&dir.canonical);
        builder.max_depth(Some(1));
        builder
            .build()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.depth() == 1)
            .map(|entry| entry.file_name().to_os_string())
            .collect()
    };

    let read = std::fs::read_dir(&dir.canonical).map_err(|error| AppError::FileRead {
        path: dir.relative.clone(),
        reason: error.to_string(),
    })?;
    let mut entries = Vec::new();
    for entry in read.filter_map(|entry| entry.ok()) {
        let file_name = entry.file_name();
        if file_name == ".git" {
            continue;
        }
        let name = file_name.to_string_lossy().into_owned();
        let relative = join_relative(&dir.relative, &name);
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        // A symlink is listed by what it points at, and only when that is
        // inside the scope; one pointing out could not be opened anyway.
        let metadata = if file_type.is_symlink() {
            match scope.resolve(&relative) {
                Ok(target) => std::fs::metadata(&target.canonical).ok(),
                Err(_) => None,
            }
        } else {
            entry.metadata().ok()
        };
        let Some(metadata) = metadata else {
            continue;
        };
        let kind = if metadata.is_dir() {
            ExplorerEntryKind::Directory
        } else {
            ExplorerEntryKind::File
        };
        entries.push(ExplorerEntryDto {
            size: (kind == ExplorerEntryKind::File).then_some(metadata.len()),
            ignored: parent_ignored || !kept.contains(&file_name),
            name,
            path: relative,
            kind,
        });
    }
    entries.sort_by(|a, b| {
        (a.kind != ExplorerEntryKind::Directory)
            .cmp(&(b.kind != ExplorerEntryKind::Directory))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });

    Ok(ExplorerListingDto {
        root: scope.root_string(),
        path: dir.relative,
        entries,
    })
}

fn join_relative(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

pub(super) fn looks_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(BINARY_SNIFF_BYTES).any(|&byte| byte == 0)
}

/// The most of one line read at a time. A file with no newline in gigabytes
/// is read in pieces this long, each handed on as part of the same line, so
/// a line is never held whole and memory stays flat whatever the file.
pub(super) const LINE_PIECE_BYTES: usize = 64 * 1024;

/// The length of the longest prefix of `bytes` that does not end partway
/// through a UTF-8 character, so a piece cut mid-line decodes cleanly.
fn utf8_prefix_len(bytes: &[u8]) -> usize {
    let len = bytes.len();
    for back in 1..=len.min(4) {
        let Some(&byte) = bytes.get(len - back) else {
            break;
        };
        if byte & 0xC0 == 0x80 {
            continue;
        }
        let width = match byte {
            0x00..=0x7F => 1,
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            _ => 4,
        };
        return if back < width { len - back } else { len };
    }
    len
}

/// Reads the next piece of a line into `piece`: through the next newline, or
/// [`LINE_PIECE_BYTES`] of a longer line, cut on a character boundary.
/// Returns whether the piece ends its line; an empty `piece` is the end of
/// the file.
pub(super) fn read_line_piece(
    reader: &mut impl std::io::BufRead,
    piece: &mut Vec<u8>,
) -> std::io::Result<bool> {
    piece.clear();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(true);
        }
        let room = LINE_PIECE_BYTES - piece.len();
        let window = available
            .get(..available.len().min(room))
            .unwrap_or_default();
        if let Some(newline) = window.iter().position(|&byte| byte == b'\n') {
            piece.extend_from_slice(window.get(..=newline).unwrap_or_default());
            reader.consume(newline + 1);
            return Ok(true);
        }
        let full = window.len() == room;
        let take = if full {
            utf8_prefix_len(window).max(1)
        } else {
            window.len()
        };
        piece.extend_from_slice(window.get(..take).unwrap_or_default());
        reader.consume(take);
        if full {
            return Ok(false);
        }
    }
}

/// Reads up to `limit` bytes of a file, and says whether it had more.
pub(super) fn read_prefix(file: impl Read, limit: u64) -> std::io::Result<(Vec<u8>, bool)> {
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    let cut = bytes.len() as u64 > limit;
    bytes.truncate(limit as usize);
    Ok((bytes, cut))
}

/// Streams the lines of a file too large to load, numbering them from 1 and
/// handing each to `visit` until it returns false, and counts them all. Read
/// in one pass with constant memory: a line longer than [`LINE_PIECE_BYTES`]
/// arrives in pieces, each with the line's number. Invalid UTF-8 is
/// replaced, as the viewer replaces it. `path` is a file's name exactly, as
/// [`read_file`] gave it or a reference holds it.
pub(super) fn scan_lines(
    scope: &Scope,
    path: &str,
    visit: &mut dyn FnMut(u32, &str) -> bool,
) -> Result<u32> {
    let file = scope.resolve_exact(path)?;
    let read_error = |error: std::io::Error| AppError::FileRead {
        path: file.relative.clone(),
        reason: error.to_string(),
    };
    let handle = file.open_file().map_err(read_error)?;
    let metadata = handle.metadata().map_err(read_error)?;
    if !metadata.is_file() {
        return Err(AppError::InvalidInput(format!(
            "Not a file: {}",
            file.relative
        )));
    }
    let mut reader = std::io::BufReader::new(handle);
    let mut buffer = Vec::new();
    let mut total = 0u32;
    let mut visiting = true;
    let mut continuing = false;
    loop {
        let ends_line = read_line_piece(&mut reader, &mut buffer).map_err(read_error)?;
        if buffer.is_empty() {
            break;
        }
        if !continuing {
            total = total.saturating_add(1);
        }
        continuing = !ends_line;
        if visiting {
            let line = String::from_utf8_lossy(&buffer);
            visiting = visit(total, line.trim_end_matches(['\n', '\r']));
        }
    }
    Ok(total)
}

/// The file's text and its fingerprint. The path is the file's exact name, as
/// a listing gives it: the fingerprint is what a save of that same path
/// compares against, so both must mean the same file.
pub fn read_file(scope: &Scope, path: &str) -> Result<ExplorerFileDto> {
    let file = scope.resolve_exact(path)?;
    let read_error = |error: std::io::Error| AppError::FileRead {
        path: file.relative.clone(),
        reason: error.to_string(),
    };
    let mut handle = file.open_file().map_err(read_error)?;
    let metadata = handle.metadata().map_err(read_error)?;
    if !metadata.is_file() {
        return Err(AppError::InvalidInput(format!(
            "Not a file: {}",
            file.relative
        )));
    }
    let language = language_for(&file.relative);
    let limit = if metadata.len() > MAX_TEXT_BYTES {
        BINARY_SNIFF_BYTES as u64
    } else {
        MAX_TEXT_BYTES
    };
    let (bytes, cut) = read_prefix(&mut handle, limit).map_err(read_error)?;
    // A file can grow after it was measured. What was read is then the start
    // of a file that is now too large, not a version of it, and no
    // fingerprint may name it.
    let size_bytes = metadata.len().max(bytes.len() as u64 + u64::from(cut));
    let too_large = size_bytes > MAX_TEXT_BYTES;
    let binary = looks_binary(&bytes);
    let (text, fingerprint) = if too_large || binary {
        (None, None)
    } else {
        text_and_fingerprint(&bytes)
    };
    let line_count = text
        .as_deref()
        .map_or(0, |text| text.lines().count() as u32);

    Ok(ExplorerFileDto {
        root: scope.root_string(),
        path: file.relative,
        text,
        line_count,
        size_bytes,
        language,
        binary,
        too_large,
        fingerprint,
    })
}

/// Reads the raw bytes of a file inside `scope` (for binary previews such as
/// images, PDFs, and DOCX) using Explorer's root-containment/symlink checks
/// and available-memory admission guard.
pub fn read_file_bytes(scope: &Scope, path: &str) -> Result<Vec<u8>> {
    read_file_bytes_with_available_memory(scope, path, SysinfoMemoryProbe.available_memory_bytes())
}

fn read_file_bytes_with_available_memory(
    scope: &Scope,
    path: &str,
    available_memory_bytes: Option<u64>,
) -> Result<Vec<u8>> {
    let file = scope.resolve_exact(path)?;
    let read_error = |error: std::io::Error| AppError::FileRead {
        path: file.relative.clone(),
        reason: error.to_string(),
    };
    let mut handle = file.open_file().map_err(read_error)?;
    let metadata = handle.metadata().map_err(read_error)?;
    if !metadata.is_file() {
        return Err(AppError::InvalidInput(format!(
            "Not a file: {}",
            file.relative
        )));
    }
    let size = metadata.len();
    check_read_bytes_admission(size, available_memory_bytes).into_result(
        MemoryOperation::Preview,
        &file.canonical,
        size,
    )?;
    let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
    handle.read_to_end(&mut bytes).map_err(read_error)?;
    Ok(bytes)
}

/// The fingerprint of a file's bytes: the name of that version of the file,
/// which a save carries back to say what the editor started from.
pub(super) fn fingerprint_of(bytes: &[u8]) -> Fingerprint {
    Fingerprint::from_digest(Sha256::digest(bytes).into())
}

/// The text of a file that was read whole, and its fingerprint when it is
/// plain UTF-8 text, the only kind an edit can save back unchanged. Any
/// other file is shown with its invalid bytes replaced, as the viewer always
/// has, and has no fingerprint, so nothing offers to save it. The
/// byte-order mark is left off the text either way: the editor cannot show
/// it, and a save puts it back.
fn text_and_fingerprint(bytes: &[u8]) -> (Option<String>, Option<String>) {
    match DiskText::read(bytes) {
        Ok(disk) => (
            Some(disk.into_text()),
            Some(fingerprint_of(bytes).to_string()),
        ),
        Err(_) => {
            let (_, body) = split_bom(bytes);
            (Some(String::from_utf8_lossy(body).into_owned()), None)
        }
    }
}

/// A search over the scope's text files.
#[derive(Debug, Clone)]
pub struct SearchRequest<'a> {
    pub query: &'a str,
    pub regex: bool,
    pub path_prefix: Option<&'a str>,
    pub max_results: usize,
}

/// Lowercase queries match any case; one with a capital matches exactly, the
/// way editors' "smart case" behaves.
fn build_matcher(query: &str, regex: bool) -> Result<Regex> {
    if query.trim().is_empty() {
        return Err(AppError::InvalidInput("Search for something.".to_string()));
    }
    let pattern = if regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    RegexBuilder::new(&pattern)
        .case_insensitive(!query.chars().any(char::is_uppercase))
        .size_limit(1 << 20)
        .build()
        .map_err(|error| AppError::InvalidInput(format!("Invalid search pattern: {error}")))
}

/// The walk start for an optional sub-path, refused if it leaves the scope.
pub(super) fn walk_start(scope: &Scope, path_prefix: Option<&str>) -> Result<Option<ScopedPath>> {
    match path_prefix
        .map(str::trim)
        .filter(|prefix| !prefix.is_empty())
    {
        Some(prefix) => scope.resolve(prefix).map(Some),
        None => Ok(None),
    }
}

/// Every non-ignored regular file under `start` (or the whole scope), walked
/// from the root so the ignore rules of the folders above `start` apply too.
/// Stops when `visit` returns false.
pub(super) fn walk_files(
    scope: &Scope,
    start: Option<&ScopedPath>,
    mut visit: impl FnMut(&Path) -> bool,
) {
    let start: PathBuf = start.map_or_else(|| scope.root().to_path_buf(), |s| s.lexical.clone());
    let along = start.clone();
    let mut builder = walker(scope.root());
    builder.filter_entry(move |entry| {
        !is_git_dir(entry.path())
            && (entry.path().starts_with(&along) || along.starts_with(entry.path()))
    });
    // The parallel walker would be faster on large trees, but the bounds and
    // ordering are simpler to keep honest on one thread, and the time cap
    // already keeps a turn from waiting long.
    for entry in builder.build().filter_map(|entry| entry.ok()) {
        let is_file = entry.file_type().is_some_and(|kind| kind.is_file());
        if is_file && entry.path().starts_with(&start) && !visit(entry.path()) {
            return;
        }
    }
}

pub fn search(scope: &Scope, request: &SearchRequest<'_>) -> Result<ExplorerSearchResultDto> {
    search_with_bounds(scope, request, WalkBounds::default())
}

pub fn search_with_bounds(
    scope: &Scope,
    request: &SearchRequest<'_>,
    bounds: WalkBounds,
) -> Result<ExplorerSearchResultDto> {
    let (mut result, more) = search_counting(scope, request, bounds)?;
    result.truncated |= more > 0;
    Ok(result)
}

/// The first `max_results` matches, and how many more the walk found past
/// them. Each file is streamed line by line to its end, so a match deep in a
/// large file is found.
pub fn search_counting(
    scope: &Scope,
    request: &SearchRequest<'_>,
    bounds: WalkBounds,
) -> Result<(ExplorerSearchResultDto, usize)> {
    use std::io::BufRead;
    let matcher = build_matcher(request.query, request.regex)?;
    let start = walk_start(scope, request.path_prefix)?;
    let max_results = request.max_results.max(1);
    let deadline = Instant::now() + bounds.time_budget;
    let mut matches = Vec::new();
    let mut more = 0usize;
    let mut files_scanned = 0usize;
    let mut truncated = false;
    let mut buffer = Vec::new();

    walk_files(scope, start.as_ref(), |path| {
        if files_scanned >= bounds.max_files || Instant::now() >= deadline {
            truncated = true;
            return false;
        }
        files_scanned += 1;
        let Ok(file) = std::fs::File::open(path) else {
            return true;
        };
        let mut reader = std::io::BufReader::with_capacity(LINE_PIECE_BYTES, file);
        match reader.fill_buf() {
            Ok(head) if !looks_binary(head) => {}
            _ => return true,
        }
        let Some(relative) = scope.relative_of(path) else {
            return true;
        };
        let mut number = 0u32;
        // Characters of the current line in its earlier pieces, so a match in
        // a later piece of a very long line has its true column.
        let mut column_base = 0usize;
        let mut continuing = false;
        loop {
            match read_line_piece(&mut reader, &mut buffer) {
                Ok(_) if buffer.is_empty() => break,
                Err(_) => break,
                Ok(ends_line) => {
                    if !continuing {
                        number = number.saturating_add(1);
                        column_base = 0;
                    }
                    continuing = !ends_line;
                }
            }
            let text = String::from_utf8_lossy(&buffer);
            let line = text.trim_end_matches(['\n', '\r']);
            if let Some(found) = matcher.find(line) {
                if matches.len() < max_results {
                    let column = column_base
                        + line
                            .get(..found.start())
                            .map_or(0, |head| head.chars().count());
                    matches.push(ExplorerSearchMatchDto {
                        path: relative.clone(),
                        line: number,
                        column: u32::try_from(column + 1).unwrap_or(u32::MAX),
                        preview: preview(line, found.start()),
                    });
                } else {
                    more += 1;
                }
            }
            if continuing {
                column_base += line.chars().count();
            }
            if number.is_multiple_of(4096) && Instant::now() >= deadline {
                truncated = true;
                return false;
            }
        }
        true
    });

    Ok((
        ExplorerSearchResultDto {
            matches,
            truncated,
            files_scanned: files_scanned as u32,
        },
        more,
    ))
}

/// The matched line, trimmed, and cut to a window around the match when long.
fn preview(line: &str, match_start: usize) -> String {
    let leading = line.len() - line.trim_start().len();
    let trimmed = line.trim();
    let start_chars = line
        .get(leading..match_start.max(leading))
        .map_or(0, |head| head.chars().count());
    let total = trimmed.chars().count();
    if total <= PREVIEW_CHARS {
        return trimmed.to_string();
    }
    let from = start_chars.saturating_sub(40).min(total - PREVIEW_CHARS);
    let window: String = trimmed.chars().skip(from).take(PREVIEW_CHARS).collect();
    let head = if from > 0 { "…" } else { "" };
    let tail = if from + PREVIEW_CHARS < total {
        "…"
    } else {
        ""
    };
    format!("{head}{window}{tail}")
}

/// Paths found by name, how many more matched past them, and whether the
/// walk stopped before covering the folder.
#[derive(Debug, Clone, Default)]
pub struct FoundFiles {
    pub paths: Vec<String>,
    pub more: usize,
    pub truncated: bool,
}

/// Files whose name or relative path matches `pattern`: a glob when it holds
/// `*` or `?`, otherwise a case-insensitive substring.
pub fn find_files(scope: &Scope, pattern: &str, max_results: usize) -> Result<FoundFiles> {
    find_files_with_bounds(scope, pattern, max_results, WalkBounds::default())
}

pub fn find_files_with_bounds(
    scope: &Scope,
    pattern: &str,
    max_results: usize,
    bounds: WalkBounds,
) -> Result<FoundFiles> {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return Err(AppError::InvalidInput(
            "Give a name or pattern to find.".to_string(),
        ));
    }
    let matches_path = name_matcher(pattern)?;
    let deadline = Instant::now() + bounds.time_budget;
    let mut found = FoundFiles::default();
    let mut visited = 0usize;

    walk_files(scope, None, |path| {
        visited += 1;
        if visited > bounds.max_files || Instant::now() >= deadline {
            found.truncated = true;
            return false;
        }
        let Some(relative) = scope.relative_of(path) else {
            return true;
        };
        if matches_path(&relative) {
            if found.paths.len() < max_results.max(1) {
                found.paths.push(relative);
            } else {
                found.more += 1;
            }
        }
        true
    });
    Ok(found)
}

/// The files a path written in an answer most likely means.
///
/// A model that has read `contracts/effect_api.hpp` often cites it as
/// `effect_api.hpp:12`, or with the folder's absolute path. The path itself
/// wins when it is a file in the folder. Otherwise return only paths ending
/// with every cited segment. If none do, allow omitted intermediate folders,
/// but still require every named folder in order and the exact filename.
/// Matching ignores case; equally strong matches are shortest first. A bare
/// filename can match anywhere, but a directory-qualified reference never
/// falls back to unrelated files that merely share its filename.
pub fn locate_file(scope: &Scope, path: &str) -> Result<Vec<String>> {
    locate_file_with_bounds(scope, path, WalkBounds::default())
}

pub(super) fn locate_file_with_bounds(
    scope: &Scope,
    path: &str,
    bounds: WalkBounds,
) -> Result<Vec<String>> {
    let root = format!(
        "{}/",
        scope.root_string().replace('\\', "/").trim_end_matches('/')
    );
    let normalized = path.trim().replace('\\', "/");
    let wanted = normalized
        .strip_prefix(root.as_str())
        .unwrap_or(&normalized);
    let wanted = wanted
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/");
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    reject_parent_components(Path::new(&wanted))
        .map_err(|reason| AppError::PermissionDenied(format!("A path {reason}: {path}")))?;
    if let Ok(found) = scope.resolve(&wanted) {
        if found.canonical.is_file() {
            return Ok(vec![found.relative]);
        }
    }

    let wanted = wanted.to_lowercase();
    let suffix = format!("/{wanted}");
    let deadline = Instant::now() + bounds.time_budget;
    let mut visited = 0usize;
    let mut truncated = false;
    let (mut by_path, mut by_abbreviation) = (Vec::new(), Vec::new());
    walk_files(scope, None, |file| {
        visited += 1;
        if visited > bounds.max_files || Instant::now() >= deadline {
            truncated = true;
            return false;
        }
        let Some(relative) = scope.relative_of(file) else {
            return true;
        };
        let lower = relative.to_lowercase();
        if lower == wanted || lower.ends_with(&suffix) {
            by_path.push(relative);
        } else {
            // `src/crash/mod.rs` can mean `src/infrastructure/crash/mod.rs`.
            // Consume components from the filename back so named folders
            // cannot match substrings, appear out of order, or be discarded.
            let mut components = lower.rsplit('/');
            let mut cited = wanted.rsplit('/');
            if components.next() == cited.next()
                && cited.all(|part| components.by_ref().any(|component| component == part))
            {
                by_abbreviation.push(relative);
            }
        }
        true
    });
    // The viewer automatically opens a sole match. An incomplete walk cannot
    // establish uniqueness or rule out a stronger match later in the tree.
    if truncated {
        return Err(AppError::InvalidInput(
            "File lookup reached this folder's search limit. Use a more complete path.".to_string(),
        ));
    }
    let mut matches = if by_path.is_empty() {
        by_abbreviation
    } else {
        by_path
    };
    matches.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
    Ok(matches)
}

type PathMatcher = Box<dyn Fn(&str) -> bool>;

fn name_matcher(pattern: &str) -> Result<PathMatcher> {
    if !pattern.contains(['*', '?']) {
        let needle = pattern.to_lowercase();
        return Ok(Box::new(move |relative: &str| {
            relative.to_lowercase().contains(&needle)
        }));
    }
    let glob = glob_regex(pattern)?;
    // A pattern without a `/` names a file wherever it sits (`*.rs`); one with
    // a `/` is matched against the whole relative path (`src/**/*.rs`).
    let by_name = !pattern.contains('/');
    Ok(Box::new(move |relative: &str| {
        let subject = if by_name {
            relative.rsplit('/').next().unwrap_or(relative)
        } else {
            relative
        };
        glob.is_match(subject)
    }))
}

fn glob_regex(pattern: &str) -> Result<Regex> {
    let mut out = String::from("(?i)^");
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' if chars.peek() == Some(&'*') => {
                chars.next();
                if chars.peek() == Some(&'/') {
                    chars.next();
                    out.push_str("(?:.*/)?");
                } else {
                    out.push_str(".*");
                }
            }
            '*' => out.push_str("[^/]*"),
            '?' => out.push_str("[^/]"),
            other => out.push_str(&regex::escape(&other.to_string())),
        }
    }
    out.push('$');
    Regex::new(&out).map_err(|error| AppError::InvalidInput(format!("Invalid pattern: {error}")))
}

#[cfg(test)]
mod read_bytes_tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn read_file_bytes_reads_binary_inside_scope_and_rejects_escapes() {
        let dir = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let png_bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        std::fs::write(dir.path().join("diagram.png"), &png_bytes).unwrap();
        std::fs::create_dir(dir.path().join("subdir")).unwrap();
        let secret = outside.path().join("secret.bin");
        std::fs::write(&secret, b"top-secret").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&secret, dir.path().join("escape.bin")).unwrap();

        let scope = Scope::open(dir.path().to_str().unwrap()).unwrap();
        assert_eq!(read_file_bytes(&scope, "diagram.png").unwrap(), png_bytes);
        assert!(read_file_bytes(&scope, "../secret.bin").is_err());
        assert!(read_file_bytes(&scope, "subdir").is_err());
        #[cfg(unix)]
        assert!(
            read_file_bytes(&scope, "escape.bin").is_err(),
            "symlink escaping explorer root must be refused"
        );
    }

    #[test]
    fn read_file_bytes_enforces_memory_admission_guard() {
        let dir = TempDir::new().unwrap();
        let payload = vec![0u8; 4096];
        std::fs::write(dir.path().join("big.bin"), &payload).unwrap();
        let scope = Scope::open(dir.path().to_str().unwrap()).unwrap();

        let err = read_file_bytes_with_available_memory(&scope, "big.bin", Some(1024)).unwrap_err();
        assert!(matches!(err, AppError::InsufficientMemory { .. }), "{err}");
    }

    #[test]
    fn scan_lines_uses_open_file_and_rejects_directories_and_escaping_symlinks() {
        let dir = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        std::fs::write(dir.path().join("lines.txt"), "one\ntwo\n").unwrap();
        std::fs::create_dir(dir.path().join("subdir")).unwrap();
        let secret = outside.path().join("secret.txt");
        std::fs::write(&secret, "classified\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&secret, dir.path().join("escape.txt")).unwrap();

        let scope = Scope::open(dir.path().to_str().unwrap()).unwrap();
        let mut seen = Vec::new();
        let count = scan_lines(&scope, "lines.txt", &mut |n, line| {
            seen.push((n, line.to_owned()));
            true
        })
        .unwrap();
        assert_eq!(count, 2);
        assert_eq!(seen, vec![(1, "one".to_owned()), (2, "two".to_owned())]);

        let dir_err = scan_lines(&scope, "subdir", &mut |_, _| true).unwrap_err();
        assert!(matches!(dir_err, AppError::InvalidInput(_)), "{dir_err}");

        #[cfg(unix)]
        assert!(
            scan_lines(&scope, "escape.txt", &mut |_, _| true).is_err(),
            "escaping symlink must be rejected by scan_lines"
        );
    }
}
