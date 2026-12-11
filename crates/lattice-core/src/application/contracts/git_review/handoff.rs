//! Handing a review to an agent: which comments, and the text that carries
//! them (design §10.8).

use serde::{Deserialize, Serialize};

/// Which comments a handoff or an export carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum HandoffScopeDto {
    /// The comments no handoff has carried yet.
    Unsent,
    /// Every comment the user has accepted or written.
    All,
    /// These comments, by id.
    Comments(Vec<String>),
}

/// The message "Send to chat" puts in the composer, and the comments it
/// carries, which the page marks as sent once the message is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HandoffDto {
    pub text: String,
    pub comment_ids: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scope_is_a_word_or_a_list_of_ids() {
        for (scope, wire) in [
            (HandoffScopeDto::Unsent, serde_json::json!("unsent")),
            (HandoffScopeDto::All, serde_json::json!("all")),
            (
                HandoffScopeDto::Comments(vec!["c1".to_owned(), "c2".to_owned()]),
                serde_json::json!({ "comments": ["c1", "c2"] }),
            ),
        ] {
            assert_eq!(serde_json::to_value(&scope).unwrap(), wire);
            assert_eq!(
                serde_json::from_value::<HandoffScopeDto>(wire).unwrap(),
                scope
            );
        }
    }

    #[test]
    fn a_handoff_names_its_comments_in_camel_case() {
        let json = serde_json::to_value(HandoffDto {
            text: "Fix it".to_owned(),
            comment_ids: vec!["c1".to_owned()],
        })
        .unwrap();
        assert_eq!(json["commentIds"], serde_json::json!(["c1"]));
    }
}
