//! Streaming filter stripping unmatched `</think>` tokens and hybrid replay artifacts.

use lattice_core::shared::text::normalize_whitespace;

const THINK_OPEN: &str = "<think>";
const THINK_CLOSE: &str = "</think>";

/// Strips unmatched `</think>` wrappers without dropping real text or explicit
/// `<think>...</think>` blocks:
/// - Leading `</think>` tokens (before any `<think>` or public text) are stripped.
/// - Mid-stream unmatched `</think>` outside `<think>...</think>` is stripped
///   along with its suffix ONLY when that suffix duplicates the preceding
///   public output (a hybrid-model replay artifact when `enable_thinking: false`
///   closed `<think></think>` inside the prompt).
///
/// Returns `None` when `content` needs no repair.
pub(crate) fn strip_unmatched_think_close(content: &str) -> Option<String> {
    if !content.contains(THINK_CLOSE) {
        return None;
    }
    let mut filter = ContentFilter::default();
    let mut out = filter.push(content);
    out.push_str(&filter.flush());
    if filter.closed_unmatched_think() {
        let trimmed_len = out.trim_end().len();
        out.truncate(trimmed_len);
    }
    (out != content).then_some(out)
}

fn trailing_prefix_len(haystack: &str, needle: &str) -> usize {
    let max_len = haystack.len().min(needle.len().saturating_sub(1));
    for len in (1..=max_len).rev() {
        let start = haystack.len() - len;
        if haystack
            .get(start..)
            .is_some_and(|suffix| needle.starts_with(suffix))
        {
            return len;
        }
    }
    0
}

