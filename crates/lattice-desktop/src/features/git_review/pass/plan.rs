//! What a review with AI reads, and in how many calls (design §10.9).
//!
//! Pure choices over plain values, so they are tested without a model: whether
//! a change fits one chat turn or needs the background pass, which files a pass
//! covers, how a file's diff is cut into pieces a call can hold, and how pieces
//! of small files are grouped into one call.

use crate::features::git_review::prompt::REVIEW_POLICY;
use lattice_core::application::contracts::git_review::{ChangeKindDto, FileChangeDto};

/// The most files a change may have and still be reviewed in one chat turn.
///
/// A turn has `REVIEW_POLICY.tool_rounds` rounds of tool calls, and reading a
/// file's diff takes at least one; drafting the comments takes the rest. Half
/// the rounds for reading leaves the other half for drafting, and for the
/// follow-up reads a long diff needs (a result is cut to the turn's room and
/// says how to read on).
pub const ONE_TURN_MAX_FILES: usize = REVIEW_POLICY.tool_rounds / 2;

/// The most changed lines (added plus removed) a change may have and still be
/// reviewed in one chat turn: the other way a change outgrows a turn, a few
/// files that are each big. Each diff the model reads stays in the turn's
/// window beside the conversation, and a diff cut at the turn's room costs
/// another round to read on; at about 60 characters a line this is roughly
/// 12,000 tokens of diff.
pub const ONE_TURN_MAX_CHANGED_LINES: u32 = 800;

/// What a file whose stats are not computed yet counts for: a page of changes.
pub const UNKNOWN_CHANGED_LINES: u32 = 100;

/// The most files one pass reads. A pass is a model call or two for each, so
/// this is a few hundred calls; past it, the filter is the way to say which
/// files matter most, and the pass says how many it left out.
pub const PASS_MAX_FILES: usize = 200;

/// The most model calls one pass makes, the checks of its drafts included.
/// Each file or group of files takes one call to read and, with the check on,
/// one to check what that read drafted, so [`PASS_MAX_FILES`] files stay within
/// it with room for the calls a long file's extra pieces take.
pub const PASS_MAX_CALLS: u32 = 400;

/// The characters of diff one call is given to read, at most. Reading a few
/// thousand lines at once is where a model starts to skim; a call this size is
/// about 6,000 tokens of changes.
pub const UNIT_TARGET_CHARS: usize = 24_000;

/// The least a call is given, however small the model's window is.
pub const UNIT_MIN_CHARS: usize = 2_000;

/// The most pieces of files one call reads.
pub const UNIT_MAX_PIECES: usize = 8;

/// The most drafts one check call is asked about, so a check stays as small as
/// a call to read changes whatever a model drafted.
pub const VERIFY_MAX_DRAFTS: usize = 8;

/// How many changed lines a file has, as far as its stats say.
pub fn changed_lines(file: &FileChangeDto) -> u32 {
    match (file.added, file.removed) {
        (Some(added), Some(removed)) => added.saturating_add(removed),
        _ => UNKNOWN_CHANGED_LINES,
    }
}

/// Whether the files fit one chat turn.
pub fn fits_one_turn(files: &[FileChangeDto]) -> bool {
    files.len() <= ONE_TURN_MAX_FILES
        && files.iter().fold(0u32, |total, file| {
            total.saturating_add(changed_lines(file))
        }) <= ONE_TURN_MAX_CHANGED_LINES
}

/// Which of the files a pass reads, and how many it leaves out.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Coverage {
    /// The files to read, in tree order.
    pub paths: Vec<String>,
    /// Files that are not text a person wrote: binary, generated, submodules.
    pub not_text: u32,
    /// Files past [`PASS_MAX_FILES`].
    pub past_the_cap: u32,
}

impl Coverage {
    /// Files the filter showed that the pass does not read.
    pub fn left_out(&self) -> u32 {
        self.not_text.saturating_add(self.past_the_cap)
    }
}

/// The files of `files` a pass reads. A pass reads what a person wrote: a
/// binary file has no lines to comment on, a submodule is not entered, and a
/// generated file's diff is the generator's output, not a change to judge.
pub fn coverage(files: &[FileChangeDto]) -> Coverage {
    let mut covered = Coverage::default();
    for file in files {
        if file.binary || file.generated.is_some() || file.status == ChangeKindDto::Submodule {
            covered.not_text = covered.not_text.saturating_add(1);
        } else if covered.paths.len() >= PASS_MAX_FILES {
            covered.past_the_cap = covered.past_the_cap.saturating_add(1);
        } else {
            covered.paths.push(file.path.clone());
        }
    }
    covered
}

/// The characters of diff a call is given for a model whose window is
/// `window_tokens`, at `chars_per_token`: half the window, which leaves the
/// rest for the instructions and the answer, and never more than
/// [`UNIT_TARGET_CHARS`] or less than [`UNIT_MIN_CHARS`].
pub fn unit_chars(window_tokens: usize, chars_per_token: f64) -> usize {
    let half = lattice_core::application::ports::llm_port::chars_within_tokens(
        window_tokens / 2,
        chars_per_token,
    );
    half.clamp(UNIT_MIN_CHARS, UNIT_TARGET_CHARS)
}

