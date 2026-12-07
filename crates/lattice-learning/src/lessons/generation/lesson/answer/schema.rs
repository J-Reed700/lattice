//! What the writer's three stages write: the parts of a lesson, as each
//! stage's answer reads them, and the words each kind of part may take.

use crate::dto::{LearningBlockKind, LearningPracticeEvidenceDimension, LessonQuestionKind};
use crate::teaching::GeneratedCriterion;
use lattice_core::application::services::model_contract::shape::{
    Authored, Count, Fields, Form, Vocabulary,
};
use lattice_core::application::services::model_contract::shown::Picked;
use lattice_core::application::services::model_contract::units::Quoted;

pub(super) const IDEAS: Count = Count("ideas");
pub(super) const SECTIONS: Count = Count("sections");
pub(super) const QUESTIONS: Count = Count("questions");
pub(super) const WRONG: Count = Count("wrong");

/// A section's kind among the teaching ones, in the words the writer may write:
/// the words [`LearningBlockKind`] saves (`Teaching::canonical`). The model
/// contract's vocabularies need a `Copy` type, which the saved kinds are not.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Teaching {
    Explanation,
    WorkedExample,
    Contrast,
    Check,
}

impl Vocabulary for Teaching {
    const WORDS: &'static [(&'static str, Self)] = &[
        ("explanation", Self::Explanation),
        ("worked_example", Self::WorkedExample),
        ("contrast", Self::Contrast),
        ("check", Self::Check),
    ];
}

impl Teaching {
    /// The section kind a lesson saves.
    pub(super) fn canonical(self) -> LearningBlockKind {
        match self {
            Self::Explanation => LearningBlockKind::Explanation,
            Self::WorkedExample => LearningBlockKind::WorkedExample,
            Self::Contrast => LearningBlockKind::Contrast,
            Self::Check => LearningBlockKind::Check,
        }
    }
}

/// A sentence the writer cites and the excerpt sentences that state it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Cited {
    pub(super) sentence: String,
    pub(super) cites: Vec<Picked<Quoted>>,
}

impl Authored for Cited {
    fn form() -> Form {
        Form::new().text("sentence").cite::<Quoted>("cites")
    }

    fn read(fields: &mut Fields<'_, '_>) -> Option<Self> {
        Some(Self {
            sentence: fields.text("sentence")?,
            cites: fields.cite("cites"),
        })
    }
}

/// What every written part of the lesson holds.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Part {
    pub(super) title: String,
    pub(super) body: String,
    pub(super) cites: Vec<Picked<Quoted>>,
    pub(super) cited: Vec<Cited>,
}

fn cites_of(fields: &mut Fields<'_, '_>) -> Option<(Vec<Picked<Quoted>>, Vec<Cited>)> {
    let cites = fields.cite::<Quoted>("cites");
    let cited: Vec<Cited> = fields.list("citations")?;
    let cites = fields.require_some(
        "cites",
        cites,
        cited.iter().flat_map(|c| c.cites.iter().cloned()),
    )?;
    Some((cites, cited))
}

fn part_form(form: Form, extra: impl FnOnce(Form) -> Form) -> Form {
    extra(form.text("title").text("body"))
        .cite_some::<Quoted>("cites")
        .list::<Cited>("citations")
}

fn part_of(fields: &mut Fields<'_, '_>) -> Option<Part> {
    let title = fields.text("title")?;
    let body = fields.text("body")?;
    let (cites, cited) = cites_of(fields)?;
    Some(Part {
        title,
        body,
        cites,
        cited,
    })
}

/// The reflection and the recap.
impl Authored for Part {
    fn form() -> Form {
        part_form(Form::new(), |form| form)
    }

    fn read(fields: &mut Fields<'_, '_>) -> Option<Self> {
        part_of(fields)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Section {
    pub(super) kind: Teaching,
    pub(super) part: Part,
}

impl Authored for Section {
    fn form() -> Form {
        part_form(Form::new().word::<Teaching>("kind"), |form| form)
    }

    fn read(fields: &mut Fields<'_, '_>) -> Option<Self> {
        Some(Self {
            kind: fields.word("kind")?,
            part: part_of(fields)?,
        })
    }
}

/// One core idea: its sections in teaching order.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Idea {
    pub(super) sections: Vec<Section>,
}

impl Authored for Idea {
    fn form() -> Form {
        Form::new().counted::<Section>("sections", &SECTIONS)
    }

