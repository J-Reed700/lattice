//! What the writer's stages are shown: the lesson's brief, its sources by
//! handle, the topics they cover and, after the first stage, the teaching it
//! wrote.

use super::super::prompt::{Brief, LessonPrompt};
use super::draft::quotes_of;
use super::written::WrittenTeaching;
use crate::dto::LearningSourceDto;
use crate::lessons::shape::{self, Lengths};
use lattice_core::application::ports::LLMPort;
use lattice_core::application::services::model_contract::shown::{
    Drawn, Internal, Kind, Showing, Told,
};
use lattice_core::application::services::model_contract::ContractId;
use lattice_core::shared::error::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// What follow-up authoring stages (`LessonClosingWriter` and `LessonQuestionsWriter`) see:
/// the same base task as Stage 1 plus the authored `writtenTeaching` and the note on its shortened bodies.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct FollowupInput {
    pub(super) base: Input,
    pub(super) written_teaching: WrittenTeaching,
}

impl FollowupInput {
    /// The request after `teaching`, the saved blocks Stage 1 wrote for `base`.
    pub(super) fn of(llm: &dyn LLMPort, base: &Input, teaching: &[Value]) -> Result<Self> {
        Ok(Self {
            base: base.clone(),
            written_teaching: WrittenTeaching::of(llm, teaching)?,
        })
    }

    /// The checkpoint of the stage `id` of the lesson written from `input_hash`,
    /// for this request: the same teaching gives the same key.
    pub(super) fn key(&self, id: ContractId, input_hash: &str) -> String {
        format!(
            "{input_hash}:{}:{}",
            id.as_str(),
            self.written_teaching.digest()
        )
    }

    /// The request with the written teaching cut to the `room` tokens the window leaves it.
    pub(super) fn within(&self, room: usize) -> Self {
        Self {
            base: self.base.clone(),
            written_teaching: self.written_teaching.within(room),
        }
    }
}

/// A saved source, shown with the sentences of its excerpt.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Source {
    pub(super) id: String,
    pub(super) title: Told<String>,
    pub(super) url: Option<Told<String>>,
    pub(super) excerpt: Told<String>,
}

impl Kind for Source {
    const PREFIX: &'static str = "s";
    const DRAWN: Drawn = Drawn::Name;
    type Ref = String;

    fn reference(&self) -> String {
        self.id.clone()
    }
}

/// A topic of the lesson and the sources whose excerpts cover it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Topic {
    pub(super) topic: Told<String>,
    pub(super) covering: Internal<Vec<String>>,
}

/// What one lesson request says: the lesson's brief, its sources, the topics
/// they cover, the catalog of every reference and the lesson's shape.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Input {
    pub(super) brief: Told<Brief>,
    pub(super) sources: Vec<Source>,
    pub(super) topics: Vec<Topic>,
    pub(super) reference_catalog: Told<Value>,
    pub(super) lesson_shape: Told<Vec<String>>,
    /// The list lengths the answer is held to. The request's words say them from the same shape policy.
    pub(super) lengths: Lengths,
}

impl Input {
    /// The request for `prompt`, whose `sources` are numbered as the prompt numbers them.
    pub(in super::super) fn of(
        prompt: &LessonPrompt,
        sources: &[LearningSourceDto],
        lengths: Lengths,
    ) -> Self {
        let topics = prompt
            .evidence_by_topic
            .iter()
            .map(|covered| Topic {
                topic: Told(covered.topic.clone()),
                covering: Internal::of(
                    covered
                        .covering_source_indexes
                        .iter()
                        .filter_map(|at| sources.get(*at))
                        .map(|source| source.id.clone())
                        .collect(),
                ),
            })
            .collect();
        Self {
            brief: Told(prompt.brief.clone()),
            sources: sources
                .iter()
                .map(|source| Source {
                    id: source.id.clone(),
                    title: Told(source.title.clone()),
                    url: source.url.clone().map(Told),
                    excerpt: Told(source.excerpt.clone()),
                })
                .collect(),
            topics,
            reference_catalog: Told(prompt.reference_catalog.clone()),
            lesson_shape: Told(prompt.lesson_shape.clone()),
            lengths,
        }
    }
}

/// The task every stage is shown: the brief, the sources with their sentences
/// marked by handle, the topics they cover, the catalog, the lesson's shape
/// and the writer's requirements.
pub(super) fn build_base_task(
    input: &Input,
    showing: &mut Showing<'_>,
) -> Result<Map<String, Value>> {
    let sources = showing.show(&input.sources)?;
    let quotes = quotes_of(input);
    let quoted = showing.show(quotes.all())?;
    let mut shown = Vec::with_capacity(input.sources.len());
    for (at, (handle, source)) in sources.iter().enumerate() {
        shown.push(json!({
            "id": handle.written(), "title": source.title, "url": source.url,
            "excerpt": quotes.marked(at as u64, &source.excerpt.0, &quoted)
        }));
    }
    let topics: Vec<Value> = input
        .topics
        .iter()
        .map(|topic| {
            let covering: Vec<String> = topic
                .covering
                .value()
                .iter()
                .filter_map(|id| {
                    sources
                        .iter()
                        .find(|(_, source)| &source.id == id)
                        .map(|(handle, _)| handle.written())
                })
                .collect();
            json!({"topic": topic.topic, "coveringSources": covering})
        })
        .collect();
    let mut task = input.brief.0.fields()?;
    task.insert("sources".into(), Value::Array(shown));
    task.insert("evidenceByTopic".into(), Value::Array(topics));
    task.insert("referenceCatalog".into(), input.reference_catalog.0.clone());
    task.insert(shape::WORDS.into(), json!(input.lesson_shape.0));
    task.insert(
        "requirements".into(),
        super::super::requirements(super::super::Answering::Writer),
    );
    Ok(task)
}

/// The base task with the written teaching a follow-up stage builds on, and what a shortened body of it is.
pub(super) fn followup_task(
    input: &FollowupInput,
    showing: &mut Showing<'_>,
) -> Result<Map<String, Value>> {
    let mut task = build_base_task(&input.base, showing)?;
    task.insert("writtenTeaching".into(), input.written_teaching.view());
    task.insert(
        "writtenTeachingNote".into(),
        json!(WrittenTeaching::marker_note()),
    );
    Ok(task)
}