/// The characters reserved for system instructions (base prompt plus any custom
/// review rubric) in one AI pass call, derived from the model's context window
/// (`window_tokens` at `chars_per_token`).
///
/// A pass call reserves [`unit_chars`] for the diff payload and one quarter of
/// the window for the model's JSON reply; the remainder is available for system
/// instructions. Small-context models therefore shrink or omit large rubrics so
/// the call never overflows, while large-context models carry large rubrics
/// without any arbitrary fixed ceiling.
pub fn system_budget_chars(window_tokens: usize, chars_per_token: f64) -> usize {
    let total = lattice_core::application::ports::llm_port::chars_within_tokens(
        window_tokens,
        chars_per_token,
    );
    let diff = unit_chars(window_tokens, chars_per_token);
    let reply_reserve = total / 4;
    total.saturating_sub(diff).saturating_sub(reply_reserve)
}

/// Some of a file's diff: whole blocks of changes, as many as fit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub text: String,
    /// Lines of a block too large for a call that were left off its end.
    pub clipped_lines: usize,
}

/// A file's blocks of changes in as few pieces as hold them within `budget`
/// characters each. A block is never split between pieces; one larger than
/// `budget` is clipped at a line and says how many lines it lost (a line cut
/// short counts as lost).
pub fn chunks(blocks: &[String], budget: usize) -> Vec<Chunk> {
    let mut out: Vec<Chunk> = Vec::new();
    let mut open = String::new();
    for block in blocks {
        let (block, clipped_lines) = clip(block, budget);
        let joined = if open.is_empty() {
            block.len()
        } else {
            open.len().saturating_add(1).saturating_add(block.len())
        };
        if !open.is_empty() && joined > budget {
            out.push(Chunk {
                text: std::mem::take(&mut open),
                clipped_lines: 0,
            });
        }
        if clipped_lines > 0 {
            // A clipped block fills a piece by itself, and says what it lost.
            if !open.is_empty() {
                out.push(Chunk {
                    text: std::mem::take(&mut open),
                    clipped_lines: 0,
                });
            }
            out.push(Chunk {
                text: block,
                clipped_lines,
            });
            continue;
        }
        if !open.is_empty() {
            open.push('\n');
        }
        open.push_str(&block);
    }
    if !open.is_empty() {
        out.push(Chunk {
            text: open,
            clipped_lines: 0,
        });
    }
    out
}

/// `block` cut to `budget` characters at a line, and how many lines that cut.
fn clip(block: &str, budget: usize) -> (String, usize) {
    if block.len() <= budget {
        return (block.to_owned(), 0);
    }
    let mut kept = String::new();
    let mut lines = block.lines();
    let mut left = 0usize;
    for line in lines.by_ref() {
        let next = kept.len() + usize::from(!kept.is_empty()) + line.len();
        if next > budget {
            left += 1;
            break;
        }
        if !kept.is_empty() {
            kept.push('\n');
        }
        kept.push_str(line);
    }
    left += lines.count();
    if kept.is_empty() {
        // The first line is longer than the whole budget: its start is what
        // there is room for, and it counts as lost, being cut short.
        let line = block.lines().next().unwrap_or_default();
        let end = line
            .char_indices()
            .map(|(at, _)| at)
            .take_while(|at| *at <= budget)
            .last()
            .unwrap_or(0);
        kept.push_str(line.get(..end).unwrap_or_default());
    }
    (kept, left)
}

/// How the drafts of one call are split into checks: `sizes` is what each draft
/// takes in a check, and the answer is how many drafts, in order, each check
/// holds. A check takes drafts until the next would take it past `budget`
/// characters or [`VERIFY_MAX_DRAFTS`]; a draft larger than `budget` is checked
/// alone.
pub fn verify_batches(sizes: &[usize], budget: usize) -> Vec<usize> {
    let mut batches = Vec::new();
    let (mut count, mut chars) = (0usize, 0usize);
    for size in sizes {
        let full =
            count > 0 && (count >= VERIFY_MAX_DRAFTS || chars.saturating_add(*size) > budget);
        if full {
            batches.push(count);
            count = 0;
            chars = 0;
        }
        count = count.saturating_add(1);
        chars = chars.saturating_add(*size);
    }
    if count > 0 {
        batches.push(count);
    }
    batches
}

/// A piece of one file's diff, to be read in a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub path: String,
    /// The file as a line: `M +12 −3`.
    pub label: String,
    pub language: Option<String>,
    pub text: String,
    pub clipped_lines: usize,
    /// The file's last piece: the file is read once it has been.
    pub last: bool,
}

impl Piece {
    fn size(&self) -> usize {
        self.path
            .len()
            .saturating_add(self.label.len())
            .saturating_add(self.text.len())
    }
}

/// Groups pieces into calls: one call takes pieces until the next would take
/// it past the budget or [`UNIT_MAX_PIECES`], so a file too large for a call
/// has calls of its own and small files share one.
#[derive(Debug)]
pub struct Grouper {
    budget: usize,
    open: Vec<Piece>,
    chars: usize,
}

impl Grouper {
    pub fn new(budget: usize) -> Self {
        Self {
            budget,
            open: Vec::new(),
            chars: 0,
        }
    }

    /// Adds `piece`. When it does not fit the group being filled, that group
    /// is complete and is returned, and the piece starts the next.
    pub fn add(&mut self, piece: Piece) -> Option<Vec<Piece>> {
        let size = piece.size();
        let full = !self.open.is_empty()
            && (self.open.len() >= UNIT_MAX_PIECES
                || self.chars.saturating_add(size) > self.budget);
        let complete = full.then(|| std::mem::take(&mut self.open));
        if full {
            self.chars = 0;
        }
        self.chars = self.chars.saturating_add(size);
        self.open.push(piece);
        complete
    }

    /// The group being filled, if it holds anything.
    pub fn finish(&mut self) -> Option<Vec<Piece>> {
        self.chars = 0;
        (!self.open.is_empty()).then(|| std::mem::take(&mut self.open))
    }
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
