//! What a course's depth means. A depth sizes the course's outline, sets how
//! much reference material each subtopic gathers, sets how much answer the
//! outline needs, and is told to a model in words. Every reader asks
//! [`DepthPolicy`]; no other code decides what a depth implies.

use crate::dto::LearningCourseDepth;
use serde::Serialize;
use std::ops::RangeInclusive;

/// The tokens an outline spends on one lesson: its title, objective, minutes
/// and citation.
const OUTLINE_LESSON_TOKENS: usize = 240;

/// The tokens an outline spends apart from its lessons: each module's title,
/// summary, outcomes and project milestone, and the structure around them.
const OUTLINE_FRAME_TOKENS: usize = 1600;

/// The answer reserved for the outline of a course with no depth. It is fixed
/// rather than derived from the course's ranges, which are as wide as the widest
/// depth's: deriving it would reserve over ten thousand tokens and raise the
/// window every such course's outline needs.
const UNDEPTHED_OUTLINE_OUTPUT_TOKENS: usize = 4000;

/// A focused course is the smallest: a few modules of a few lessons, and one
/// reference page for each subtopic.
const FOCUSED: DepthPolicy = DepthPolicy::sized(
    2..=3,
    2..=3,
    1,
    "A focused course: every module stays on the learner's stated goal, and still teaches why each target skill works and the mistakes learners most often make with it.",
);

/// A full course has more modules and lessons than a focused one, and two
/// reference pages for each subtopic.
const COURSE: DepthPolicy = DepthPolicy::sized(
    4..=6,
    3..=5,
    2,
    "A full course: it builds from the core ideas into how they work in practice, the trade-offs between alternatives and the hard cases, across its later modules.",
);

/// A deep dive is the largest: the most modules of the most lessons, and three
/// reference pages for each subtopic.
const DEEP_DIVE: DepthPolicy = DepthPolicy::sized(
    6..=10,
    4..=6,
    3,
    "A deep-dive course: it goes into what the core ideas rest on (why they work or hold, and the steps, causes or evidence beneath them), the trade-offs between alternatives, the conditions under which they stop holding and the hard cases, and does not leave that depth to a later course.",
);

/// The policy of a course with no depth: two to six modules of two to six
/// lessons, one reference page for each subtopic, and a depth that is never
/// described to a model.
const UNDEPTHED: DepthPolicy = DepthPolicy {
    modules: 2..=6,
    lessons_per_module: 2..=6,
    references_per_subtopic: 1,
    outline_output_tokens: UNDEPTHED_OUTLINE_OUTPUT_TOKENS,
    guidance: None,
};

/// What a depth implies for planning, drafting and teaching a course.
pub(crate) struct DepthPolicy {
    modules: RangeInclusive<usize>,
    lessons_per_module: RangeInclusive<usize>,
    references_per_subtopic: usize,
    outline_output_tokens: usize,
    guidance: Option<&'static str>,
}

impl DepthPolicy {
    /// The policy of a course of `depth`.
    ///
    /// A course with no depth is stored data: a course saved before courses
    /// kept their depth, or an outline request that omits it. Its policy is the
    /// behaviour those courses had, so they keep working as they were made.
    pub(crate) fn of(depth: Option<LearningCourseDepth>) -> &'static Self {
        match depth {
            Some(LearningCourseDepth::Focused) => &FOCUSED,
            Some(LearningCourseDepth::Course) => &COURSE,
            Some(LearningCourseDepth::DeepDive) => &DEEP_DIVE,
            None => &UNDEPTHED,
        }
    }

    /// A policy whose outline budget follows from its ranges: the lessons of
    /// the largest outline it allows, and the outline's frame.
    const fn sized(
        modules: RangeInclusive<usize>,
        lessons_per_module: RangeInclusive<usize>,
        references_per_subtopic: usize,
        guidance: &'static str,
    ) -> Self {
        let outline_output_tokens =
            *modules.end() * *lessons_per_module.end() * OUTLINE_LESSON_TOKENS
                + OUTLINE_FRAME_TOKENS;
        Self {
            modules,
            lessons_per_module,
            references_per_subtopic,
            outline_output_tokens,
            guidance: Some(guidance),
        }
    }

    /// How many modules the course's outline has.
    pub(crate) fn modules(&self) -> RangeInclusive<usize> {
        self.modules.clone()
    }

    /// How many lessons each module of the course's outline has.
    pub(crate) fn lessons_per_module(&self) -> RangeInclusive<usize> {
        self.lessons_per_module.clone()
    }

    /// How many lessons the course's outline has in all: every module at its
    /// fewest lessons to every module at its most.
    fn lessons_in_course(&self) -> RangeInclusive<usize> {
        self.modules.start() * self.lessons_per_module.start()
            ..=self.modules.end() * self.lessons_per_module.end()
    }

    /// How many reference pages are gathered for each subtopic of the course.
    pub(crate) fn references_per_subtopic(&self) -> usize {
        self.references_per_subtopic
    }

    /// The answer, in tokens, the course's outline is asked to fit in.
    pub(crate) fn outline_output_tokens(&self) -> usize {
        self.outline_output_tokens
    }

    /// The course's depth in words any prompt can send, or `None` for a course
    /// whose depth is not described.
    pub(crate) fn guidance(&self) -> Option<&'static str> {
        self.guidance
    }
}

/// A count from its fewest to its most.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct LearningCountRangeDto {
    pub min: usize,
    pub max: usize,
}

impl From<RangeInclusive<usize>> for LearningCountRangeDto {
    fn from(range: RangeInclusive<usize>) -> Self {
        Self {
            min: *range.start(),
            max: *range.end(),
        }
    }
}

/// How many modules a course of one depth has, and how many lessons across
/// them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LearningCourseDepthSizeDto {
    pub depth: LearningCourseDepth,
    pub modules: LearningCountRangeDto,
    pub lessons: LearningCountRangeDto,
}

/// The size of a course of each depth, shallowest first, for a client that
/// offers the depths.
pub fn course_depth_sizes() -> Vec<LearningCourseDepthSizeDto> {
    LearningCourseDepth::ALL
        .into_iter()
        .map(|depth| {
            let policy = DepthPolicy::of(Some(depth));
            LearningCourseDepthSizeDto {
                depth,
                modules: policy.modules().into(),
                lessons: policy.lessons_in_course().into(),
            }
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests;
