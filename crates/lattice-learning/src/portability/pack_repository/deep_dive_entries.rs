//! The deep dives a course has saved, one pack entry for the course. The
//! entry holds only what was saved, never which sections can take one, so the
//! rule for that can change without making a pack unreadable. Its rows are
//! written last: a deep dive is valid for the section as the importing
//! computer verifies it, which needs the lesson's claim reviews already in.
use super::{
    entries::{decode, ExportScope, ImportScope, SectionRows},
    export::entry,
    invalid,
    remap::{remap, remap_refs},
};
use crate::{
    dto::{LearningDeepDiveDto, LearningProgramDto},
    lessons::ready_lesson::{deepening::ensure_deepenable, lesson_in},
    pack::{
        sections::{PackSection, DEEP_DIVES_ENTRY},
        DecodedLearningPack, LearningPackEntry, LearningPackEntryKind,
    },
    repository::deep_dives::put_current_in,
};
use async_trait::async_trait;
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::WriteTx;
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;
use std::collections::HashSet;

/// A deep dive saved for one section of one of the course's lessons.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackedDeepDive {
    lesson_id: String,
    section_index: u32,
    deep_dive: LearningDeepDiveDto,
}

pub(super) struct DeepDives;
pub(super) const DEEP_DIVES: DeepDives = DeepDives;

/// The deep dives of the program, as its lessons carry them.
fn saved(program: &LearningProgramDto) -> Vec<PackedDeepDive> {
    program
        .modules
        .iter()
        .flat_map(|module| &module.lessons)
        .flat_map(|lesson| {
            lesson.deep_dives.iter().map(|saved| PackedDeepDive {
                lesson_id: lesson.id.clone(),
                section_index: saved.section_index,
                deep_dive: saved.deep_dive.clone(),
            })
        })
        .collect()
}

/// The deep dives the pack carries: a pack of this version always has the entry.
fn saved_in(pack: &DecodedLearningPack) -> Result<Vec<PackedDeepDive>> {
    decode(pack, DEEP_DIVES_ENTRY)?.ok_or_else(|| invalid("Pack is missing its deep dives."))
}

#[async_trait]
impl SectionRows for DeepDives {
    fn section(&self) -> PackSection {
        PackSection::DeepDives
    }

    async fn encode(
        &self,
        _connection: &mut SqliteConnection,
        scope: &ExportScope<'_>,
    ) -> Result<Vec<LearningPackEntry>> {
        Ok(vec![entry(
            DEEP_DIVES_ENTRY,
            LearningPackEntryKind::Curriculum,
            &saved(scope.program),
        )?])
    }

    /// Refuses a deep dive on a lesson or section that cannot take one, a
    /// section with two, and one that cites a source the pack lacks.
    fn check(
        &self,
        pack: &DecodedLearningPack,
        program: &LearningProgramDto,
    ) -> Result<Vec<String>> {
        let sources: HashSet<&str> = program.sources.iter().map(|s| s.id.as_str()).collect();
        let mut deepened = HashSet::new();
        for packed in saved_in(pack)? {
            let (_, lesson) = lesson_in(program, &packed.lesson_id)
                .ok_or_else(|| invalid("Pack deep dive is on a lesson the pack lacks."))?;
            let takes_one = usize::try_from(packed.section_index)
                .ok()
                .and_then(|index| lesson.blocks.get(index))
                .is_some_and(|block| {
                    ensure_deepenable(program.summary.status, lesson.preparation, &block.kind)
                        .is_ok()
                });
            if !takes_one {
                return Err(invalid(
                    "Pack lesson deep dive is on a section that cannot take one.",
                ));
            }
            if !deepened.insert((packed.lesson_id, packed.section_index)) {
                return Err(invalid("Pack lesson has duplicate deep dive sections."));
            }
            if packed
                .deep_dive
                .source_ids
                .iter()
                .any(|id| !sources.contains(id.as_str()))
            {
                return Err(invalid(
                    "Pack lesson deep dive refers to an unknown source version.",
                ));
            }
        }
        Ok(Vec::new())
    }

    async fn insert(&self, tx: &mut WriteTx, scope: &ImportScope<'_>) -> Result<()> {
        for mut packed in saved_in(scope.pack)? {
            remap_refs(scope.ids, &mut packed.deep_dive.source_ids);
            put_current_in(
                tx,
                &remap(scope.ids, &packed.lesson_id),
                packed.section_index,
                &packed.deep_dive,
            )
            .await?;
        }
        Ok(())
    }
}
