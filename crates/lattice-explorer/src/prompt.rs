//! What an Explorer turn tells the model about the folder.
//!
//! One block: the folder's name and top level, the open file with the
//! selected lines (or its first lines when nothing is selected), the passages
//! the folder index found for the question, and the rule for pointing at
//! lines. The open file and the passages ride along on every turn so that a
//! model without tool calling can still answer about the folder.

use super::file_refs::{rewrite_old_references, FileNames};
use super::fs;
use super::index::search::{FolderHit, FolderSearch};
use super::index::tool as folder_index_tool;
use super::repository;
use super::tools::{self, number_line, number_width};
use async_trait::async_trait;
use lattice_core::application::contracts::explorer::ExplorerFocusDto;
use lattice_core::application::contracts::tools::explorer::{
    activity_label, is_explorer_tool, TOOL_SEARCH_FOLDER,
};
use lattice_core::application::contracts::tools::{FunctionCall, FunctionResult};
use lattice_core::application::ports::turn_source::{TurnSourcePolicy, TurnSourcePort};
use lattice_core::application::ports::ToolDefinition;
use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::application::services::model_contract::reply::{Markers, Place};
use lattice_core::application::services::tool_handles::{FolderFile, SourceResult};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::fs::scope::Scope;
use lattice_core::shared::persistence::Database;
use std::sync::Arc;
use tracing::warn;

/// Top-level entries named in the block before the rest are counted instead.
const TOP_LEVEL_ENTRIES: usize = 40;

/// The template an Explorer turn's context travels in. Unlike the
/// document-answer template it does not ask for a citation on every
/// statement: explaining the folder draws on what no passage holds.
pub(crate) const FOLDER_TEMPLATE: &str = "Answer the user's question about the folder open beside this chat: \
     what its code does, how it fits together, and the ideas behind it. Explain from the folder and \
     from what you know; teaching how the code works, or a concept it uses, needs no source and no \
     citation. Point at the folder's code by a file's bracketed name and lines, as the folder's rules below describe. \
     Bracketed labels like [s1] belong only to the labelled library or web passages in this message: put \
     one after a claim such a passage supports, and never on these instructions or on your own \
     explanation; the folder's files have names like [f2], given where a file is shown.\n\nContext:\n{context}\n\nQuestion: {question}\n\nAnswer:";

/// How a turn treats the folder. The question is about the folder on
/// screen, so the library is searched only when the user turns it on, and
/// the web only when they ask; a walk through its files reads a few per
/// round, so it gets more rounds; and only cited sentences are claims about
/// sources, since explaining the code draws on what no passage holds.
pub(crate) const FOLDER_POLICY: TurnSourcePolicy = TurnSourcePolicy {
    routes_to_library: false,
    offers_library_tools: false,
    offers_outside_tools: true,
    infers_intent: false,
    verifies_cited_only: true,
    drops_session_talk: false,
    tool_rounds: 10,
    evidence_template: Some(FOLDER_TEMPLATE),
};

/// What the folder index found for the question before generation.
#[derive(Debug, Clone, Default)]
pub struct FolderPassages {
    pub hits: Vec<FolderHit>,
    /// Set while the index is still being built: how far along it is.
    pub progress: Option<String>,
}

/// The folder an Explorer conversation is bound to, opened for one turn, and
/// what the user had in view when they sent.
#[derive(Clone)]
pub struct ExplorerTurn {
    pub scope: Scope,
    focus: Option<ExplorerFocusDto>,
    /// The open folder's index, when it has anything in it.
    index: Option<Arc<FolderSearch>>,
    names: Arc<TurnNames>,
}

impl std::fmt::Debug for ExplorerTurn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExplorerTurn")
            .field("scope", &self.scope)
            .field("focus", &self.focus)
            .field("index", &self.index.is_some())
            .finish()
    }
}

impl ExplorerTurn {
    /// `None` for an ordinary chat. A folder that has gone missing since it was
    /// chosen also gives `None`: the turn then runs as a plain chat rather than
    /// failing, and the viewer is where the user finds out. A conversation whose
    /// folder cannot be read from the database is an error.
    /// `folders` is the app's folder index; the turn searches the folder's
    /// index when it is the open one.
    pub async fn resolve(
        database: &Database,
        folders: Option<&super::index::manager::FolderIndexManager>,
        conversation_id: &str,
        focus: Option<&ExplorerFocusDto>,
        names: Arc<TurnNames>,
    ) -> Result<Option<Self>> {
        let Some(root) = repository::conversation_root(database, conversation_id).await? else {
            return Ok(None);
        };
        match Scope::open(&root) {
            Ok(scope) => {
                let index = match folders {
                    Some(folders) => folders.search_for(scope.root()).await,
                    None => None,
                };
                Ok(Some(Self {
                    scope,
                    focus: focus.cloned(),
                    index,
                    names,
                }))
            }
            Err(error) => {
                warn!(%error, root, "Explorer folder is unavailable; the turn runs without it");
                Ok(None)
            }
        }
    }

