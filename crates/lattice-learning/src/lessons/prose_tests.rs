use super::prose_without_fences;

#[test]
fn drops_fenced_blocks_and_keeps_prose() {
    let text = "Whisk the eggs.\n```text\n3 eggs\n```\nFold in the flour.\n";
    let prose = prose_without_fences(text);
    assert!(prose.contains("Whisk the eggs."));
    assert!(prose.contains("Fold in the flour."));
    assert!(!prose.contains("3 eggs"));
}

#[test]
fn text_without_fences_is_unchanged() {
    let text = "The Treaty of Westphalia ended the war.";
    assert_eq!(prose_without_fences(text), text);
}
