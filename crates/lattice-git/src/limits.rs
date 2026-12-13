//! Every bound this crate applies (design §6.8), in one place.
//!
//! A bound is never applied silently. The ones a caller sets (the bytes read
//! per side, the files in a change set, the untracked files, the rename
//! candidates: design §6.8's first four rows) arrive through `ReadLimits`,
//! `ChangeOptions` and `RenameOptions`, with their defaults in the port, and
//! what they cut is reported in the result (`too_large`, `truncated`,
//! `untracked_truncated`). The constants here are the ones the adapter owns
//! (the inline, blame and similarity bounds of that table, and the ones that
//! keep a query cheap); each says what a reader sees when it is hit. The
//! stats, cache and kept-blob rows belong to the feature, not to this crate.

/// How much of a file is looked at for a NUL byte to call it binary, as git
/// does (`buffer_is_binary` looks at the first 8,000 bytes; 8 KiB is the
/// design's number). Defined canonically on [`FileText::BINARY_SNIFF_BYTES`].
pub const BINARY_SNIFF_BYTES: usize =
    lattice_core::application::ports::git_repository::FileText::BINARY_SNIFF_BYTES;

/// Largest block of changed lines that still gets inline (word-level) edits.
/// A bigger block is shown as whole lines; that is a bound, not an error.
pub const INLINE_BLOCK_LINES: usize = 50;

/// Longest line, in bytes, that gets inline edits. Past it the pair is shown
/// as a whole-line change, the same as a block over [`INLINE_BLOCK_LINES`].
/// It keeps one minified line from costing a token diff of its own.
pub const INLINE_LINE_BYTES: usize = 20_000;

/// Most lines one blame call covers (design §6.8). A longer span is clipped to
/// its first lines.
pub const BLAME_SPAN_LINES: u32 = 2_000;

/// Largest file, in bytes, whose contents are compared to find a rename or a
/// copy by similarity. A larger file can still be an exact rename (same blob),
/// which needs no contents; otherwise it appears as a delete and an add.
pub const SIMILARITY_BYTES: u64 = 16 * 1024 * 1024;

/// Largest worktree file, in bytes, whose contents are hashed to name its
/// version. A larger file is named by a synthetic id built from its path, size
/// and modification time (see `worktree::unhashed_id`), so listing a change set
/// never reads a multi-gigabyte file, and a reader of that file (`read`) is
/// handed the id the change set recorded. It must stay at or above every
/// `ReadLimits` a caller passes, so a file that is read in full is always
/// hashed from the bytes read.
pub const HASH_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Most commits examined while looking for the commits that touched one path.
/// Past it the call fails and says so, instead of returning a list that looks
/// complete.
pub const HISTORY_SCAN_COMMITS: usize = 200_000;

/// Commits walked on each side to count how far a ref is ahead of or behind
/// another. Past it the counts are `None` (unknown) rather than a wrong
/// number, so a picker over a repository with long, diverged histories stays
/// quick.
pub const DIVERGENCE_WALK_COMMITS: usize = 5_000;

/// Most changed paths one fingerprint stats while digesting the worktree's
/// changes. With more, the digest covers the paths and their number only, not
/// their sizes and times, so a build directory that is not ignored cannot make
/// the staleness check slow; a burst of new files still changes it.
pub const FINGERPRINT_STAT_PATHS: usize = 20_000;

/// Most bytes read, in all, to compare files for renames and copies in one
/// change set. Files past it are not compared, which turns their similarity
/// renames into a delete and an add; exact renames never need a read.
pub const SIMILARITY_BUDGET_BYTES: u64 = 256 * 1024 * 1024;
