//! Learning command orchestration and boundary validation.
use super::{dto::*, outline_draft::DraftRunRegistry, repository::LearningRepository};
use crate::lessons::ready_lesson::{ensure_accepted, find_lesson};
use crate::references::sources::MAX_EXCERPT_CHARS;
use lattice_core::{
    application::ports::LLMPort,
    shared::error::{AppError, Result},
    shared::persistence::Database,
};

fn bounded(value: &str, name: &str, max: usize, required: bool) -> Result<()> {
    let n = value.trim().chars().count();
    if n > max || (required && n == 0) {
        return Err(AppError::InvalidInput(format!(
            "{name} must contain {}–{max} characters",
            if required { 1 } else { 0 }
        )));
    }
    Ok(())
}
fn uuid(value: &str, label: &str) -> Result<()> {
    uuid::Uuid::parse_str(value)
        .map(|_| ())
        .map_err(|_| AppError::InvalidInput(format!("Invalid {label} ID")))
}
pub fn validate_request(request: &GenerateLearningProgramRequestDto) -> Result<()> {
    if request.goal.trim().is_empty() {
        return Err(AppError::InvalidInput(
            "Learning goal must not be empty.".into(),
        ));
    }
    if !(10..=240).contains(&request.minutes_per_session) {
        return Err(AppError::InvalidInput(
            "Session length must be between 10 and 240 minutes.".into(),
        ));
    }
    let mut ids = std::collections::HashSet::new();
    for id in &request.document_ids {
        uuid(id, "document")?;
        if !ids.insert(id) {
            return Err(AppError::InvalidInput(
                "Select each document only once.".into(),
            ));
        }
    }
    for url in &request.source_urls {
        bounded(url, "Source URL", 2048, true)?;
        let parsed = url::Url::parse(url).map_err(|_| {
            AppError::InvalidInput("Source URLs must be valid HTTP or HTTPS addresses.".into())
        })?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(AppError::InvalidInput(
                "Source URLs must use HTTP or HTTPS.".into(),
            ));
        }
    }
    Ok(())
}

pub async fn generate(
    repo: &LearningRepository,
    drafts: &DraftRunRegistry,
    llm: &dyn LLMPort,
    request: GenerateLearningProgramRequestDto,
    sources: Vec<LearningSourceDto>,
) -> Result<LearningProgramDto> {
    generate_with_references(repo, drafts, llm, request, sources, &[]).await
}

pub async fn generate_with_references(
    repo: &LearningRepository,
    drafts: &DraftRunRegistry,
    llm: &dyn LLMPort,
    request: GenerateLearningProgramRequestDto,
    sources: Vec<LearningSourceDto>,
    references: &[super::sources::InitialReference],
) -> Result<LearningProgramDto> {
    generate_with_references_and_progress(
        repo,
        drafts,
        llm,
        request,
        sources,
        references,
        &super::outline_progress::OutlineProgress::default(),
        None,
    )
    .await
}

