//! Detects a model output that has fallen into a repetition loop.

/// Minimum bytes before checking for a degenerate repetition loop.
const LOOP_CHECK_MIN_BYTES: usize = 4_096;
/// Bytes of new output between consecutive loop checks.
pub(super) const LOOP_CHECK_STRIDE_BYTES: usize = 256;
/// Bytes of new output between heavy 4-word shingle-collapse checks during
/// streaming, avoiding a 24 KB lowercase + HashMap pass every 256 bytes.
pub(super) const SHINGLE_CHECK_STRIDE_BYTES: usize = 2_048;
/// Sliding tail inspected for repetition loops.
const LOOP_WINDOW_BYTES: usize = 24_576;
/// Consecutive identical copies of a period that confirm a runaway loop.
const CONSECUTIVE_LOOP_REPEATS: usize = 6;
/// Minimum and maximum period (in bytes) for consecutive cycle checks.
const MIN_CYCLE_BYTES: usize = 24;
const MAX_CYCLE_BYTES: usize = 2_048;
/// Non-adjacent interleaved-loop check: requires BOTH a repeated trailing block
/// AND collapsed novelty across a full tail window, so valid structured JSON
/// arrays that legitimately repeat shared source quotes across distinct items
/// never false-positive.
const INTERLEAVED_MIN_WINDOW_BYTES: usize = 16_384;
const REPEAT_BLOCK_BYTES: usize = 128;
const REPEAT_BLOCK_MIN_NON_WS: usize = 80;
const REPEAT_BLOCK_OCCURRENCES: usize = 8;
const NOVELTY_CHUNK_BYTES: usize = 64;
/// Maximum unique-chunk percentage (0..=100) for an interleaved loop: at least
/// 75% of the tail window must be verbatim recycled chunks.
const INTERLEAVED_MAX_UNIQUE_PERCENT: usize = 25;
/// Minimum normalized words in the tail window before checking 4-word shingle
/// collapse (catches paraphrased or DRY-perturbed loops where one word varies
/// per cycle so exact-byte checks miss them).
const SHINGLE_MIN_WORDS: usize = 1_500;
/// Maximum unique 4-word shingle percentage (0..=100) confirming a perturbed loop.
const SHINGLE_MAX_UNIQUE_PERCENT: usize = 18;
/// Minimum share (0..=100) of 4-word shingles in the newer half of the tail
/// window that already appeared in the older half.
const SHINGLE_MIN_SECOND_HALF_REPEAT_PERCENT: usize = 82;
/// Consecutive trailing ASCII whitespace bytes confirming a whitespace runaway
/// (for example a JSON-grammar `ws` loop), far beyond any normal indentation.
const WHITESPACE_RUNAWAY_BYTES: usize = 2_048;

fn shingle_hash(words: [&str; 4]) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    let mut hash = FNV_OFFSET;
    for word in words {
        for &byte in word.as_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
        // 0xff cannot appear in valid UTF-8, preventing boundary collisions
        // like ["ab", "c"] vs ["a", "bc"].
        hash ^= 0xff;
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

fn has_shingle_collapse(window: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(window) else {
        return false;
    };
    let lowered = text.to_lowercase();
    let words: Vec<&str> = lowered
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    if words.len() < SHINGLE_MIN_WORDS {
        return false;
    }
    let total = words.len().saturating_sub(3);
    let Some((older, newer)) = words.split_at_checked(words.len() / 2) else {
        return false;
    };
    // Value is `true` for shingles present in the older half, `false` for
    // shingles seen only in the newer half. One map tracks both total unique
    // shingles and older-half membership without cloning the set.
    let mut seen = std::collections::HashMap::with_capacity(older.len());
    for shingle in older.windows(4) {
        if let &[a, b, c, d] = shingle {
            seen.insert(shingle_hash([a, b, c, d]), true);
        }
    }
    let mut second_total = 0usize;
    let mut second_repeated = 0usize;
    for shingle in newer.windows(4) {
        let &[a, b, c, d] = shingle else {
            continue;
        };
        second_total += 1;
        match seen.entry(shingle_hash([a, b, c, d])) {
            std::collections::hash_map::Entry::Occupied(entry) => {
                if *entry.get() {
                    second_repeated += 1;
                }
            }
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(false);
            }
        }
    }
    if second_total == 0 || total == 0 {
        return false;
    }
    let unique_collapsed =
        seen.len().saturating_mul(100) <= total.saturating_mul(SHINGLE_MAX_UNIQUE_PERCENT);
    let second_half_recycled = second_repeated.saturating_mul(100)
        >= second_total.saturating_mul(SHINGLE_MIN_SECOND_HALF_REPEAT_PERCENT);
    unique_collapsed && second_half_recycled
}