    fn read(fields: &mut Fields<'_, '_>) -> Option<Self> {
        Some(Self {
            sections: fields.list("sections")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Criterion {
    pub(super) title: String,
    pub(super) description: String,
    pub(super) dimension: LearningPracticeEvidenceDimension,
}

impl Criterion {
    /// The criterion as the saved lesson's rubric reads it.
    pub(super) fn generated(&self) -> GeneratedCriterion {
        GeneratedCriterion {
            title: self.title.clone(),
            description: self.description.clone(),
            dimension: self.dimension,
        }
    }
}

impl Authored for Criterion {
    fn form() -> Form {
        Form::new()
            .text("title")
            .text("description")
            .word::<LearningPracticeEvidenceDimension>("dimension")
    }

    fn read(fields: &mut Fields<'_, '_>) -> Option<Self> {
        Some(Self {
            title: fields.text("title")?,
            description: fields.text("description")?,
            dimension: fields.word("dimension")?,
        })
    }
}

/// The guided and the independent practice.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Practice {
    pub(super) part: Part,
    pub(super) rubric: Vec<Criterion>,
}

impl Authored for Practice {
    fn form() -> Form {
        part_form(Form::new(), |form| form.list::<Criterion>("rubric"))
    }

    fn read(fields: &mut Fields<'_, '_>) -> Option<Self> {
        Some(Self {
            part: part_of(fields)?,
            rubric: fields.list("rubric")?,
        })
    }
}

/// A choice the question's right one is not, and why it fails.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Wrong {
    pub(super) option: String,
    pub(super) reason: String,
}

impl Authored for Wrong {
    fn form() -> Form {
        Form::new().text("option").text("reason")
    }

    fn read(fields: &mut Fields<'_, '_>) -> Option<Self> {
        Some(Self {
            option: fields.text("option")?,
            reason: fields.text("reason")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Question {
    pub(super) kind: LessonQuestionKind,
    pub(super) prompt: String,
    pub(super) right: String,
    pub(super) wrong: Vec<Wrong>,
    pub(super) explanation: String,
    pub(super) cites: Vec<Picked<Quoted>>,
    pub(super) cited: Vec<Cited>,
}

impl Authored for Question {
    fn form() -> Form {
        Form::new()
            .word::<LessonQuestionKind>("kind")
            .text("prompt")
            .counted::<Wrong>("wrong", &WRONG)
            .text("right")
            .text("explanation")
            .cite_some::<Quoted>("cites")
            .list::<Cited>("citations")
    }

    fn read(fields: &mut Fields<'_, '_>) -> Option<Self> {
        let kind = fields.word("kind")?;
        let prompt = fields.text("prompt")?;
        let wrong = fields.list("wrong")?;
        let right = fields.text("right")?;
        let explanation = fields.text("explanation")?;
        let (cites, cited) = cites_of(fields)?;
        Some(Self {
            kind,
            prompt,
            wrong,
            right,
            explanation,
            cites,
            cited,
        })
    }
}

/// Stage 1 answer: the lesson's core ideas in teaching order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TeachingDraft {
    pub(super) ideas: Vec<Idea>,
}

impl Authored for TeachingDraft {
    fn form() -> Form {
        Form::new().counted::<Idea>("ideas", &IDEAS)
    }

    fn read(fields: &mut Fields<'_, '_>) -> Option<Self> {
        Some(Self {
            ideas: fields.list("ideas")?,
        })
    }
}

/// Stage 2 answer: guided practice, independent practice, reflection, and recap.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ClosingDraft {
    pub(super) guided: Practice,
    pub(super) independent: Practice,
    pub(super) reflection: Part,
    pub(super) recap: Part,
}

impl Authored for ClosingDraft {
    fn form() -> Form {
        Form::new()
            .group::<Practice>("guidedPractice")
            .group::<Practice>("independentPractice")
            .group::<Part>("reflection")
            .group::<Part>("recap")
    }

    fn read(fields: &mut Fields<'_, '_>) -> Option<Self> {
        Some(Self {
            guided: fields.group("guidedPractice")?,
            independent: fields.group("independentPractice")?,
            reflection: fields.group("reflection")?,
            recap: fields.group("recap")?,
        })
    }
}

/// Stage 3 answer: the lesson's assessment questions.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct QuestionsDraft {
    pub(super) questions: Vec<Question>,
}

impl Authored for QuestionsDraft {
    fn form() -> Form {
        Form::new().counted::<Question>("questions", &QUESTIONS)
    }

    fn read(fields: &mut Fields<'_, '_>) -> Option<Self> {
        Some(Self {
            questions: fields.list("questions")?,
        })
    }
}