pub async fn generate_with_references_and_progress(
    repo: &LearningRepository,
    drafts: &DraftRunRegistry,
    llm: &dyn LLMPort,
    request: GenerateLearningProgramRequestDto,
    sources: Vec<LearningSourceDto>,
    references: &[super::sources::InitialReference],
    progress: &super::outline_progress::OutlineProgress,
    web: Option<&dyn lattice_core::application::ports::WebServiceTrait>,
) -> Result<LearningProgramDto> {
    validate_request(&request)?;
    if sources.is_empty() && (!request.document_ids.is_empty() || !request.source_urls.is_empty()) {
        return Err(AppError::InvalidInput(
            "No learning sources could be acquired.".into(),
        ));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = chrono::Utc::now().timestamp_millis();
    // No overall deadline: a completed draft and repair must not consume the
    // time available to the final review. Cancellation and transport failures still apply.
    // Library previews are display data. Authoring must be able to retrieve
    // evidence from anywhere in each immutable capture, including later chapters.
    let mut sources = sources;
    let mut references = references.to_vec();
    let mut authoring_sources: Vec<_> = sources
        .iter()
        .map(
            |source| match references.iter().find(|r| r.source_id == source.id) {
                Some(reference) => super::outline_references::authoring_copy(source, reference),
                None => source.clone(),
            },
        )
        .collect();
    // References are planned and gathered before drafting, from public
    // subject searches, and supplement whatever the learner supplied.
    let mut plan = None;
    let mut gathered = 0;
    if let Some(web) = web {
        progress.stage(super::outline_progress::OutlineStage::GatheringReferences);
        let planned =
            super::outline_references::plan(llm, &request, &authoring_sources, progress).await?;
        let found = super::outline_references::gather(
            llm,
            web,
            &planned,
            &authoring_sources,
            progress,
            request.course_depth,
        )
        .await?;
        for (source, reference) in found.sources.iter().zip(&found.references) {
            authoring_sources.push(super::outline_references::authoring_copy(source, reference));
        }
        gathered = found.sources.len() as u32;
        sources.extend(found.sources);
        references.extend(found.references);
        plan = Some(planned);
    }
    let subtopics = plan
        .as_ref()
        .map(super::outline_references::ReferencePlan::subtopic_titles)
        .unwrap_or_default();
    normalize_sources(&mut sources)?;
    // The author's citations are provisional. Restore typography and drop any
    // quote that does not match its source before the outline is decoded; a
    // bad quote costs the citation, never the draft. Evidence is linked in
    // `finish`, once the program row exists to hold the receipts.
    let settle = |raw: &str| -> Result<_> {
        let mut candidate: serde_json::Value = super::generation::parse_json(raw)?;
        super::outline_citations::restore_source_quotes(&mut candidate, &authoring_sources);
        let removed =
            super::outline_linking::strip_unmatched(&mut candidate, &authoring_sources, None);
        let modules = super::generation::decode_outline(
            &candidate.to_string(),
            &request,
            &authoring_sources,
        )?;
        Ok((candidate, removed, modules))
    };
    let (candidate, removed, modules) = super::generation::draft_outline(
        llm,
        &request,
        &authoring_sources,
        &subtopics,
        progress,
        settle,
    )
    .await?;
    let mut draft =
        super::outline_draft::OutlineDraft::new(request.clone(), candidate, &authoring_sources);
    draft.reference_plan = plan;
    draft.review.references_gathered = gathered;
    draft.review.citations_removed = removed;
    let first = modules
        .first()
        .and_then(|m| m.lessons.first())
        .map(|l| l.id.clone());
    let program = LearningProgramDto {
        outline_review: Some(draft.review.clone()),
        summary: LearningProgramSummaryDto {
            id,
            title: request.goal.trim().into(),
            goal: request.goal.trim().into(),
            status: LearningProgramStatus::Draft,
            revision: 0,
            module_count: modules.len() as i64,
            lesson_count: modules.iter().map(|m| m.lessons.len() as i64).sum(),
            completed_lessons: 0,
            current_lesson_id: first,
            created_at: now,
        },
        prior_knowledge: request.prior_knowledge.trim().into(),
        minutes_per_session: request.minutes_per_session,
        course_depth: request.course_depth,
        model_name: llm.model_name().to_string(),
        modules,
        sources,
    };
    progress.check_cancelled()?;
    let _run = drafts.acquire(&program.summary.id)?;
    repo.create_outline_draft(&program, &references, Some(&draft))
        .await?;
    progress.saved(&program.summary.id);
    super::outline_draft::finish(
        repo,
        llm,
        program,
        draft,
        authoring_sources,
        progress,
        web,
        false,
    )
    .await
}

/// Rejects blank source excerpts and normalizes oversized UI preview snippets to
/// `MAX_EXCERPT_CHARS` instead of failing (full source text lives in `CapturedLearningSource.text`).
fn normalize_sources(sources: &mut [LearningSourceDto]) -> Result<()> {
    for source in sources {
        if source.excerpt.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "Source excerpts must be non-empty.".into(),
            ));
        }
        if source.excerpt.chars().count() > MAX_EXCERPT_CHARS {
            source.excerpt = crate::references::sources::excerpt_of(&source.excerpt);
        }
    }
    Ok(())
}

