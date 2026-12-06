use super::LearningCourseDepth;

#[test]
fn depth_names_are_the_serialized_names() {
    for depth in LearningCourseDepth::ALL {
        assert_eq!(
            serde_json::to_string(&depth).ok(),
            Some(format!("\"{}\"", depth.as_str()))
        );
        assert_eq!(LearningCourseDepth::parse(depth.as_str()), Some(depth));
    }
    assert_eq!(LearningCourseDepth::parse("shallow"), None);
}
