//! The tools that work with the review's discussions: listing them, and the
//! two that write. What those write is a draft the user must accept (design
//! §4.4), through the same use cases the page writes with, so a draft lands
//! as the page expects and the columns learn of it from the use case's event.

use super::reading::no_text;
use super::{
    carry_offset, discussions_parameters, offset_of, propose_parameters, reply_parameters,
    rows_within, Reply, DRAFTS_PER_TURN, FRAMING_CHARS, LIST_DISCUSSIONS,
};
use crate::features::git_review::discussions::Writer;
use crate::features::git_review::errors::file_not_in_round;
use crate::features::git_review::notes::{author_label, clipped_bytes, fenced, kind_word, place};
use crate::features::git_review::references::ReviewNames;
use crate::features::git_review::repository;
use crate::features::git_review::turn::ReviewTurn;
use lattice_core::application::contracts::git_review::{AnchorDto, DiscussionDto, SideDto};
use lattice_core::application::services::tool_handles::{
    Discussion as DiscussionHandle, RevisionFileRef, RevisionSide,
};
use lattice_core::domain::git_review::{
    capture, check_quotes, CommentBody, CommentKind, DiffOptions, DiscussionId, DiscussionState,
    LineSpan, RepoPath, Side, Suggestion,
};
use lattice_core::shared::{AppError, Result};
use serde_json::Value;
use std::sync::atomic::Ordering;

/// The most lines one comment may be anchored to.
const COMMENT_LINES_MOST: u32 = 200;

impl ReviewTurn {
    /// `list_discussions`: the review's discussions with their handles.
    pub(super) async fn list_discussions(&self, arguments: &Value, room: usize) -> Result<Reply> {
        let (path, state) = self
            .names
            .read(&discussions_parameters(), arguments, |args| {
                Ok((
                    args.optional_text("path")?,
                    args.optional_choice::<super::StateWord>("state")?,
                ))
            })?;
        let path = path.map(|path| RepoPath::parse(&path)).transpose()?;
        let mut found = self
            .service
            .discussions(&self.review.id, path.as_ref())
            .await?;
        if let Some(state) = state {
            found.retain(|discussion| DiscussionState::from(discussion.state) == state.0);
        }
        found.sort_by(|a, b| {
            (&a.anchor.path, a.anchor.start_line).cmp(&(&b.anchor.path, b.anchor.start_line))
        });
        if found.is_empty() {
            return Ok(Reply::text("No discussions match."));
        }
        let row_budget = room.saturating_sub(FRAMING_CHARS);
        // `rows_within` appends a trailing `\n` to every row (`row.len() + 1 <= row_budget`).
        let single_row_limit = row_budget.saturating_sub(1);
        let rows = found
            .iter()
            .map(|discussion| self.discussion_text(discussion, single_row_limit))
            .collect::<Result<Vec<String>>>()?;
        let start = offset_of(arguments).min(rows.len());
        let rest: Vec<String> = rows.iter().skip(start).cloned().collect();
        let (body, taken) = rows_within(&rest, row_budget);
        let next = start.saturating_add(taken);
        let noun = if rows.len() == 1 {
            "discussion"
        } else {
            "discussions"
        };
        let mut out = format!("{} {noun}:\n{body}", rows.len());
        if next < rows.len() {
            out.push_str(&format!("[{} more not shown.]", rows.len() - next));
            return Ok(Reply::cut(
                out,
                LIST_DISCUSSIONS,
                carry_offset(arguments, next),
            ));
        }
        out.push_str("[End of the list.]");
        Ok(Reply::text(out))
    }