pub async fn accept(
    repo: &LearningRepository,
    drafts: &DraftRunRegistry,
    request: AcceptLearningProgramRequestDto,
) -> Result<LearningProgramDto> {
    uuid(&request.program_id, "program")?;
    let trimmed_title = request.title.trim();
    if trimmed_title.is_empty() {
        return Err(AppError::InvalidInput(
            "Program title must not be empty.".into(),
        ));
    }
    if trimmed_title.chars().count() > lattice_core::shared::constants::MAX_CHAT_MESSAGE_CHARS {
        return Err(AppError::InvalidInput(
            "Program title exceeds the maximum IPC payload size.".into(),
        ));
    }
    let _run = drafts.acquire(&request.program_id)?;
    repo.accept(&request).await?;
    repo.get(&request.program_id).await
}
pub async fn prepare(
    database: &Database,
    repo: &LearningRepository,
    llm: &dyn LLMPort,
    runtimes: &super::embedded_runtime::BuiltinRuntimes,
    setups: &super::lessons::course_setup::CourseSetups,
    request: PrepareLearningLessonRequestDto,
) -> Result<LearningProgramDto> {
    uuid(&request.program_id, "program")?;
    uuid(&request.lesson_id, "lesson")?;
    let mut program = repo.get(&request.program_id).await?;
    if program.summary.revision != request.expected_revision {
        return Err(AppError::Conflict(
            "Program changed; reload and retry.".into(),
        ));
    }
    ensure_accepted(program.summary.status, "preparing lessons")?;
    let had_sources = repo.has_source_history(&request.program_id).await?;
    program.sources = repo.verification_sources(&request.program_id).await?;
    if had_sources && program.sources.is_empty() {
        return Err(AppError::InvalidInput(
            "This program has no active source versions available for lesson preparation.".into(),
        ));
    }
    let (_, lesson) = find_lesson(&program, &request.lesson_id)?;
    if lesson.preparation == LearningPreparation::Ready {
        return Err(AppError::InvalidInput(
            "Ready lessons are immutable.".into(),
        ));
    }
    let outline_revision =
        super::lessons::course_plan::outline_revision(database, &request.program_id).await?;
    let plan =
        super::lessons::course_plan::ensure(database, llm, &program, outline_revision, setups)
            .await?;
    let prepared =
        super::generation::prepare_lesson(llm, runtimes, &program, lesson, &plan).await?;
    validate_generated(&prepared, &program)?;
    repo.prepare(
        &request.program_id,
        &request.lesson_id,
        request.expected_revision,
        &prepared,
    )
    .await?;
    repo.get(&request.program_id).await
}

/// [`validate_prepared`] for a lesson the model wrote: what it checks is what
/// our code must have built; what the model wrote is the lesson rules' to
/// report and the quiz bank's to drop. A failure is the model's, not the user's.
pub(super) fn validate_generated(
    p: &PreparedLearningLesson,
    program: &LearningProgramDto,
) -> Result<()> {
    validate_prepared(p, program).map_err(|error| match error {
        AppError::InvalidInput(message) => AppError::ModelAnswerUnusable(message),
        other => other,
    })
}

