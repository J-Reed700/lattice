//! Pages that only send the reader elsewhere: no retrieval reads one as
//! material, whatever it is gathered for.

/// Whether `text` is a page of links rather than teaching: mostly link lines,
/// or several that send the reader elsewhere. Such a passage covers no topic.
pub(crate) fn is_link_directory_stub(text: &str) -> bool {
    let url_count = text.matches("](http").count();
    if url_count < 4 {
        return false;
    }
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return false;
    }
    let link_lines = lines.iter().filter(|line| line.contains("](http")).count();
    let referral_lines = lines
        .iter()
        .filter(|line| {
            let lower = line.to_ascii_lowercase();
            lower.contains("](http")
                && [
                    "check out",
                    "see our",
                    "review our",
                    "dive into",
                    "dive right into",
                    "explore",
                    "learn more",
                ]
                .iter()
                .any(|cue| lower.contains(cue))
        })
        .count();
    referral_lines >= 3 || link_lines * 5 >= lines.len() * 2
}
