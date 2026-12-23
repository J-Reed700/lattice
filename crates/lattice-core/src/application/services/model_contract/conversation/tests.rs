use super::*;

fn offered() -> Conversation {
    Conversation::asking("When did the bridge open?").with_tools(vec![ToolDefinition {
        name: "web_search".into(),
        description: "Search".into(),
        parameters: serde_json::json!({}),
    }])
}

/// A provider's own default applies until the caller says otherwise, and a
/// choice is sent as written: some providers read a missing one differently.
#[test]
fn no_choice_is_sent_until_one_is_made() {
    let mut conversation = offered();
    assert_eq!(conversation.tool_choice(), None);
    conversation.allow_tools();
    assert_eq!(conversation.tool_choice(), Some(ToolChoice::Auto));
}

#[test]
fn forbidding_the_tools_keeps_them_in_the_prompt() {
    let mut conversation = offered();
    conversation.forbid_tools();
    assert_eq!(conversation.tools().len(), 1);
    assert_eq!(conversation.tool_choice(), Some(ToolChoice::None));
}

#[test]
fn withdrawing_the_tools_leaves_no_choice_that_names_none() {
    let mut conversation = offered();
    conversation.forbid_tools();
    conversation.withdraw_tools();
    assert!(conversation.tools().is_empty());
    assert_eq!(conversation.tool_choice(), None);
}