    /// A turn with an explicit index, for callers that already hold one.
    pub fn with_index(
        scope: Scope,
        focus: Option<ExplorerFocusDto>,
        index: Option<Arc<FolderSearch>>,
        names: Arc<TurnNames>,
    ) -> Self {
        Self {
            scope,
            focus,
            index,
            names,
        }
    }

    fn file_names(&self) -> FileNames {
        FileNames::new(Arc::clone(&self.names))
    }

    /// Whether `search_folder` is offered: the folder's index has passages.
    pub fn has_folder_index(&self) -> bool {
        self.index.is_some()
    }

    /// What the folder index finds for `question`, before generation: as
    /// many passages as `room_chars` can show. Empty when there is no index
    /// or the search fails; the turn goes on without.
    pub async fn first_step_passages(&self, question: &str, room_chars: usize) -> FolderPassages {
        let Some(index) = &self.index else {
            return FolderPassages::default();
        };
        let depth = folder_index_tool::hits_for(room_chars);
        match index.search(question, None, depth).await {
            Ok(hits) => FolderPassages {
                progress: (!hits.is_empty())
                    .then(|| folder_index_tool::progress_note(index))
                    .flatten(),
                hits,
            },
            Err(error) => {
                warn!(%error, "Folder index search failed; the turn runs without passages");
                FolderPassages::default()
            }
        }
    }

    /// The prompt block, at most about `max_chars` long, with the passages
    /// the folder index finds for `question` (`None` on a closed-book turn,
    /// which searches nothing). Reads the disk, so the rendering runs on the
    /// blocking pool. Fails when the block cannot be written or its names
    /// cannot be kept.
    pub async fn context_block(
        &self,
        max_chars: usize,
        tools_offered: bool,
        question: Option<&str>,
    ) -> Result<String> {
        let passages = match question {
            // Passages take at most half the block (see `render_context`).
            Some(question) => self.first_step_passages(question, max_chars / 2).await,
            None => FolderPassages::default(),
        };
        let scope = self.scope.clone();
        let focus = self.focus.clone();
        let folder_search = self.has_folder_index();
        let names = self.file_names();
        let block = tokio::task::spawn_blocking({
            let names = names.clone();
            move || {
                render_context(
                    &scope,
                    &names,
                    focus.as_ref(),
                    max_chars,
                    tools_offered,
                    folder_search,
                    &passages,
                )
            }
        })
        .await
        .map_err(|error| {
            AppError::InternalError(format!("The folder block could not be written: {error}"))
        })??;
        names.keep().await?;
        Ok(block)
    }

    /// Runs one folder tool call: `search_folder` against the index, the
    /// others against the disk.
    pub async fn execute_tool(
        &self,
        call: FunctionCall,
        max_chars: usize,
    ) -> lattice_core::shared::Result<FunctionResult> {
        let names = self.file_names();
        let result = if call.name != TOOL_SEARCH_FOLDER {
            tools::execute(&self.scope, &names, call, max_chars).await
        } else if let Some(index) = &self.index {
            Ok(
                match folder_index_tool::run(index, &names, &call.arguments, max_chars).await {
                    Ok(text) => {
                        FunctionResult::success(SourceResult::text(text, None).into_data()?)
                    }
                    Err(error) => FunctionResult::error("explorer_error", tools::describe(&error)),
                },
            )
        } else {
            Ok(FunctionResult::error(
                "explorer_error",
                "The folder has no index to search. Use search_files instead.",
            ))
        };
        names.keep().await?;
        result
    }
}

#[async_trait]
impl TurnSourcePort for ExplorerTurn {
    fn policy(&self) -> TurnSourcePolicy {
        FOLDER_POLICY
    }

    fn owns_tool(&self, tool: &str) -> bool {
        is_explorer_tool(tool)
    }

    fn reads_only(&self, tool: &str) -> bool {
        is_explorer_tool(tool)
    }

    fn activity_label(&self, tool: &str, arguments: &serde_json::Value) -> String {
        activity_label(tool, arguments)
    }

