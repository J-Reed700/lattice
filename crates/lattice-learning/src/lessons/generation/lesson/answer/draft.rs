use super::input::Input;
use super::schema::{Cited, ClosingDraft, Part, Practice, Question, QuestionsDraft, TeachingDraft};
use crate::assessment::assessment_engine::{option_order, LearningItemFormat};
use crate::dto::LearningBlockKind;
use crate::lessons::rows::Quotes;
use lattice_core::application::services::model_contract::shown::Picked;
use lattice_core::application::services::model_contract::units::Quoted;
use serde_json::{json, Map, Value};

impl Part {
    /// The text of a section a learner reads.
    fn prose(&self) -> Vec<&str> {
        vec![self.title.as_str(), self.body.as_str()]
    }
}

impl Practice {
    /// The text of a practice a learner reads: its section and its rubric.
    fn prose(&self) -> Vec<&str> {
        let rubric = self
            .rubric
            .iter()
            .flat_map(|criterion| [criterion.title.as_str(), criterion.description.as_str()]);
        self.part.prose().into_iter().chain(rubric).collect()
    }
}

impl Question {
    /// The text of a question a learner reads: what it asks, every choice and the reasons.
    fn prose(&self) -> Vec<&str> {
        let wrong = self
            .wrong
            .iter()
            .flat_map(|wrong| [wrong.option.as_str(), wrong.reason.as_str()]);
        [
            self.prompt.as_str(),
            self.right.as_str(),
            self.explanation.as_str(),
        ]
        .into_iter()
        .chain(wrong)
        .collect()
    }
}

impl TeachingDraft {
    /// The text of the teaching sections a learner reads.
    pub(super) fn prose(&self) -> Vec<&str> {
        self.ideas
            .iter()
            .flat_map(|idea| &idea.sections)
            .flat_map(|section| section.part.prose())
            .collect()
    }

    pub(super) fn stored_blocks(&self, quotes: &Quotes) -> Vec<Value> {
        let mut blocks = Vec::new();
        for idea in &self.ideas {
            for section in &idea.sections {
                blocks.push(block(
                    quotes,
                    section.kind.canonical().as_str(),
                    &section.part,
                    Vec::new(),
                ));
            }
        }
        blocks
    }
}

impl ClosingDraft {
    /// The text of the closing sections a learner reads.
    pub(super) fn prose(&self) -> Vec<&str> {
        [
            self.guided.prose(),
            self.independent.prose(),
            self.reflection.prose(),
            self.recap.prose(),
        ]
        .concat()
    }

    pub(super) fn stored_blocks(&self, quotes: &Quotes) -> Vec<Value> {
        vec![
            practice(quotes, LearningBlockKind::GuidedPractice, &self.guided),
            practice(
                quotes,
                LearningBlockKind::IndependentPractice,
                &self.independent,
            ),
            block(
                quotes,
                LearningBlockKind::Reflection.as_str(),
                &self.reflection,
                Vec::new(),
            ),
            block(
                quotes,
                LearningBlockKind::Recap.as_str(),
                &self.recap,
                Vec::new(),
            ),
        ]
    }
}

impl QuestionsDraft {
    /// The text of the questions a learner reads.
    pub(super) fn prose(&self) -> Vec<&str> {
        self.questions.iter().flat_map(Question::prose).collect()
    }

    pub(super) fn stored_questions(&self, quotes: &Quotes) -> Vec<Value> {
        self.questions
            .iter()
            .map(|item| question(quotes, item))
            .collect()
    }
}

/// The sentences of every source's excerpt a citation may quote.
pub(super) fn quotes_of(input: &Input) -> Quotes {
    let mut quotes = Quotes::default();
    for (at, source) in input.sources.iter().enumerate() {
        quotes.push(at as u64, &source.excerpt.0);
    }
    quotes
}

/// A part's source and quotation, and the sentences it cites, as a saved draft holds them.
pub(super) fn cite_into(
    quotes: &Quotes,
    part: &mut Map<String, Value>,
    cites: &[Picked<Quoted>],
    cited: &[Cited],
) {
    let first = cites.iter().find_map(|cite| quotes.get(cite.reference));
    part.insert(
        "sourceIndex".into(),
        first.map_or(Value::Null, |(at, _)| json!(at)),
    );
    part.insert("quote".into(), json!(first.map_or("", |(_, words)| words)));
    let mut entries = Vec::new();
    for sentence in cited {
        for cite in &sentence.cites {
            if let Some((at, words)) = quotes.get(cite.reference) {
                entries.push(json!({
                    "sentence": sentence.sentence, "sourceIndex": at, "quote": words
                }));
            }
        }
    }
    part.insert("citations".into(), Value::Array(entries));
}

fn block(quotes: &Quotes, kind: &str, part: &Part, rubric: Vec<Value>) -> Value {
    let mut block = Map::new();
    block.insert("kind".into(), json!(kind));
    block.insert("title".into(), json!(part.title));
    block.insert("body".into(), json!(part.body));
    block.insert("rubric".into(), Value::Array(rubric));
    cite_into(quotes, &mut block, &part.cites, &part.cited);
    Value::Object(block)
}

fn practice(quotes: &Quotes, kind: LearningBlockKind, practice: &Practice) -> Value {
    let rubric = practice
        .rubric
        .iter()
        .map(|criterion| {
            json!({
                "title": criterion.title, "description": criterion.description,
                "dimension": criterion.dimension
            })
        })
        .collect();
    block(quotes, kind.as_str(), &practice.part, rubric)
}

pub(super) fn question(quotes: &Quotes, question: &Question) -> Value {
    let authored: Vec<(&str, &str)> = std::iter::once((question.right.as_str(), ""))
        .chain(
            question
                .wrong
                .iter()
                .map(|wrong| (wrong.option.as_str(), wrong.reason.as_str())),
        )
        .collect();
    let order = option_order(
        LearningItemFormat::SingleChoice,
        authored.len(),
        &question.prompt,
    );
    let correct = order.iter().position(|at| *at == 0).unwrap_or(0);
    let laid_out: Vec<&(&str, &str)> = order.iter().filter_map(|at| authored.get(*at)).collect();
    let options: Vec<Value> = laid_out.iter().map(|(option, _)| json!(option)).collect();
    let rationales: Vec<Value> = laid_out.iter().map(|(_, reason)| json!(reason)).collect();
    let mut stored = Map::new();
    stored.insert("kind".into(), json!(question.kind.as_str()));
    stored.insert("prompt".into(), json!(question.prompt));
    stored.insert("options".into(), Value::Array(options));
    stored.insert("correctIndex".into(), json!(correct));
    stored.insert("rationales".into(), Value::Array(rationales));
    stored.insert("explanation".into(), json!(question.explanation));
    cite_into(quotes, &mut stored, &question.cites, &question.cited);
    Value::Object(stored)
}
