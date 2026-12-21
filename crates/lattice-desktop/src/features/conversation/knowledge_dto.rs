//! User-managed scope and temporal metadata on the existing facts ledger.
use lattice_core::domain::knowledge_command::{
    KnowledgeCommand, KnowledgeCommandError, KnowledgeKind, KnowledgeScope,
};
use serde::{Deserialize, Serialize};
use std::str::FromStr;

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeRequestDto {
    pub conversation_id: String,
    /// list, remember, correct, scope, forget, verify, or dates.
    pub action: String,
    pub item_id: Option<String>,
    /// User-authored evidence for remember/correct, never a generated paraphrase.
    pub text: Option<String>,
    pub scope: Option<String>,
    pub kind: Option<String>,
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
    pub offset: Option<i64>,
}

impl TryFrom<KnowledgeRequestDto> for KnowledgeCommand {
    type Error = KnowledgeCommandError;

    fn try_from(dto: KnowledgeRequestDto) -> Result<Self, Self::Error> {
        let parse_item_id = |value: Option<String>| -> Result<String, KnowledgeCommandError> {
            value
                .map(|id| id.trim().to_owned())
                .filter(|id| !id.is_empty())
                .ok_or(KnowledgeCommandError::MissingField("itemId"))
        };
        let parse_text = |value: Option<String>| -> Result<String, KnowledgeCommandError> {
            value
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty())
                .ok_or(KnowledgeCommandError::MissingField("text"))
        };
        let parse_scope = |value: Option<String>| -> Result<KnowledgeScope, KnowledgeCommandError> {
            match value {
                Some(raw) => KnowledgeScope::from_ipc_str(&raw),
                None => Ok(KnowledgeScope::Conversation),
            }
        };

        match dto.action.trim() {
            "list" => Ok(Self::List {
                conversation_id: dto.conversation_id,
                offset: dto.offset,
            }),
            "remember" => {
                let kind = match dto.kind.as_deref() {
                    Some(raw) => {
                        let parsed = KnowledgeKind::from_str(raw)?;
                        if !parsed.is_user_writable() {
                            return Err(KnowledgeCommandError::UnknownKind(raw.trim().to_owned()));
                        }
                        parsed
                    }
                    None => KnowledgeKind::UserFact,
                };
                Ok(Self::Remember {
                    text: parse_text(dto.text)?,
                    kind,
                    scope: parse_scope(dto.scope)?,
                    valid_from: dto.valid_from,
                    valid_until: dto.valid_until,
                })
            }
            "correct" => Ok(Self::Correct {
                memory_id: parse_item_id(dto.item_id)?,
                text: parse_text(dto.text)?,
                valid_from: dto.valid_from,
                valid_until: dto.valid_until,
            }),
            "scope" => {
                let scope_raw = dto
                    .scope
                    .ok_or(KnowledgeCommandError::MissingField("scope"))?;
                Ok(Self::SetScope {
                    memory_id: parse_item_id(dto.item_id)?,
                    scope: KnowledgeScope::from_ipc_str(&scope_raw)?,
                })
            }
            "forget" => Ok(Self::Forget {
                memory_id: parse_item_id(dto.item_id)?,
            }),
            "verify" => Ok(Self::Verify {
                memory_id: parse_item_id(dto.item_id)?,
            }),
            "dates" => Ok(Self::SetDates {
                memory_id: parse_item_id(dto.item_id)?,
                valid_from: dto.valid_from,
                valid_until: dto.valid_until,
            }),
            other => Err(KnowledgeCommandError::UnknownAction(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeItemDto {
    pub id: String,
    pub conversation_id: String,
    pub conversation_title: String,
    pub label: String,
    pub kind: String,
    pub state: String,
    pub scope: String,
    pub learned_at: String,
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
    pub verified_at: Option<String>,
    pub forgotten: bool,
    pub superseded_by: Option<String>,
    /// Exact original passages, resolved on every read.
    pub evidence: Vec<super::memory_dto::MemoryEvidenceDto>,
    /// Why this item is visible here; not a claim it appeared in the last prompt.
    pub availability_reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeResponseDto {
    pub items: Vec<KnowledgeItemDto>,
    pub has_more: bool,
    /// What this chat's pool is: `space`, `folder` or `course`.
    pub pool: String,
    /// Items supplied in the initial context of the latest completed answer.
    pub last_answer_memory_ids: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knowledge_request_dto_converts_to_typed_knowledge_command() {
        let dto = KnowledgeRequestDto {
            conversation_id: "conv_1".into(),
            action: "remember".into(),
            item_id: None,
            text: Some("  Prefer concise answers  ".into()),
            scope: Some("personal".into()),
            kind: Some("preference".into()),
            valid_from: None,
            valid_until: None,
            offset: None,
        };
        let cmd = KnowledgeCommand::try_from(dto).unwrap();
        assert_eq!(
            cmd,
            KnowledgeCommand::Remember {
                text: "Prefer concise answers".into(),
                kind: KnowledgeKind::Preference,
                scope: KnowledgeScope::Personal,
                valid_from: None,
                valid_until: None,
            }
        );

        let bad = KnowledgeRequestDto {
            conversation_id: "conv_1".into(),
            action: "bogus".into(),
            item_id: None,
            text: None,
            scope: None,
            kind: None,
            valid_from: None,
            valid_until: None,
            offset: None,
        };
        assert!(KnowledgeCommand::try_from(bad).is_err());
    }
}