/// What our code builds of a saved lesson: never the wording the model wrote.
pub(super) fn validate_prepared(
    p: &PreparedLearningLesson,
    program: &LearningProgramDto,
) -> Result<()> {
    if p.blocks.is_empty() {
        return Err(AppError::InvalidInput(
            "Prepared lesson needs teaching blocks.".into(),
        ));
    }
    let source_ids: std::collections::HashSet<&str> =
        program.sources.iter().map(|s| s.id.as_str()).collect();
    let mut question_ids = std::collections::HashSet::new();
    let mut keys = std::collections::HashSet::new();
    for b in &p.blocks {
        super::teaching::validate_saved_rubric(&b.rubric)?;
        if b.source_ids
            .iter()
            .any(|id| !source_ids.contains(id.as_str()))
        {
            return Err(AppError::InvalidInput(
                "Lesson block references an unknown source.".into(),
            ));
        }
    }
    for q in &p.questions {
        uuid(&q.id, "question")?;
        if !question_ids.insert(q.id.as_str()) {
            return Err(AppError::InvalidInput(
                "Question identifiers must be unique.".into(),
            ));
        }
        if q.source_ids
            .iter()
            .any(|id| !source_ids.contains(id.as_str()))
        {
            return Err(AppError::InvalidInput(
                "Question references an unknown source.".into(),
            ));
        }
    }
    for k in &p.keys {
        if !question_ids.contains(k.question_id.as_str()) || !keys.insert(k.question_id.as_str()) {
            return Err(AppError::InvalidInput(
                "Answer keys must match distinct lesson questions.".into(),
            ));
        }
    }
    if keys.len() != question_ids.len() {
        return Err(AppError::InvalidInput(
            "Every generated question needs exactly one answer key.".into(),
        ));
    }
    Ok(())
}

