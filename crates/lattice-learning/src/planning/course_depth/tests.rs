//! What each depth means, pinned field by field, and the check a prompt that
//! sends a course's depth uses to show it sends the depth in words.
use super::{course_depth_sizes, DepthPolicy};
use crate::dto::LearningCourseDepth;
use serde_json::Value;
use std::ops::RangeInclusive;

/// Every depth a course can have, and none.
pub(crate) fn every_depth() -> [Option<LearningCourseDepth>; 4] {
    [
        Some(LearningCourseDepth::Focused),
        Some(LearningCourseDepth::Course),
        Some(LearningCourseDepth::DeepDive),
        None,
    ]
}

/// Panics unless `told` is the guidance of `depth`: the words of its policy,
/// `null` for a course with no depth, and never the depth's serialized name.
#[track_caller]
pub(crate) fn assert_told_as_guidance(told: &Value, depth: Option<LearningCourseDepth>) {
    match DepthPolicy::of(depth).guidance() {
        Some(guidance) => assert_eq!(told, &Value::from(guidance), "depth {depth:?}"),
        None => assert_eq!(told, &Value::Null, "depth {depth:?}"),
    }
    if let Some(depth) = depth {
        assert_ne!(
            told,
            &Value::from(depth.as_str()),
            "a prompt sends the depth in words, not its serialized name"
        );
    }
}

struct Expected {
    depth: Option<LearningCourseDepth>,
    modules: RangeInclusive<usize>,
    lessons_per_module: RangeInclusive<usize>,
    references_per_subtopic: usize,
    outline_output_tokens: usize,
    described: bool,
}

fn expected() -> Vec<Expected> {
    vec![
        Expected {
            depth: Some(LearningCourseDepth::Focused),
            modules: 2..=3,
            lessons_per_module: 2..=3,
            references_per_subtopic: 1,
            outline_output_tokens: 3 * 3 * 240 + 1600,
            described: true,
        },
        Expected {
            depth: Some(LearningCourseDepth::Course),
            modules: 4..=6,
            lessons_per_module: 3..=5,
            references_per_subtopic: 2,
            outline_output_tokens: 6 * 5 * 240 + 1600,
            described: true,
        },
        Expected {
            depth: Some(LearningCourseDepth::DeepDive),
            modules: 6..=10,
            lessons_per_module: 4..=6,
            references_per_subtopic: 3,
            outline_output_tokens: 10 * 6 * 240 + 1600,
            described: true,
        },
        Expected {
            depth: None,
            modules: 2..=6,
            lessons_per_module: 2..=6,
            references_per_subtopic: 1,
            outline_output_tokens: 4000,
            described: false,
        },
    ]
}

#[test]
fn each_depth_and_none_has_its_own_ranges_references_budget_and_guidance() {
    for expected in expected() {
        let policy = DepthPolicy::of(expected.depth);
        let depth = expected.depth;
        assert_eq!(policy.modules(), expected.modules, "{depth:?} modules");
        assert_eq!(
            policy.lessons_per_module(),
            expected.lessons_per_module,
            "{depth:?} lessons per module"
        );
        assert_eq!(
            policy.references_per_subtopic(),
            expected.references_per_subtopic,
            "{depth:?} references per subtopic"
        );
        assert_eq!(
            policy.outline_output_tokens(),
            expected.outline_output_tokens,
            "{depth:?} outline output tokens"
        );
        assert_eq!(
            policy.guidance().is_some(),
            expected.described,
            "{depth:?} guidance"
        );
    }
}

#[test]
fn every_depth_is_pinned_by_the_table() {
    let pinned: Vec<_> = expected().into_iter().map(|row| row.depth).collect();
    for depth in every_depth() {
        assert!(pinned.contains(&depth), "{depth:?} has no row");
    }
    for depth in LearningCourseDepth::ALL {
        assert!(
            every_depth().contains(&Some(depth)),
            "{depth:?} is missing from every_depth"
        );
    }
}

#[test]
fn a_depths_outline_budget_follows_from_its_own_ranges() {
    for depth in LearningCourseDepth::ALL {
        let policy = DepthPolicy::of(Some(depth));
        let largest_outline_lessons = policy.modules().end() * policy.lessons_per_module().end();
        assert_eq!(
            policy.outline_output_tokens(),
            largest_outline_lessons * super::OUTLINE_LESSON_TOKENS + super::OUTLINE_FRAME_TOKENS,
            "{depth:?}"
        );
    }
}

#[test]
fn a_deeper_course_gets_a_bigger_outline_and_more_references() {
    let focused = DepthPolicy::of(Some(LearningCourseDepth::Focused));
    let course = DepthPolicy::of(Some(LearningCourseDepth::Course));
    let deep = DepthPolicy::of(Some(LearningCourseDepth::DeepDive));
    assert!(focused.outline_output_tokens() < course.outline_output_tokens());
    assert!(course.outline_output_tokens() < deep.outline_output_tokens());
    assert!(focused.references_per_subtopic() < course.references_per_subtopic());
    assert!(course.references_per_subtopic() < deep.references_per_subtopic());
}

#[test]
fn each_depths_guidance_is_words_of_its_own_and_names_no_subject() {
    let guidance: Vec<&str> = LearningCourseDepth::ALL
        .into_iter()
        .map(|depth| DepthPolicy::of(Some(depth)).guidance().unwrap())
        .collect();
    for (at, words) in guidance.iter().enumerate() {
        assert!(!words.trim().is_empty());
        assert!(
            guidance[at + 1..].iter().all(|other| other != words),
            "two depths share their guidance: {words}"
        );
        crate::tests::assert_subject_neutral(words);
    }
}

#[test]
fn the_published_sizes_hold_one_entry_for_each_depth_shallowest_first_and_each_is_its_policy() {
    let sizes = course_depth_sizes();
    let depths: Vec<_> = sizes.iter().map(|size| size.depth).collect();
    assert_eq!(depths, LearningCourseDepth::ALL);
    for size in &sizes {
        let policy = DepthPolicy::of(Some(size.depth));
        let (modules, lessons) = (policy.modules(), policy.lessons_per_module());
        let depth = size.depth;
        assert_eq!(
            (size.modules.min, size.modules.max),
            (*modules.start(), *modules.end()),
            "{depth:?} modules"
        );
        assert_eq!(
            (size.lessons.min, size.lessons.max),
            (
                modules.start() * lessons.start(),
                modules.end() * lessons.end()
            ),
            "{depth:?} lessons across the course"
        );
    }
}

#[test]
fn the_published_sizes_give_each_depth_its_module_and_whole_course_lesson_counts() {
    let published: Vec<_> = course_depth_sizes()
        .into_iter()
        .map(|size| {
            (
                size.depth,
                (size.modules.min, size.modules.max),
                (size.lessons.min, size.lessons.max),
            )
        })
        .collect();
    assert_eq!(
        published,
        [
            (LearningCourseDepth::Focused, (2, 3), (4, 9)),
            (LearningCourseDepth::Course, (4, 6), (12, 30)),
            (LearningCourseDepth::DeepDive, (6, 10), (24, 60)),
        ]
    );
}

#[test]
fn a_published_size_is_written_as_the_client_reads_it() {
    let sizes = course_depth_sizes();
    assert_eq!(
        serde_json::to_value(&sizes[1]).unwrap(),
        serde_json::json!({
            "depth": "course",
            "modules": {"min": 4, "max": 6},
            "lessons": {"min": 12, "max": 30}
        })
    );
}
