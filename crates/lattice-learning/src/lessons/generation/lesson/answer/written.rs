//! The teaching the first stage wrote, as the later stages are shown it.

use lattice_core::application::ports::LLMPort;
use lattice_core::application::services::model_contract::shown::Told;
use lattice_core::shared::error::Result;
use lattice_core::shared::hash::sha256_hex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// What ends a body the window could not hold whole, so a later stage does not
/// read it as the whole.
pub(super) const CUT_MARKER: &str = " […]";

/// One written section as the later stages read it: its kind and title always,
/// its body as far as the window holds it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct WrittenSection {
    kind: Told<String>,
    title: Told<String>,
    body: Told<String>,
    /// The tokens `body` takes when shown.
    tokens: usize,
}

/// The sections of the teaching the first stage wrote, in teaching order. A
/// window that cannot hold them whole shortens every body evenly, ends each
/// shortened body with a marker and drops no section.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct WrittenTeaching {
    sections: Vec<WrittenSection>,
    /// The tokens the marker of a shortened body takes when shown.
    marker_tokens: usize,
}

/// A saved block, as far as the later stages read it.
#[derive(Deserialize)]
struct Block {
    kind: String,
    title: String,
    body: String,
}

impl WrittenTeaching {
    /// What a later stage is told of [`CUT_MARKER`]: a body that ends in it is
    /// only the opening of its section.
    pub(super) fn marker_note() -> String {
        format!(
            "A body that ends in \"{}\" was shortened to fit the window: its section says more than is shown here.",
            CUT_MARKER.trim_start()
        )
    }

    /// The teaching the saved `blocks` hold, each body measured by `llm`.
    pub(super) fn of(llm: &dyn LLMPort, blocks: &[Value]) -> Result<Self> {
        let sections = blocks
            .iter()
            .map(|saved| {
                let block = Block::deserialize(saved)?;
                Ok(WrittenSection {
                    tokens: llm.count_tokens(&block.body),
                    kind: Told(block.kind),
                    title: Told(block.title),
                    body: Told(block.body),
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            sections,
            marker_tokens: llm.count_tokens(CUT_MARKER),
        })
    }

    /// A digest of the teaching as [`view`](Self::view) shows it: the same teaching, the same digest.
    pub(super) fn digest(&self) -> String {
        sha256_hex(self.view().to_string())
    }

    /// What the request says of the teaching: each section's kind, title and body,
    /// and nothing of its citations or rubric.
    pub(super) fn view(&self) -> Value {
        Value::Array(
            self.sections
                .iter()
                .map(|section| {
                    json!({"kind": section.kind, "title": section.title, "body": section.body})
                })
                .collect(),
        )
    }

    /// The teaching with its bodies, each shortened one with its marker,
    /// together holding at most `room` tokens. A body shorter than its even
    /// share stays whole and leaves its remainder to the longer ones. A room
    /// too small for the markers still shows them.
    pub(super) fn within(&self, room: usize) -> Self {
        let level = self.level(room);
        Self {
            sections: self
                .sections
                .iter()
                .map(|section| section.cut_to(level, self.marker_tokens))
                .collect(),
            marker_tokens: self.marker_tokens,
        }
    }

    /// The most tokens one body may keep for all bodies to hold `room`.
    fn level(&self, room: usize) -> usize {
        let mut costs: Vec<usize> = self.sections.iter().map(|section| section.tokens).collect();
        costs.sort_unstable();
        let mut left = room;
        for (at, cost) in costs.iter().enumerate() {
            let share = left / costs.len().saturating_sub(at).max(1);
            if *cost > share {
                return share;
            }
            left = left.saturating_sub(*cost);
        }
        usize::MAX
    }
}

impl WrittenSection {
    /// The section shown in `level` tokens: whole when it fits, else the words
    /// of its opening that `level` holds beside the marker, which takes
    /// `marker_tokens`. A level too small for the marker shows the marker
    /// alone, so a shortened body never reads as whole.
    fn cut_to(&self, level: usize, marker_tokens: usize) -> Self {
        if self.tokens <= level {
            return self.clone();
        }
        let room = level.saturating_sub(marker_tokens);
        let chars = self.body.0.chars().count().saturating_mul(room) / self.tokens;
        Self {
            body: Told(
                format!("{}{CUT_MARKER}", whole_words(&self.body.0, chars))
                    .trim_start()
                    .to_owned(),
            ),
            tokens: level.max(marker_tokens),
            ..self.clone()
        }
    }
}

/// The opening of `text` within `chars` characters that ends at a word's end.
/// An opening with no space in it, as in a script written without spaces
/// between words or a long run of code, ends at its last character instead.
fn whole_words(text: &str, chars: usize) -> &str {
    let end = text
        .char_indices()
        .nth(chars)
        .map_or(text.len(), |(at, _)| at);
    let (head, rest) = text.split_at(end);
    if rest.is_empty() || rest.starts_with(char::is_whitespace) {
        head.trim_end()
    } else {
        head.rsplit_once(char::is_whitespace)
            .map_or(head, |(words, _)| words.trim_end())
    }
}
