//! What the pass says to the model (design §10.9).
//!
//! Two questions: read these changes and list what the author should look at,
//! and check these comments against the lines they point at. The words name no
//! language, framework or project: a reviewer's questions are the same for a
//! shell script and a database migration, and a check tuned to one codebase
//! would only find that codebase's mistakes.

use super::draft::Prepared;
use super::plan::Piece;
use lattice_core::application::contracts::git_review::SideDto;

/// The instructions of the call that reads changes.
pub const REVIEW_SYSTEM: &str = "You are a careful reviewer reading a change to some files before it is merged. \
You see only the changes, with a few lines around each, not the rest of the project.\n\n\
Report what the author should look at: a bug, a case that is not handled, a risk, a security problem, \
data that can be lost, an error that is swallowed or turned into success, code that does not do what its \
name or comment says, a test that cannot fail. Say what is wrong and why, concretely. Do not report matters \
of taste, do not restate what the change does, and say nothing about code that is fine. If there is nothing \
worth reporting, answer with an empty list.\n\n\
How a change is shown. Each line of it reads `OLD NEW │MARK TEXT`: the line's number in the old version \
(blank for an added line), its number in the new version (blank for a removed line), then a mark, which is \
`+` for an added line, `-` for a removed one and a space for one that is unchanged, then the text of the line.\n\n\
How to answer. Answer with only a JSON list and no other text. Each item is one comment:\n\
{\"path\": \"the file\", \"side\": \"head\", \"start_line\": 12, \"end_line\": 14, \"kind\": \"must_fix\", \
\"comment\": \"What is wrong, and why.\", \"suggestion\": \"optional: the lines that should replace them\"}\n\
- `side` is \"head\" for lines of the new version (added and unchanged lines) and \"base\" for lines of the \
old version (removed lines). `start_line` and `end_line` are that version's line numbers. They are the lines \
the comment is about, and at most 20.\n\
- `kind` is one of: must_fix (a defect or risk that has to change), question (something you cannot tell from \
what you can see), nit (a small matter), comment (anything else), praise (something done well).\n\
- If the comment quotes code in backticks, copy it exactly from the lines it points at.\n\
- Leave `suggestion` out unless you are sure of the exact replacement for those lines.";

/// The instructions of the call that checks what the first one drafted.
pub const VERIFY_SYSTEM: &str = "You check review comments that someone else wrote about a change, against the code they point at. \
For each numbered comment, decide whether to keep it. Keep a comment only if what it says is true of the \
lines shown, it points at the right lines, and it is a real problem or a real question, not taste and not a \
restatement of the code. Drop a comment that is wrong, that the lines shown disprove, that is too vague to \
act on, or that is about code that is fine.\n\n\
Answer with only a JSON list and no other text, with one item for each comment: \
{\"n\": 1, \"keep\": true, \"why\": \"a few words\"}.";

/// What is added to a question when the answer to it could not be read.
pub const CORRECTION: &str = "\n\nYour last answer could not be read. Answer again with only the JSON list described above, \
and nothing else.";

/// The question that asks the model to read `pieces` of the review `title`'s
/// round `round`.
pub fn review(title: &str, round: u32, pieces: &[Piece]) -> String {
    let mut out = format!(
        "Review the changes in \"{title}\" (round {round}). The changes of each file follow, \
         as the system instructions describe them.\n"
    );
    for piece in pieces {
        out.push_str(&format!("\n### {}", piece.label));
        if let Some(language) = &piece.language {
            out.push_str(&format!(" ({language})"));
        }
        out.push('\n');
        out.push_str(&piece.text);
        out.push('\n');
        if piece.clipped_lines > 0 {
            out.push_str(&format!(
                "[{} more lines of this change were left out to fit; they are not shown.]\n",
                piece.clipped_lines
            ));
        }
    }
    out.push_str(
        "\nList what the author should look at in these changes, as a JSON list, or an empty list if \
         there is nothing.",
    );
    out
}

/// The question that asks the model to check `drafts`, of the review `title`'s
/// round `round`, each against the lines it points at.
pub fn verify(title: &str, round: u32, drafts: &[Prepared]) -> String {
    let mut out = format!(
        "Check these comments on \"{title}\" (round {round}). Each shows the lines it points at, \
         marked with `>`, and the lines around them.\n"
    );
    for (index, draft) in drafts.iter().enumerate() {
        let first = draft.place.start_line;
        let above = u32::try_from(draft.above.len()).unwrap_or(0);
        let mut number = first.saturating_sub(above);
        out.push_str(&format!(
            "\n[{}] {}, {} lines {}–{}, {}\n",
            index.saturating_add(1),
            draft.place.path,
            match draft.place.side {
                SideDto::Base => "base",
                SideDto::Head => "head",
            },
            first,
            first
                .saturating_add(draft.place.line_count)
                .saturating_sub(1),
            draft.kind.as_str(),
        ));
        for (marker, lines) in [
            (' ', &draft.above),
            ('>', &draft.lines),
            (' ', &draft.below),
        ] {
            for line in lines {
                out.push_str(&format!("{marker}{number:>5} │ {line}\n"));
                number = number.saturating_add(1);
            }
        }
        out.push_str(&format!("Comment: {}\n", draft.body.as_str()));
        if let Some(suggestion) = &draft.suggestion {
            out.push_str(&format!(
                "Suggested replacement for the marked lines:\n{}\n",
                suggestion.as_str()
            ));
        }
    }
    out.push_str("\nCheck each comment and answer with the JSON list.");
    out
}

#[cfg(test)]
#[path = "prompt_tests.rs"]
mod tests;