    fn add_tools(&self, turn_tools: &mut Vec<ToolDefinition>) {
        tools::add_to_turn(turn_tools, ExplorerTurn::has_folder_index(self));
    }

    async fn context_block(
        &self,
        max_chars: usize,
        tools_offered: bool,
        question: Option<&str>,
    ) -> Result<String> {
        ExplorerTurn::context_block(self, max_chars, tools_offered, question).await
    }

    fn reply_markers(&self, markers: Markers) -> Markers {
        markers.of_lines::<FolderFile>(Place::Inline)
    }

    fn old_references(&self, reply: String) -> lattice_core::shared::Result<String> {
        rewrite_old_references(&reply, &self.file_names())
    }

    fn read_freshness(&self, tool: &str, arguments: &serde_json::Value) -> Option<String> {
        let rel = match tool {
            "read_file" => arguments.get("path").and_then(serde_json::Value::as_str)?,
            "list_directory" => arguments
                .get("path")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(""),
            _ => return None,
        };
        let Ok(scoped) = self.scope.resolve(rel) else {
            return Some("missing".to_owned());
        };
        let Ok(meta) = std::fs::metadata(&scoped.canonical) else {
            return Some("missing".to_owned());
        };
        let (secs, nanos) = meta
            .modified()
            .ok()
            .and_then(|mtime| mtime.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or((0, 0), |duration| {
                (duration.as_secs(), duration.subsec_nanos())
            });
        Some(format!("{}:{secs}:{nanos}", meta.len()))
    }

    async fn execute_tool(
        &self,
        call: FunctionCall,
        max_chars: usize,
    ) -> lattice_core::shared::Result<FunctionResult> {
        ExplorerTurn::execute_tool(self, call, max_chars).await
    }
}

fn rules(tools_offered: bool, folder_search: bool) -> String {
    let reading = if tools_offered && folder_search {
        "Read more of the folder with list_directory, read_file, search_files and find_files rather than guessing at what a file says. search_folder finds code by meaning when you do not know the exact words."
    } else if tools_offered {
        "Read more of the folder with list_directory, read_file, search_files and find_files rather than guessing at what a file says."
    } else {
        "You cannot open other files this turn. Answer from what is shown here, and say so when the answer needs a file you have not seen."
    };
    format!(
        "How to answer about the folder:\n\
         - {reading}\n\
         - Point at lines of a file with its bracketed name and the lines, like [f2:10-24], or [f2:12] for one line, or [f2] for the file as a whole. The user sees each one as a link that opens the file there. Only point at lines you have actually seen.\n\
         - The folder is what the user is looking at. Their library and the web are outside knowledge: cite those with their own bracketed labels like [s1] only when labelled passages from them appear in this message; the folder's files have names like [f2], given where a file is shown."
    )
}

/// The passages section, at most `budget` characters; empty without hits.
fn render_passages(
    passages: &FolderPassages,
    budget: usize,
    names: &FileNames,
) -> lattice_core::shared::Result<String> {
    let Some(first) = passages.hits.first() else {
        return Ok(String::new());
    };
    let heading = "Passages from the folder that may bear on the question, found by its search index. Each is headed by its file's bracketed name with the passage's lines; point at one the same way if you use it.\n";
    let note = passages
        .progress
        .as_deref()
        .map(|note| format!("{note}\n"))
        .unwrap_or_default();
    let room = budget.saturating_sub(heading.len() + note.len());
    let body = folder_index_tool::render_passages(&passages.hits, room, names)?;
    let opening = names.name_lines(&first.path, first.start_line, first.end_line)?;
    if !body.starts_with(&opening) {
        return Ok(String::new());
    }
    Ok(format!("{heading}{body}{note}"))
}

/// The block for one turn. A focus that does not resolve inside the scope (a
/// stale path, a file deleted since) is dropped without a word: the user did
/// nothing wrong, and the rest of the block still holds.
///
/// Passages from the folder index take at most half of `max_chars`; the open
/// file and selection keep the rest.
pub fn render_context(
    scope: &Scope,
    names: &FileNames,
    focus: Option<&ExplorerFocusDto>,
    max_chars: usize,
    tools_offered: bool,
    folder_search: bool,
    passages: &FolderPassages,
) -> lattice_core::shared::Result<String> {
    let rules = rules(tools_offered, folder_search);
    let passages = render_passages(passages, max_chars / 2, names)?;
    let mut out = format!(
        "Folder open beside this chat: {}. The user is looking at it in Explorer; every path here is relative to its root.\n",
        scope.name()
    );

    if let Ok(listing) = fs::list_dir(scope, "") {
        let visible: Vec<String> = listing
            .entries
            .iter()
            .filter(|entry| !entry.ignored)
            .map(|entry| match entry.size {
                None => format!("{}/", entry.name),
                Some(_) => entry.name.clone(),
            })
            .collect();
        if visible.is_empty() {
            out.push_str("Top level: (empty)\n");
        } else {
            let named: Vec<&str> = visible
                .iter()
                .take(TOP_LEVEL_ENTRIES)
                .map(String::as_str)
                .collect();
            out.push_str(&format!("Top level: {}", named.join(", ")));
            if visible.len() > named.len() {
                out.push_str(&format!(", and {} more", visible.len() - named.len()));
            }
            out.push('\n');
        }
    }

    if let Some(open) = focus.and_then(|focus| focus.open_path.as_deref()) {
        if let Ok(file) = fs::read_file(scope, open) {
            let name = names.name(&file.path)?;
            match file.text.as_deref() {
                None => out.push_str(&format!(
                    "Open file: {name} {} ({}; not shown).\n",
                    file.path,
                    if file.binary { "binary" } else { "too large" }
                )),
                Some(text) => {
                    let total = file.line_count;
                    // A selection is taken as sent, clipped to the file; one
                    // that cannot be read as a range falls back to the top.
                    let selection = focus
                        .and_then(|focus| focus.selection)
                        .filter(|range| {
                            range.start_line >= 1
                                && range.start_line <= range.end_line
                                && range.start_line <= total
                        })
                        .map(|range| (range.start_line, range.end_line.min(total)));
                    let (start, end, heading) = match selection {
                        Some((start, end)) => (
                            start,
                            end,
                            format!(
                                "Open file: {name} {} ({total} lines). The user selected lines {start}–{end}:",
                                file.path
                            ),
                        ),
                        None => (
                            1,
                            total,
                            format!("Open file: {name} {} ({total} lines):", file.path),
                        ),
                    };
                    out.push_str(&heading);
                    out.push('\n');
                    let fence = file.language.as_deref().unwrap_or("");
                    out.push_str(&format!("```{fence}\n"));
                    // Whatever the header, listing, passages and rules leave
                    // is the file's; a cut is said, never silent.
                    let budget = max_chars.saturating_sub(rules.len() + passages.len() + 120);
                    let mut last = start.saturating_sub(1);
                    if total > 0 {
                        let width = number_width(end);
                        let numbered = text
                            .lines()
                            .enumerate()
                            .skip(start as usize - 1)
                            .take((end - start + 1) as usize)
                            .map(|(index, line)| number_line(index as u32 + 1, line, width));
                        for line in numbered {
                            if out.len() + line.len() + 1 > budget {
                                break;
                            }
                            out.push_str(&line);
                            out.push('\n');
                            last += 1;
                        }
                    }
                    out.push_str("```\n");
                    if last < end {
                        out.push_str(&format!(
                            "[Lines {}–{end} not shown for length.{}]\n",
                            last + 1,
                            if tools_offered {
                                format!(" read_file reads on from line {}.", last + 1)
                            } else {
                                String::new()
                            }
                        ));
                    }
                }
            }
        }
    }

    let room = max_chars.saturating_sub(out.len() + passages.len() + rules.len() + 2);
    let named = render_named(names, room);
    if !named.is_empty() {
        out.push('\n');
        out.push_str(&named);
    }
    if !passages.is_empty() {
        out.push('\n');
        out.push_str(&passages);
    }
    out.push('\n');
    out.push_str(&rules);
    Ok(out)
}

/// The files this conversation has named, newest first, within `room` characters;
/// a closing line counts the ones left out. Empty when nothing is named or nothing fits.
fn render_named(names: &FileNames, room: usize) -> String {
    let held = names.held();
    if held.is_empty() {
        return String::new();
    }
    let heading = "Files named so far in this conversation:\n";
    let lines: Vec<String> = held
        .iter()
        .map(|(name, path)| format!("{name} {path}\n"))
        .collect();
    let closing = |left: usize| format!("[{left} more not shown.]\n");
    let all = heading.len() + lines.iter().map(String::len).sum::<usize>();
    let reserve = if all <= room {
        0
    } else {
        closing(lines.len()).len()
    };
    let mut out = String::from(heading);
    let mut shown = 0usize;
    for line in &lines {
        if out.len() + line.len() + reserve > room {
            break;
        }
        out.push_str(line);
        shown += 1;
    }
    if shown == 0 {
        return String::new();
    }
    if shown < lines.len() {
        out.push_str(&closing(lines.len() - shown));
    }
    out
}