fn trailing_tag_prefix_len(haystack: &str) -> usize {
    trailing_prefix_len(haystack, THINK_OPEN).max(trailing_prefix_len(haystack, THINK_CLOSE))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DuplicateMatch {
    Pending,
    Confirmed,
    Diverged,
}

#[derive(Default)]
enum ContentMode {
    #[default]
    Leading,
    Filtering,
    AfterClose(AfterCloseState),
    Closed,
}

struct AfterCloseState {
    before_norm: String,
    after: String,
    after_norm: String,
    pending_space: bool,
    scan_offset: usize,
    matched_copies: usize,
    checked_prefix_len: usize,
}

impl AfterCloseState {
    fn new(before_norm: String) -> Self {
        Self {
            before_norm,
            after: String::new(),
            after_norm: String::new(),
            pending_space: false,
            scan_offset: 0,
            matched_copies: 0,
            checked_prefix_len: 0,
        }
    }

    fn push_chunk(&mut self, chunk: &str) {
        self.after.push_str(chunk);
        for ch in chunk.chars() {
            if ch.is_whitespace() {
                if !self.after_norm.is_empty() {
                    self.pending_space = true;
                }
            } else {
                if self.pending_space {
                    self.after_norm.push(' ');
                    self.pending_space = false;
                }
                self.after_norm.push(ch);
            }
        }
    }

    /// Incrementally compares normalized text emitted after an unmatched
    /// `</think>` against `before_norm` without re-normalizing or rescanning
    /// previously verified prefixes on every token.
    fn compare(&mut self, at_eof: bool) -> DuplicateMatch {
        if self.before_norm.is_empty() {
            return DuplicateMatch::Diverged;
        }
        loop {
            let Some(mut cursor) = self.after_norm.get(self.scan_offset..) else {
                return DuplicateMatch::Diverged;
            };
            if self.checked_prefix_len == 0 {
                let trimmed = cursor.trim_start();
                self.scan_offset += cursor.len() - trimmed.len();
                cursor = trimmed;
                while let Some(next) = cursor.strip_prefix(THINK_CLOSE) {
                    let trimmed = next.trim_start();
                    self.scan_offset += cursor.len() - trimmed.len();
                    cursor = trimmed;
                }
            }
            if cursor.is_empty() {
                if !at_eof {
                    return DuplicateMatch::Pending;
                }
                return if self.matched_copies >= 1 {
                    DuplicateMatch::Confirmed
                } else {
                    DuplicateMatch::Diverged
                };
            }
            let before_len = self.before_norm.len();
            let check_len = cursor.len().min(before_len);
            if self.checked_prefix_len < check_len {
                let new_cursor = cursor.as_bytes().get(self.checked_prefix_len..check_len);
                let new_before = self
                    .before_norm
                    .as_bytes()
                    .get(self.checked_prefix_len..check_len);
                if new_cursor != new_before {
                    return DuplicateMatch::Diverged;
                }
                // Only cache `checked_prefix_len` once `cursor` can no longer
                // complete a `THINK_CLOSE` prefix on a subsequent chunk.
                if !cursor.starts_with('<') || cursor.len() >= THINK_CLOSE.len() {
                    self.checked_prefix_len = check_len;
                }
            }
            if cursor.len() >= before_len {
                let tail = cursor.get(before_len..).unwrap_or_default();
                if tail.is_empty() {
                    if !at_eof {
                        return DuplicateMatch::Pending;
                    }
                    return DuplicateMatch::Confirmed;
                }
                if !tail.starts_with(char::is_whitespace) && !tail.starts_with(THINK_CLOSE) {
                    return DuplicateMatch::Diverged;
                }
                self.matched_copies += 1;
                self.scan_offset += before_len;
                self.checked_prefix_len = 0;
                continue;
            }
            if !at_eof {
                return DuplicateMatch::Pending;
            }
            let truncated_replay = self.matched_copies >= 1
                || (cursor.len() >= 16 && cursor.split_whitespace().count() >= 3);
            return if truncated_replay {
                DuplicateMatch::Confirmed
            } else {
                DuplicateMatch::Diverged
            };
        }
    }
}

#[derive(Default)]
pub(super) struct ContentFilter {
    mode: ContentMode,
    pending: String,
    stripped_leading_close: bool,
    in_think: bool,
    public_before: String,
}

impl ContentFilter {
    pub(super) fn closed_unmatched_think(&self) -> bool {
        matches!(self.mode, ContentMode::Closed)
    }

    pub(super) fn push(&mut self, chunk: &str) -> String {
        if chunk.is_empty() {
            return String::new();
        }
        match self.mode {
            ContentMode::Closed => String::new(),
            ContentMode::Filtering => self.filter_body(chunk),
            ContentMode::AfterClose(_) => self.push_after_close(chunk),
            ContentMode::Leading => {
                self.pending.push_str(chunk);
                loop {
                    if self.stripped_leading_close {
                        let trimmed_breaks = self.pending.trim_start_matches(['\r', '\n']);
                        if trimmed_breaks.is_empty() {
                            self.pending.clear();
                            return String::new();
                        }
                        if trimmed_breaks.len() != self.pending.len() {
                            self.pending = trimmed_breaks.to_owned();
                        }
                        self.stripped_leading_close = false;
                    }
                    let trimmed = self.pending.trim_start();
                    if trimmed.is_empty() {
                        return String::new();
                    }
                    if trimmed.starts_with(THINK_OPEN) {
                        self.mode = ContentMode::Filtering;
                        let buffered = std::mem::take(&mut self.pending);
                        return self.filter_body(&buffered);
                    }
                    if let Some(after) = trimmed.strip_prefix(THINK_CLOSE) {
                        self.pending = after.trim_start_matches(['\r', '\n']).to_owned();
                        self.stripped_leading_close = self.pending.is_empty();
                        continue;
                    }
                    if THINK_OPEN.starts_with(trimmed) || THINK_CLOSE.starts_with(trimmed) {
                        return String::new();
                    }
                    self.mode = ContentMode::Filtering;
                    let buffered = std::mem::take(&mut self.pending);
                    return self.filter_body(&buffered);
                }
            }
        }
    }

    fn filter_body(&mut self, chunk: &str) -> String {
        self.pending.push_str(chunk);
        let mut out = String::new();
        loop {
            if self.pending.is_empty() {
                return out;
            }
            if self.in_think {
                if let Some(idx) = self.pending.find(THINK_CLOSE) {
                    let end = idx + THINK_CLOSE.len();
                    if let Some(piece) = self.pending.get(..end) {
                        out.push_str(piece);
                    }
                    self.pending.drain(..end);
                    self.in_think = false;
                    continue;
                }
                let hold = trailing_prefix_len(&self.pending, THINK_CLOSE);
                let emit_len = self.pending.len() - hold;
                if let Some(piece) = self.pending.get(..emit_len).filter(|s| !s.is_empty()) {
                    out.push_str(piece);
                    self.pending.drain(..emit_len);
                }
                return out;
            }
            let open_idx = self.pending.find(THINK_OPEN);
            let close_idx = self.pending.find(THINK_CLOSE);
            let next_tag = match (open_idx, close_idx) {
                (Some(open), Some(close)) => {
                    if open < close {
                        Some((true, open))
                    } else {
                        Some((false, close))
                    }
                }
                (Some(open), None) => Some((true, open)),
                (None, Some(close)) => Some((false, close)),
                (None, None) => None,
            };
            match next_tag {
                Some((true, open)) => {
                    let end = open + THINK_OPEN.len();
                    if let Some(before_tag) = self.pending.get(..open) {
                        self.public_before.push_str(before_tag);
                    }
                    if let Some(piece) = self.pending.get(..end) {
                        out.push_str(piece);
                    }
                    self.pending.drain(..end);
                    self.in_think = true;
                }
                Some((false, close)) => {
                    let end = close + THINK_CLOSE.len();
                    if let Some(before_tag) = self.pending.get(..close) {
                        self.public_before.push_str(before_tag);
                        out.push_str(before_tag);
                    }
                    self.pending.drain(..end);
                    let rest = std::mem::take(&mut self.pending);
                    self.mode = ContentMode::AfterClose(AfterCloseState::new(
                        normalize_whitespace(&self.public_before),
                    ));
                    out.push_str(&self.push_after_close(&rest));
                    return out;
                }
                None => {
                    let hold = trailing_tag_prefix_len(&self.pending);
                    let emit_len = self.pending.len() - hold;
                    if let Some(piece) = self.pending.get(..emit_len).filter(|s| !s.is_empty()) {
                        self.public_before.push_str(piece);
                        out.push_str(piece);
                        self.pending.drain(..emit_len);
                    }
                    return out;
                }
            }
        }
    }

    fn push_after_close(&mut self, chunk: &str) -> String {
        let ContentMode::AfterClose(state) = &mut self.mode else {
            return String::new();
        };
        state.push_chunk(chunk);
        match state.compare(false) {
            DuplicateMatch::Pending => String::new(),
            DuplicateMatch::Confirmed => {
                self.mode = ContentMode::Closed;
                String::new()
            }
            DuplicateMatch::Diverged => self.resume_after_diverged(),
        }
    }

    fn resume_after_diverged(&mut self) -> String {
        let ContentMode::AfterClose(state) =
            std::mem::replace(&mut self.mode, ContentMode::Filtering)
        else {
            return String::new();
        };
        self.public_before.push_str(THINK_CLOSE);
        let mut out = String::from(THINK_CLOSE);
        out.push_str(&self.filter_body(&state.after));
        out
    }

    pub(super) fn flush(&mut self) -> String {
        match &mut self.mode {
            ContentMode::Closed => {
                self.pending.clear();
                String::new()
            }
            ContentMode::AfterClose(state) => match state.compare(true) {
                DuplicateMatch::Confirmed => {
                    self.pending.clear();
                    self.mode = ContentMode::Closed;
                    String::new()
                }
                DuplicateMatch::Pending | DuplicateMatch::Diverged => {
                    let mut out = self.resume_after_diverged();
                    out.push_str(&self.flush());
                    out
                }
            },
            ContentMode::Leading | ContentMode::Filtering => std::mem::take(&mut self.pending),
        }
    }
}