fn tail_u64(slice: &[u8]) -> Option<u64> {
    let bytes: [u8; 8] = slice.get(slice.len().checked_sub(8)?..)?.try_into().ok()?;
    Some(u64::from_ne_bytes(bytes))
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    let (&first, _) = needle.split_first()?;
    let &last = needle.last()?;
    let n = needle.len();
    let limit = haystack.len().checked_sub(n)?;
    let search = haystack.get(..=limit)?;
    let mut pos = 0usize;
    while let Some(rel) = search.get(pos..)?.iter().position(|&b| b == first) {
        let idx = pos + rel;
        if haystack.get(idx + n - 1) == Some(&last) && haystack.get(idx..idx + n) == Some(needle) {
            return Some(idx);
        }
        pos = idx + 1;
    }
    None
}

/// Detects a confirmed degenerate repetition loop in the tail of streamed
/// output without imposing any length limit on unique content.
#[cfg(test)]
pub(super) fn has_repetition_loop(text: &str) -> bool {
    has_repetition_loop_streaming(text, true)
}

/// Streaming entry point that allows running the expensive 4-word shingle
/// analysis at a coarser stride (`SHINGLE_CHECK_STRIDE_BYTES`) than the fast
/// exact-byte checks (`LOOP_CHECK_STRIDE_BYTES`).
pub(super) fn has_repetition_loop_streaming(text: &str, check_shingles: bool) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() < LOOP_CHECK_MIN_BYTES {
        return false;
    }
    let start = bytes.len().saturating_sub(LOOP_WINDOW_BYTES);
    let Some(window) = bytes.get(start..) else {
        return false;
    };
    if window
        .get(window.len().saturating_sub(WHITESPACE_RUNAWAY_BYTES)..)
        .is_some_and(|tail| {
            tail.len() == WHITESPACE_RUNAWAY_BYTES && tail.iter().all(u8::is_ascii_whitespace)
        })
    {
        return true;
    }
    let max_period = MAX_CYCLE_BYTES.min(window.len() / CONSECUTIVE_LOOP_REPEATS);
    if max_period >= MIN_CYCLE_BYTES {
        let end_u64 = tail_u64(window);
        for period in MIN_CYCLE_BYTES..=max_period {
            let prev_end = window.len() - period;
            // O(1) tail-u64 pre-filter eliminates >99.9999% of non-matching
            // periods before any slice comparison or whitespace scan.
            if window.get(..prev_end).and_then(tail_u64) != end_u64 {
                continue;
            }
            let Some(unit) = window.get(prev_end..) else {
                continue;
            };
            let repeated = (1..CONSECUTIVE_LOOP_REPEATS).all(|copy| {
                let end = window.len() - copy * period;
                window.get(end - period..end) == Some(unit)
            });
            if repeated && !unit.iter().all(u8::is_ascii_whitespace) {
                return true;
            }
        }
    }
    if window.len() >= INTERLEAVED_MIN_WINDOW_BYTES {
        if let Some(needle) = window.get(window.len().saturating_sub(REPEAT_BLOCK_BYTES)..) {
            if needle.len() == REPEAT_BLOCK_BYTES
                && needle
                    .iter()
                    .filter(|byte| !byte.is_ascii_whitespace())
                    .count()
                    >= REPEAT_BLOCK_MIN_NON_WS
            {
                let mut count = 0usize;
                let mut cursor = 0usize;
                while let Some(rest) = window.get(cursor..) {
                    let Some(found) = find_subslice(rest, needle) else {
                        break;
                    };
                    count += 1;
                    if count >= REPEAT_BLOCK_OCCURRENCES {
                        break;
                    }
                    cursor = cursor
                        .saturating_add(found)
                        .saturating_add(REPEAT_BLOCK_BYTES);
                }
                if count >= REPEAT_BLOCK_OCCURRENCES {
                    let (chunks, _) = window.as_chunks::<NOVELTY_CHUNK_BYTES>();
                    let unique: std::collections::HashSet<&[u8; NOVELTY_CHUNK_BYTES]> =
                        chunks.iter().collect();
                    let total = chunks.len();
                    if total > 0
                        && unique.len().saturating_mul(100)
                            <= total.saturating_mul(INTERLEAVED_MAX_UNIQUE_PERCENT)
                    {
                        return true;
                    }
                }
            }
        }
        if check_shingles {
            // Align `window` to a UTF-8 char boundary before shingle analysis.
            let mut utf8_start = start;
            while utf8_start < bytes.len() && !text.is_char_boundary(utf8_start) {
                utf8_start += 1;
            }
            if let Some(utf8_window) = bytes.get(utf8_start..) {
                if has_shingle_collapse(utf8_window) {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_subslice_locates_exact_matches() {
        assert_eq!(find_subslice(b"hello world", b"world"), Some(6));
        assert_eq!(find_subslice(b"aaaaa", b"aaa"), Some(0));
        assert_eq!(find_subslice(b"hello", b"world"), None);
        assert_eq!(find_subslice(b"hi", b"longer"), None);
    }

    #[test]
    fn streaming_check_detects_exact_cycle_without_shingles() {
        let unit = "The quick brown fox jumps over the lazy dog. ";
        let repeated = unit.repeat(200);
        assert!(has_repetition_loop_streaming(&repeated, false));
        assert!(has_repetition_loop(&repeated));
    }
}
