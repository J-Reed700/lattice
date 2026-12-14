use std::sync::Arc;

use async_trait::async_trait;
use lattice_core::shared::edits::{
    Change, ContentKind, EditRegistry, Editability, FieldProblem, FieldSpec, Loaded, TextFormat,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::{Reading, WriteTx};
use serde_json::{json, Value};

use super::keys;
use crate::recall::study_repository;

pub(crate) struct DeckKind;

pub(crate) fn register(registry: &mut EditRegistry) -> Result<()> {
    registry.add_kind(Arc::new(DeckKind))
}

#[async_trait]
impl ContentKind for DeckKind {
    fn name(&self) -> &'static str {
        keys::DECK
    }

    fn affects(&self) -> &'static [&'static str] {
        &[keys::affected::DECKS, keys::affected::RECALL]
    }

    async fn load(&self, unit: &mut Reading<'_>, key: &str) -> Result<Option<Loaded>> {
        let Some(deck) = study_repository::deck_metadata(unit, key).await? else {
            return Ok(None);
        };
        let form = vec![
            FieldSpec::Text {
                path: "/title".into(),
                label: "Deck title".into(),
                format: TextFormat::Line,
                required: true,
            },
            FieldSpec::Text {
                path: "/focus".into(),
                label: "Topic or section".into(),
                format: TextFormat::Line,
                required: false,
            },
            FieldSpec::Text {
                path: "/studyGoal".into(),
                label: "Learning goal".into(),
                format: TextFormat::Plain,
                required: false,
            },
        ];
        let document = json!({
            "title": deck.title,
            "focus": deck.focus,
            "studyGoal": deck.study_goal,
        });
        Ok(Some(Loaded {
            label: format!("Deck: {}", deck.title),
            scope: keys::study_scope(key),
            editability: Editability::Editable,
            form,
            document,
            notes: Vec::new(),
        }))
    }

    async fn check(
        &self,
        _unit: &mut Reading<'_>,
        _key: &str,
        _before: &Value,
        after: &Value,
    ) -> Result<Vec<FieldProblem>> {
        let title = after.get("title").and_then(Value::as_str).unwrap_or("");
        if title.trim().is_empty() {
            return Ok(vec![FieldProblem {
                path: Some("/title".into()),
                message: "Deck title must not be empty.".into(),
            }]);
        }
        Ok(Vec::new())
    }

    async fn store(&self, tx: &mut WriteTx, change: &Change<'_>) -> Result<()> {
        let title = change
            .after
            .get("title")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::InvalidInput("Deck title must be a string.".into()))?
            .trim();
        if title.is_empty() {
            return Err(AppError::InvalidInput(
                "Deck title must not be empty.".into(),
            ));
        }
        let focus = change
            .after
            .get("focus")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::InvalidInput("Deck focus must be a string.".into()))?
            .trim();
        let study_goal = change
            .after
            .get("studyGoal")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::InvalidInput("Deck learning goal must be a string.".into()))?
            .trim();
        study_repository::write_deck_metadata(tx, &change.content.key, title, focus, study_goal)
            .await
    }
}