pub async fn complete(
    repo: &LearningRepository,
    request: CompleteLearningLessonRequestDto,
) -> Result<LearningProgramDto> {
    uuid(&request.program_id, "program")?;
    uuid(&request.lesson_id, "lesson")?;
    repo.complete(&request).await?;
    repo.get(&request.program_id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{fixture, prepared};

    #[tokio::test]
    async fn a_course_whose_modules_hold_more_lessons_than_its_depth_asks_is_saved() -> Result<()> {
        use crate::lessons::course_generation_tests::{outline, request};
        use crate::planning::course_depth::DepthPolicy;
        let depth = LearningCourseDepth::Course;
        let policy = DepthPolicy::of(Some(depth));
        let lessons = policy.lessons_per_module().end() + 2;
        let repo = LearningRepository::new(Database::new(crate::tests::pool().await?));
        let program = generate(
            &repo,
            &DraftRunRegistry::new(),
            &outline(*policy.modules().start(), lessons),
            request(depth),
            vec![],
        )
        .await?;
        assert!(program
            .modules
            .iter()
            .all(|module| module.lessons.len() == lessons));
        Ok(())
    }

    #[test]
    fn what_the_model_wrote_in_a_question_is_never_refused_by_the_gate() {
        let mut program = fixture();
        program.sources.clear();
        let lesson_id = program.modules[0].lessons[0].id.clone();
        let mut lesson = prepared(&lesson_id);
        lesson.questions[0].prompt = String::new();
        lesson.questions[0].options = vec!["Alpha".into()];
        lesson.keys[0].correct_index = 9;
        lesson.keys[0].explanation = String::new();
        lesson.keys[0].rationales = vec!["Only one.".into(), String::new(), "Three.".into()];
        lesson.blocks[0].title = String::new();
        lesson.blocks[0].body = String::new();
        assert!(validate_prepared(&lesson, &program).is_ok());
        assert!(validate_generated(&lesson, &program).is_ok());
        lesson.questions.clear();
        lesson.keys.clear();
        assert!(validate_generated(&lesson, &program).is_ok());
    }

    #[test]
    fn a_key_that_matches_no_question_or_a_question_without_a_key_is_refused() {
        let mut program = fixture();
        program.sources.clear();
        let lesson_id = program.modules[0].lessons[0].id.clone();
        let mut lesson = prepared(&lesson_id);
        lesson.keys.pop();
        assert!(matches!(
            validate_generated(&lesson, &program),
            Err(AppError::ModelAnswerUnusable(_))
        ));
        let mut lesson = prepared(&lesson_id);
        lesson.keys[0].question_id = "unknown".into();
        assert!(validate_prepared(&lesson, &program).is_err());
    }

    #[test]
    fn a_prepared_lesson_is_never_checked_for_how_long_its_text_is() {
        let mut program = fixture();
        program.sources.clear();
        let lesson_id = program.modules[0].lessons[0].id.clone();
        let mut lesson = prepared(&lesson_id);
        assert!(validate_prepared(&lesson, &program).is_ok());
        lesson.blocks[0].title = "A block title that keeps going ".repeat(7);
        lesson.blocks[0].body = "What the block teaches, said at length. ".repeat(250);
        lesson.questions[0].prompt = "Which of these does the passage support? ".repeat(60);
        lesson.questions[0].options[0] = "An option that restates the claim in full. ".repeat(30);
        lesson.keys[0].explanation = "Why that option is the supported one. ".repeat(100);
        let checked = validate_prepared(&lesson, &program);
        assert!(checked.is_ok(), "{checked:?}");
        let saved = validate_generated(&lesson, &program);
        assert!(
            saved.is_ok(),
            "the gate a written lesson meets at save: {saved:?}"
        );
    }

    #[test]
    fn a_prepared_lesson_with_no_question_of_one_kind_is_saved() {
        let mut program = fixture();
        program.sources.clear();
        let lesson_id = program.modules[0].lessons[0].id.clone();
        let mut lesson = prepared(&lesson_id);
        let gone: Vec<String> = lesson
            .questions
            .iter()
            .filter(|question| question.kind == crate::dto::LessonQuestionKind::Test)
            .map(|question| question.id.clone())
            .collect();
        assert!(!gone.is_empty());
        lesson
            .questions
            .retain(|question| !gone.contains(&question.id));
        lesson.keys.retain(|key| !gone.contains(&key.question_id));
        assert!(!lesson.questions.is_empty());
        let checked = validate_prepared(&lesson, &program);
        assert!(checked.is_ok(), "{checked:?}");
        let saved = validate_generated(&lesson, &program);
        assert!(saved.is_ok(), "{saved:?}");
    }

    #[test]
    fn a_question_whose_options_differ_only_by_letter_case_is_accepted() {
        let mut program = fixture();
        program.sources.clear();
        let lesson_id = program.modules[0].lessons[0].id.clone();
        let mut lesson = prepared(&lesson_id);
        lesson.questions[0].options = vec!["Alpha".into(), "alpha".into()];
        let checked = validate_prepared(&lesson, &program);
        assert!(checked.is_ok(), "{checked:?}");
    }

    #[tokio::test]
    async fn accept_allows_long_program_titles_and_normalize_sources_clips_long_previews(
    ) -> Result<()> {
        let mut sources = vec![LearningSourceDto {
            id: "s1".into(),
            title: "Reference".into(),
            url: None,
            excerpt: "x".repeat(MAX_EXCERPT_CHARS + 500),
            acquired_at: 1,
        }];
        normalize_sources(&mut sources)?;
        assert_eq!(sources[0].excerpt.chars().count(), MAX_EXCERPT_CHARS);

        let mut blank = vec![LearningSourceDto {
            id: "s2".into(),
            title: "Blank".into(),
            url: None,
            excerpt: "   ".into(),
            acquired_at: 1,
        }];
        assert!(normalize_sources(&mut blank).is_err());

        let pool = crate::tests::pool().await?;
        let db = Database::new(pool);
        let repo = LearningRepository::new(db);
        let drafts = DraftRunRegistry::default();
        let program = fixture();
        repo.create(&program).await?;
        let long_title =
            "Distributed Consensus, Deterministic Simulation Testing, and Storage Engine Internals "
                .repeat(3);
        assert!(long_title.chars().count() > 120);
        let accepted = super::accept(
            &repo,
            &drafts,
            AcceptLearningProgramRequestDto {
                program_id: program.summary.id.clone(),
                expected_revision: 0,
                title: long_title.clone(),
            },
        )
        .await?;
        assert_eq!(accepted.summary.title, long_title.trim());
        Ok(())
    }
}
