//! A long text that a tool shows in stretches, and the call that reads on
//! from where one stops. Where a stretch starts and stops is the app's own: a
//! result carries it in the call that reads on, and the model never writes
//! one. It is a byte of the text, the unit the course index places a source's
//! passages in, so a read of a source and a search of it name a passage's
//! place the same way.

use lattice_core::application::services::tool_handles::{Resume, SourceResult};
use lattice_core::shared::error::{AppError, Result};
use serde_json::{Map, Value};

/// The argument of a read that says where it starts.
const OFFSET: &str = "offset";

/// Room a stretch of text leaves for the note that closes it and for the line
/// the turn adds to say how to read on.
const CLOSING_CHARS: usize = 200;

/// The call that reads `tool` on from place `at`. `named` holds each
/// parameter that says what is read, with the bracketed name the model was
/// shown for it.
pub(super) fn reading_on(tool: &str, named: &[(&str, &str)], at: usize) -> Resume {
    let mut arguments = Map::new();
    for (parameter, name) in named {
        arguments.insert((*parameter).to_owned(), Value::String((*name).to_owned()));
    }
    arguments.insert(OFFSET.to_owned(), Value::from(at));
    Resume {
        tool: tool.to_owned(),
        arguments: Value::Object(arguments),
    }
}

/// The place a read starts at: the offset of the call a result carried, or
/// the start of the text for a first read.
pub(super) fn starts_at(arguments: &Value) -> Result<usize> {
    match arguments.get(OFFSET) {
        None => Ok(0),
        Some(offset) => serde_json::from_value::<usize>(offset.clone()).map_err(|_| {
            AppError::InvalidInput(format!(
                "A read's `{OFFSET}` was `{offset}`, which is no place in the text. \
                 Read on with read_more."
            ))
        }),
    }
}

/// The place of the character that byte `offset` of `text` falls in, or the
/// end of the text for an offset past it. Every place a stretch gives is a
/// character's, so only a text that changed since the read that stopped
/// there can hold an offset inside a character or past its end.
fn char_start(text: &str, offset: usize) -> usize {
    let mut at = offset.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// The characters of a text from one place to another.
pub(super) struct Stretch<'t> {
    /// The whole text the stretch is of.
    whole: &'t str,
    /// The byte of `whole` the stretch starts at.
    start: usize,
    /// The byte of `whole` just after the stretch.
    end: usize,
}

impl<'t> Stretch<'t> {
    /// The `room` characters of `text` from place `offset`, fewer at its end.
    /// A stretch has at least one character when the text goes on, so that
    /// reading on always gets somewhere.
    pub(super) fn of(text: &'t str, offset: usize, room: usize) -> Self {
        let start = char_start(text, offset);
        let rest = &text[start..];
        let length = rest
            .char_indices()
            .nth(room.max(1))
            .map_or(rest.len(), |(at, _)| at);
        Self {
            whole: text,
            start,
            end: start + length,
        }
    }

    /// What is left of `text` from place `offset` when `max_chars` holds it,
    /// else as much as leaves room for the closing note and the line that
    /// says how to read on. A text read whole from its start has neither.
    pub(super) fn fitting(text: &'t str, offset: usize, max_chars: usize) -> Self {
        let start = char_start(text, offset);
        let left = text[start..].chars().count();
        let closing = if offset == 0 { 0 } else { CLOSING_CHARS };
        let room = if left + closing <= max_chars {
            left
        } else {
            max_chars.saturating_sub(CLOSING_CHARS)
        };
        Self::of(text, start, room)
    }

    /// The stretch's own text.
    pub(super) fn text(&self) -> &'t str {
        let whole: &'t str = self.whole;
        &whole[self.start..self.end]
    }

    /// The places the stretch is: from where it starts to where it ends.
    pub(super) fn span(&self) -> (usize, usize) {
        (self.start, self.end)
    }

    /// Where the next stretch starts, when the text goes on.
    pub(super) fn next(&self) -> Option<usize> {
        (self.end < self.whole.len()).then_some(self.end)
    }

    /// The note that says which characters of the text this stretch is, and
    /// that it is the end of `what` when it reaches it. It counts characters,
    /// as the model's room is counted; the places the app keeps stay its own.
    pub(super) fn note(&self, what: &str) -> String {
        let start = self.whole[..self.start].chars().count();
        let end = start + self.text().chars().count();
        let total = end + self.whole[self.end..].chars().count();
        if self.next().is_some() {
            format!("Characters {start} to {end} of {total}.")
        } else {
            format!("Characters {start} to {end} of {total}: the end of this {what}.")
        }
    }

    /// A tool's result that is this stretch of `what`: the text alone when it
    /// is all there is, else closed by its note and carrying the call that
    /// reads on from where it stops, which `read_on` makes from that place.
    pub(super) fn into_data(
        self,
        what: &str,
        read_on: impl FnOnce(usize) -> Result<Resume>,
    ) -> Result<Value> {
        if self.start == 0 && self.next().is_none() {
            return SourceResult::text(self.text().to_owned(), None).into_data();
        }
        let resume = self.next().map(read_on).transpose()?;
        let text = format!("{}\n[{}]", self.text(), self.note(what));
        SourceResult::text(text, resume).into_data()
    }
}
