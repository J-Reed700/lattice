//! Which sections of a ready lesson can take a deep dive, and what a deep dive
//! is written from. The course's listing of the sections that can take one and
//! deepening a section both keep to this rule.

use super::{ensure_ready, readable};
use crate::dto::{LearningBlockDto, LearningBlockKind, LearningPreparation, LearningProgramStatus};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::hash::sha256_hex;

/// What the readiness errors name when a deep dive is refused: completes
/// "Accept this course before {}." and "Prepare the lesson before {}.".
pub(crate) const DEEPENING: &str = "deepening a section";

/// The hash of a section's title and verified text: what a deep dive is
/// written from. The title's length leads, so a title and a text never hash as
/// another title and text that join into the same characters.
pub(crate) fn section_sha256(title: &str, verified_text: &str) -> String {
    sha256_hex(format!("{}\n{title}\n{verified_text}", title.len()))
}

/// Refuses a section of kind `kind` when where its course and lesson stand,
/// or its kind, rule a deep dive out: only the explaining sections of a
/// prepared lesson in an accepted course can take one. The part of the rule
/// that does not read the section's text, which a course arriving in a pack is
/// held to before its text is verified.
pub(crate) fn ensure_deepenable(
    status: LearningProgramStatus,
    preparation: LearningPreparation,
    kind: &LearningBlockKind,
) -> Result<()> {
    ensure_ready(status, preparation, DEEPENING)?;
    if kind.explains() {
        Ok(())
    } else {
        Err(AppError::InvalidInput(
            "Only a section that explains an idea can be deepened.".into(),
        ))
    }
}

/// `verified`, the verified text of a section of kind `kind`, when the section
/// can take a deep dive now: it passes [`ensure_deepenable`] and has text to
/// deepen. The one rule of which sections can.
pub(crate) fn deepenable_text<'a>(
    status: LearningProgramStatus,
    preparation: LearningPreparation,
    kind: &LearningBlockKind,
    verified: &'a str,
) -> Result<&'a str> {
    ensure_deepenable(status, preparation, kind)?;
    // Only verified text is deepened, so a deep dive never elaborates a claim
    // the lesson left unsupported or retracted.
    readable(verified).ok_or_else(|| {
        AppError::InvalidInput("This section has no verified text to deepen.".into())
    })
}

/// The indices of the sections of `blocks`, whose verified text is
/// `verified`, one for each, that can take a deep dive now.
pub(crate) fn deepenable(
    status: LearningProgramStatus,
    preparation: LearningPreparation,
    blocks: &[LearningBlockDto],
    verified: &[String],
) -> Result<Vec<u32>> {
    blocks
        .iter()
        .zip(verified)
        .enumerate()
        .filter(|(_, (block, text))| {
            deepenable_text(status, preparation, &block.kind, text).is_ok()
        })
        .map(|(index, _)| {
            u32::try_from(index).map_err(|_| AppError::Database("Too many lesson sections".into()))
        })
        .collect()
}