    /// One discussion as the model reads it: its name, where it is, and as many
    /// full comments as fit within `row_budget` characters.
    fn discussion_text(&self, discussion: &DiscussionDto, row_budget: usize) -> Result<String> {
        let handle = self
            .names
            .discussion(&DiscussionId::parse(&discussion.id)?)?;
        let place = place(&self.names, &self.snapshot.id, discussion)?;
        let state = DiscussionState::from(discussion.state).as_str();
        let mut out = format!("{handle} {place} · {state}");
        let total_comments = discussion.comments.len();
        let omit_note = |n: usize| format!("\n  […{n} more comments not shown for length]");
        for (idx, comment) in discussion.comments.iter().enumerate() {
            let mut entry = format!(
                "\n  {}, {}: {}",
                author_label(comment),
                kind_word(comment.kind),
                comment.body.trim()
            );
            if let Some(suggestion) = &comment.suggestion {
                entry.push_str("\n  suggested replacement:\n");
                entry.push_str(
                    &fenced(suggestion, "")
                        .lines()
                        .map(|line| format!("    {line}"))
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            }
            let remaining_after = total_comments.saturating_sub(idx + 1);
            let reserve = if remaining_after > 0 {
                omit_note(remaining_after).len()
            } else {
                0
            };
            if out
                .len()
                .saturating_add(entry.len())
                .saturating_add(reserve)
                <= row_budget
            {
                out.push_str(&entry);
            } else {
                if idx == 0 {
                    let room_for_first = row_budget
                        .saturating_sub(out.len().saturating_add(reserve))
                        .max(40);
                    out.push_str(&clipped_bytes(&entry, room_for_first));
                    if remaining_after > 0 {
                        out.push_str(&omit_note(remaining_after));
                    }
                } else {
                    out.push_str(&omit_note(total_comments - idx));
                }
                break;
            }
        }
        Ok(out)
    }

    /// `propose_comment`: a draft comment on lines of the round, refused when
    /// the lines are not there or the comment quotes code they do not hold.
    pub(super) async fn propose_comment(&self, arguments: &Value) -> Result<Reply> {
        self.ensure_draft_room()?;
        let (at, path, side, start, end, kind, body) =
            self.names.read(&propose_parameters(), arguments, |args| {
                Ok((
                    args.optional_text("at")?,
                    args.optional_text("path")?,
                    args.optional_choice::<super::SideWord>("side")?,
                    args.quantity("start_line", 0, 0, u32::MAX)?,
                    args.quantity("end_line", 0, 0, u32::MAX)?,
                    args.choice::<super::KindWord>("kind")?,
                    args.text("body")?,
                ))
            })?;
        let (side, path, lines) = self.comment_place(
            at.as_deref(),
            path.as_deref(),
            side.map(|word| word.0),
            start,
            end,
        )?;
        if lines.count() > COMMENT_LINES_MOST {
            return Err(AppError::InvalidInput(format!(
                "A comment is about at most {COMMENT_LINES_MOST} lines; pick the lines it is about."
            )));
        }
        // The file must be one of the round's, with the version asked for.
        repository::snapshot_file(&self.service.database, &self.snapshot.id, &path)
            .await?
            .ok_or_else(|| file_not_in_round(&path))?;
        let diff = self
            .service
            .file_diff(
                &self.review.id,
                &self.snapshot.id,
                &path,
                DiffOptions::default(),
                false,
            )
            .await?;
        let word = match side {
            Side::Base => "base",
            Side::Head => "head",
        };
        let version = match side {
            Side::Base => diff.base,
            Side::Head => diff.head,
        }
        .ok_or_else(|| {
            AppError::InvalidInput(format!(
                "{path} has no {word} version in this review: it was {}.",
                if side == Side::Base {
                    "added"
                } else {
                    "deleted"
                }
            ))
        })?;
        let Some(text) = version.text.as_deref() else {
            return Err(AppError::InvalidInput(format!(
                "{path} has no text to comment on: {}.",
                no_text(&version)
            )));
        };
        // The same anchor the discussion will keep, made here only to check
        // the comment against the lines it is attached to.
        let anchor = capture(
            self.snapshot.id.clone(),
            side,
            path.clone(),
            lines,
            None,
            text,
        )?;
        let anchored: Vec<&str> = anchor.text.iter().map(String::as_str).collect();
        let around: Vec<&str> = anchor
            .before
            .iter()
            .chain(&anchor.after)
            .map(String::as_str)
            .collect();
        check_quotes(&body, &anchored, &around)?;

        let suggestion = arguments
            .get("suggestion")
            .and_then(Value::as_str)
            .filter(|suggestion| !suggestion.trim().is_empty())
            .map(Suggestion::parse)
            .transpose()?;
        let place = AnchorDto {
            snapshot_id: self.snapshot.id.as_str().to_owned(),
            side: SideDto::from(side),
            path: path.as_str().to_owned(),
            start_line: lines.start(),
            line_count: lines.count(),
        };
        let created = self
            .service
            .add_discussion(
                &self.review.id,
                place,
                kind.0,
                CommentBody::parse(&body)?,
                suggestion,
                self.writer(),
            )
            .await?;
        self.drafted.fetch_add(1, Ordering::AcqRel);
        let handle = self.names.discussion(&DiscussionId::parse(&created.id)?)?;
        let last = lines.last().unwrap_or_else(|| lines.start());
        let at = self.names.version_lines(
            &ReviewNames::in_round(&self.snapshot.id, side, &path),
            lines.start(),
            last,
        )?;
        Ok(Reply::text(format!(
            "Drafted {handle} on {at} as {}. It is a draft: the user accepts or dismisses it, and \
             nothing is posted.",
            kind.0.as_str()
        )))
    }

    /// `reply_to_discussion`: a draft reply in one of the review's discussions.
    pub(super) async fn reply_to_discussion(&self, arguments: &Value) -> Result<Reply> {
        self.ensure_draft_room()?;
        let (discussion, body) = self.names.read(&reply_parameters(), arguments, |args| {
            Ok((
                args.handle::<DiscussionHandle>("discussion")?,
                args.text("body")?,
            ))
        })?;
        let id = DiscussionId::parse(&discussion.reference)?;
        let own = self.service.discussions(&self.review.id, None).await?;
        if !own.iter().any(|known| known.id == id.as_str()) {
            return Err(AppError::NotFound(
                "That discussion isn't part of this review. List the discussions to see theirs."
                    .to_owned(),
            ));
        }
        self.service
            .add_comment(
                &id,
                CommentKind::Comment,
                CommentBody::parse(&body)?,
                None,
                self.writer(),
            )
            .await?;
        self.drafted.fetch_add(1, Ordering::AcqRel);
        let handle = self.names.discussion(&id)?;
        Ok(Reply::text(format!(
            "Drafted a reply in {handle}. It is a draft: the user accepts or dismisses it, and \
             nothing is posted."
        )))
    }

    /// Refuses a draft once the turn has written as many as it may. The two
    /// tools that draft run alone, in order, so the count is exact.
    fn ensure_draft_room(&self) -> Result<()> {
        if self.drafted.load(Ordering::Acquire) >= DRAFTS_PER_TURN {
            return Err(AppError::InvalidInput(format!(
                "This turn has drafted {DRAFTS_PER_TURN} comments, the most one turn writes. Tell \
                 the user what is left to say; they can ask again."
            )));
        }
        Ok(())
    }

    /// Who is writing: the model, in this conversation. The message that
    /// carries the draft is saved after the turn, so it is not named.
    fn writer(&self) -> Writer {
        Writer::Assistant {
            conversation_id: self.conversation_id.clone(),
            message_id: None,
        }
    }

    /// The side, file and lines a call means to comment on: the bracketed
    /// name with lines (`[r2:11-12]`) it was given, or a path and lines.
    fn comment_place(
        &self,
        at: Option<&str>,
        path: Option<&str>,
        side: Option<Side>,
        start: u32,
        end: u32,
    ) -> Result<(Side, RepoPath, LineSpan)> {
        if let Some(at) = at {
            let (name, lines) = split_at(at)?;
            let (first, last) = lines.ok_or_else(|| {
                AppError::InvalidInput(format!(
                    "`at` was `{at}`: give the lines too, like [r2:11-12]."
                ))
            })?;
            return match self.names.version_named(&name)? {
                RevisionFileRef::InSnapshot {
                    snapshot_id,
                    side,
                    path,
                } => {
                    if snapshot_id != self.snapshot.id.as_str() {
                        return Err(AppError::InvalidInput(format!(
                            "{at} names a file of an earlier round. Comments go on the current \
                             round: read the file with review_diff and use the names it gives."
                        )));
                    }
                    let side = match side {
                        RevisionSide::Base => Side::Base,
                        RevisionSide::Head => Side::Head,
                    };
                    Ok((side, RepoPath::parse(&path)?, LineSpan::lines(first, last)?))
                }
                RevisionFileRef::AtCommit { .. } => Err(AppError::InvalidInput(format!(
                    "{at} is a file as one commit held it. Comments go on the review's own \
                     versions: name lines of its base or head version, like [r1:5] or [r2:5]."
                ))),
            };
        }
        let path = path.ok_or_else(|| {
            AppError::InvalidInput(
                "Say where: give `at`, like [r2:11-12], or a `path` with `start_line`.".to_owned(),
            )
        })?;
        if start == 0 {
            return Err(AppError::InvalidInput(
                "Give `start_line`: the first line the comment is about, counting from 1."
                    .to_owned(),
            ));
        }
        let last = if end == 0 { start } else { end };
        Ok((
            side.unwrap_or(Side::Head),
            RepoPath::parse(path)?,
            LineSpan::lines(start, last)?,
        ))
    }
}

/// `[r2:11-12]` as its name and its lines: `("r2", Some((11, 12)))`; `[r2]`
/// has none, and `[r2:11]` is one line.
fn split_at(at: &str) -> Result<(String, Option<(u32, u32)>)> {
    let bare = at.trim().trim_start_matches('[').trim_end_matches(']');
    let (name, lines) = match bare.split_once(':') {
        Some((name, lines)) => (name, Some(lines)),
        None => (bare, None),
    };
    let lines = lines
        .map(|lines| -> Result<(u32, u32)> {
            let unreadable = || {
                AppError::InvalidInput(format!(
                    "`at` was `{at}`: the lines should read like 11-12, or 11 for one line."
                ))
            };
            let (first, last) = match lines.split_once(['-', '–']) {
                Some((first, last)) => (first, last),
                None => (lines, lines),
            };
            Ok((
                first.trim().parse().map_err(|_| unreadable())?,
                last.trim().parse().map_err(|_| unreadable())?,
            ))
        })
        .transpose()?;
    Ok((name.trim().to_owned(), lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_a_comment_goes_is_read_from_a_name_with_lines() {
        assert_eq!(
            split_at("[r2:11-12]").unwrap(),
            ("r2".to_owned(), Some((11, 12)))
        );
        assert_eq!(
            split_at("r2:11").unwrap(),
            ("r2".to_owned(), Some((11, 11)))
        );
        assert_eq!(
            split_at(" [r2:3–5] ").unwrap(),
            ("r2".to_owned(), Some((3, 5)))
        );
        assert_eq!(split_at("[r2]").unwrap(), ("r2".to_owned(), None));
        assert!(split_at("[r2:x-y]").is_err());
    }
}
