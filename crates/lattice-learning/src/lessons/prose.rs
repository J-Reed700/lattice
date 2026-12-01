//! Prose extraction shared by lesson checks that must not look inside code.

use lattice_core::shared::text::segmentation::code_fences;

#[cfg(test)]
#[path = "prose_tests.rs"]
mod tests;

/// Returns `text` with fenced code blocks omitted so prose checks skip code.
pub(crate) fn prose_without_fences(text: &str) -> String {
    let fences = code_fences(text);
    if fences.is_empty() {
        return text.to_owned();
    }
    let mut prose = String::with_capacity(text.len());
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if !fences.iter().any(|fence| fence.whole().contains(&offset)) {
            prose.push_str(line);
        }
        offset += line.len();
    }
    prose
}
