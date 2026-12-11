use super::binding::{create_tutor_chat, CourseRole, CreateTutorChatRequestDto};
use super::cards::{interleaved, DueCard};
use super::course_turn::{CourseTurn, NoteWritten};
use super::prompt::{policy, render_context, TurnFacts, TUTOR_TEMPLATE};
use crate::dto::{
    AcceptLearningProgramRequestDto, LearningProgramDto, LearningSourceKind, LearningSourcePolicy,
};
use crate::generation::CHECK_REVEAL;
use crate::portability_dto::{
    LearningRecallCardFormat, LearningRecallContentDto, SaveLearningRecallCardRequestDto,
};
use crate::recall_repository::LearningRecallRepository;
use crate::references::trust::capture::not_extracted;
use crate::repository::LearningRepository;
use crate::source_library::{
    CapturedLearningSource, LearningSourceLibraryRepository, NewLearningSource,
};
use crate::tests;
use lattice_core::application::contracts::sources::COURSE_SOURCE_PREFIX;
use lattice_core::application::contracts::tools::{FunctionCall, FunctionResult};
use lattice_core::application::ports::conversation_names::ConversationNames;
use lattice_core::application::ports::turn_source::{
    SourcePassage, SourcePassages, TurnSourcePolicy, TurnSourcePort,
};
use lattice_core::application::services::model_contract::kept::{
    KeptNames, MemoryNames, TurnNames,
};
use lattice_core::application::services::model_contract::shown::Record;
use lattice_core::application::services::tool_handles::{
    CallView, SourceBody, SourceResult, ToolHandles,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_store::workspace_notes::DailyNotesRepository;
use serde_json::{json, Value};
use sqlx::{Row, SqlitePool};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const SOURCE_TEXT: &str = "Reciprocal rank fusion sums one over k plus rank for each list. \
A larger k flattens the weight of the top ranks.\n\nBM25 scores a document by term frequency and rarity.";

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

struct Course {
    pool: SqlitePool,
    database: Database,
    program: LearningProgramDto,
    conversation: String,
    version: String,
    notes_written: Arc<AtomicUsize>,
    /// What the chat's turns have named, kept between them as the app keeps it.
    names: Arc<KeptNames>,
}

impl Course {
    fn lesson(&self, module: usize, lesson: usize) -> String {
        self.program.modules[module].lessons[lesson].id.clone()
    }

    /// Puts the chat on `lesson`, as a chat opened from that lesson is. No
    /// command moves a chat between lessons; a test arranges it here, keeping
    /// what the chat has read and named.
    async fn open_on(&self, lesson: &str) {
        sqlx::query("UPDATE conversations SET lesson_id = ? WHERE id = ?")
            .bind(lesson)
            .bind(&self.conversation)
            .execute(&self.pool)
            .await
            .expect("the chat is put on the lesson");
    }

    /// The chat's names, opened as the tool loop opens them for a turn.
    async fn names(&self) -> Arc<TurnNames> {
        self.names
            .open(&self.conversation)
            .await
            .expect("the chat's names are readable")
    }

    async fn turn_on(&self, names: Arc<TurnNames>) -> CourseTurn {
        let written = Arc::clone(&self.notes_written);
        let note_written: NoteWritten = Arc::new(move || {
            written.fetch_add(1, Ordering::SeqCst);
        });
        CourseTurn::resolve(
            &self.database,
            None,
            &self.conversation,
            note_written,
            names,
        )
        .await
        .expect("the chat's binding reads")
        .expect("the chat is bound to the course")
    }

    async fn turn(&self) -> CourseTurn {
        self.turn_on(self.names().await).await
    }

    /// A model reading as the tool loop lets it: each cut result carries the
    /// call that reads on, the turn's names give that point a name, and the
    /// model's `read_more` of the name is the call that runs next. Every result
    /// of the reading, in order.
    async fn read_through(
        &self,
        tool: &str,
        arguments: Value,
        max_chars: usize,
    ) -> Vec<SourceResult> {
        let names = self.names().await;
        let handles = ToolHandles::in_turn(Arc::clone(&names), &[]);
        let turn = self.turn_on(names).await;
        let mut call = (tool.to_string(), arguments);
        let mut results = Vec::new();
        loop {
            let ran = turn
                .execute_tool(FunctionCall::new(id(), call.0, call.1), max_chars)
                .await
                .expect("a course tool reports its failures in its result");
            assert!(ran.success, "{:?}", ran.error_message);
            let data = ran.data.expect("a result");
            let read = SourceResult::from_data(&data).expect("the result is text or passages");
            let resume = read.read_on.clone();
            results.push(read);
            let Some(resume) = resume else {
                return results;
            };
            assert!(results.len() < 100, "reading on does not end");
            let name = handles.more(resume).expect("the point is named");
            let called = handles
                .read_call("read_more", &json!({ "handle": name }))
                .expect("the model's read_more is read");
            call = (called.tool, called.arguments);
        }
    }

    /// What the model is told when it writes a wrong value for `parameter` of
    /// `tool`: the refusal names the parameter, and it is not the refusal for
    /// leaving the parameter out.
    async fn refusal(&self, tool: &str, arguments: Value, parameter: &str) -> String {
        let mut without = arguments.clone();
        without
            .as_object_mut()
            .expect("arguments are an object")
            .remove(parameter);
        let left_out = self.call(tool, without).await;
        let result = self.call(tool, arguments).await;
        assert!(!result.success, "{tool} took a wrong {parameter}");
        let message = result.error_message.expect("why");
        assert!(
            message.contains(parameter),
            "{parameter} is not named: {message}"
        );
        assert_ne!(
            Some(&message),
            left_out.error_message.as_ref(),
            "{parameter} was refused as if it were left out"
        );
        message
    }

    async fn call(&self, tool: &str, arguments: Value) -> FunctionResult {
        self.call_within(tool, arguments, 20_000).await
    }

    async fn call_within(&self, tool: &str, arguments: Value, max_chars: usize) -> FunctionResult {
        self.turn()
            .await
            .execute_tool(FunctionCall::new(id(), tool, arguments), max_chars)
            .await
            .expect("a course tool reports its failures in its result")
    }

    async fn text(&self, tool: &str, arguments: Value) -> String {
        self.text_within(tool, arguments, 20_000).await
    }

    async fn text_within(&self, tool: &str, arguments: Value, max_chars: usize) -> String {
        let result = self.call_within(tool, arguments, max_chars).await;
        assert!(result.success, "{:?}", result.error_message);
        result
            .data
            .expect("a result")
            .as_str()
            .expect("text")
            .to_string()
    }

    async fn passages(&self, tool: &str, arguments: Value) -> SourcePassages {
        let result = self.call(tool, arguments).await;
        assert!(result.success, "{:?}", result.error_message);
        serde_json::from_value(result.data.expect("a result")).expect("passages")
    }

    async fn save_card(&self, front: &str) -> String {
        let card_id = id();
        LearningRecallRepository::new(self.database.clone())
            .save_card(&SaveLearningRecallCardRequestDto {
                operation_id: id(),
                program_id: self.program.summary.id.clone(),
                card_id: card_id.clone(),
                expected_content_revision: None,
                format: LearningRecallCardFormat::QuestionAnswer,
                content: LearningRecallContentDto {
                    prompt: front.into(),
                    answer: "The hidden answer".into(),
                    explanation: String::new(),
                    options: vec![],
                    correct_option_index: None,
                    language: None,
                    cloze_deletions: vec![],
                },
                source_version_ids: vec![],
                change_reason: "Test".into(),
            })
            .await
            .expect("the card saves");
        card_id
    }

    /// The name a card is shown under in `due_reviews`.
    async fn card_name(&self, front: &str) -> String {
        let due = self.text("due_reviews", json!({})).await;
        let mut lines = due.lines();
        while let Some(line) = lines.next() {
            let next = lines.clone().next().map(str::trim);
            if let (Some(name), true) = (line.strip_prefix("- "), next == Some(front)) {
                return name.to_string();
            }
        }
        panic!("{front} is not among the due cards: {due}")
    }

    /// Adds a section to the first lesson, after the ones it has.
    async fn add_section(&self, ordinal: i64, title: &str, body: &str) {
        sqlx::query("INSERT INTO learning_blocks(lesson_id,ordinal,kind,title,body,source_ids_json) VALUES(?,?,'explanation',?,?,?)")
            .bind(self.lesson(0, 0))
            .bind(ordinal)
            .bind(title)
            .bind(body)
            .bind(json!([self.version]).to_string())
            .execute(&self.pool)
            .await
            .expect("the section saves");
    }

    /// Asks a due card through `ask_card` and returns its name.
    async fn ask(&self, front: &str) -> String {
        let name = self.card_name(front).await;
        self.text("ask_card", json!({ "card": name })).await;
        name
    }

    async fn save_choice_card(&self, front: &str, options: &[&str], correct: usize) -> String {
        let card = id();
        LearningRecallRepository::new(self.database.clone())
            .save_card(&SaveLearningRecallCardRequestDto {
                operation_id: id(),
                program_id: self.program.summary.id.clone(),
                card_id: card.clone(),
                expected_content_revision: None,
                format: LearningRecallCardFormat::MultipleChoice,
                content: LearningRecallContentDto {
                    prompt: front.into(),
                    answer: options[correct].into(),
                    explanation: String::new(),
                    options: options.iter().map(|option| option.to_string()).collect(),
                    correct_option_index: Some(correct),
                    language: None,
                    cloze_deletions: vec![],
                },
                source_version_ids: vec![],
                change_reason: "Test".into(),
            })
            .await
            .expect("the card saves");
        card
    }

    async fn rating_of(&self, card_id: &str) -> String {
        sqlx::query_scalar("SELECT rating FROM study_reviews WHERE card_id=?")
            .bind(card_id)
            .fetch_one(&self.pool)
            .await
            .expect("the review")
    }

    async fn schedule(&self, card_id: &str) -> (i64, i64) {
        let row = sqlx::query("SELECT review_count, due_at FROM study_cards WHERE id=?")
            .bind(card_id)
            .fetch_one(&self.pool)
            .await
            .expect("the card exists");
        (row.get("review_count"), row.get("due_at"))
    }
}

/// The bracketed name that follows `marker` in `text`.
fn named_after(text: &str, marker: &str) -> String {
    let from = text.find(marker).expect("the marker is in the text") + marker.len();
    let rest = &text[from..];
    let end = rest.find(']').expect("a bracketed name follows") + 1;
    rest[..end].to_string()
}

/// The bracketed name written just before `text` in `shown`.
fn name_before(shown: &str, text: &str) -> String {
    let at = shown.find(&format!(" {text}")).expect("the text is shown");
    shown[..at]
        .rsplit(char::is_whitespace)
        .next()
        .expect("a name comes first")
        .to_string()
}

async fn add_source(db: &Database, program_id: &str, title: &str, text: &str) -> String {
    let version = id();
    LearningSourceLibraryRepository::new(db.clone())
        .add(
            NewLearningSource {
                operation_id: &id(),
                source_id: &id(),
                version_id: &version,
                program_id,
                kind: LearningSourceKind::Pasted,
                operation_kind: "add_text",
                origin: "My text",
                requested_url: None,
                freshness: LearningSourcePolicy::Fixed,
            },
            CapturedLearningSource {
                title: title.into(),
                publisher: None,
                requested_url: None,
                resolved_url: None,
                text: text.into(),
                truncated: false,
                extraction_version: "test_v1".into(),
                signals: not_extracted("test fixture"),
            },
            format!("source-{version}"),
        )
        .await
        .expect("the source saves");
    version
}

/// An accepted course with one source, cited by its first lesson, and a chat
/// bound to it.
async fn course() -> Course {
    let pool = tests::pool().await.expect("a database");
    let db = Database::new(pool.clone());
    let repo = LearningRepository::new(db.clone());
    let program = tests::fixture();
    repo.create(&program).await.expect("the course saves");
    repo.accept(&AcceptLearningProgramRequestDto {
        program_id: program.summary.id.clone(),
        expected_revision: 0,
        title: program.summary.title.clone(),
    })
    .await
    .expect("the course is accepted");
    let version = add_source(&db, &program.summary.id, "Search notes", SOURCE_TEXT).await;
    let lesson = program.modules[0].lessons[0].id.clone();
    sqlx::query("INSERT INTO learning_blocks(lesson_id,ordinal,kind,title,body,source_ids_json) VALUES(?,0,'explanation','Fusion','Body',?)")
        .bind(&lesson)
        .bind(json!([version]).to_string())
        .execute(&pool)
        .await
        .expect("the block saves");
    sqlx::query("UPDATE learning_lessons SET preparation = 'ready' WHERE id = ?")
        .bind(&lesson)
        .execute(&pool)
        .await
        .expect("the lesson marks ready");
    let conversation = create_tutor_chat(
        &db,
        &CreateTutorChatRequestDto {
            program_id: program.summary.id.clone(),
            lesson_id: None,
            title: "Tutor".into(),
        },
    )
    .await
    .expect("the chat opens");
    let program = repo.get(&program.summary.id).await.expect("the course");
    Course {
        database: db,
        pool,
        program,
        conversation,
        version,
        notes_written: Arc::default(),
        names: Arc::new(KeptNames::new(Arc::new(MemoryNames::new()))),
    }
}

/// A chat's names that read as empty and can never be kept, as a store that
/// has failed.
struct UnkeptNames;

#[async_trait::async_trait]
impl ConversationNames for UnkeptNames {
    async fn names(&self, _conversation_id: &str) -> Result<Vec<Record>> {
        Ok(Vec::new())
    }

    async fn keep(&self, _conversation_id: &str, _first: usize, _fresh: &[Record]) -> Result<()> {
        Err(AppError::Database("the names could not be written".into()))
    }
}

/// A chat's course binding as stored: its course and its lesson.
type Binding = (Option<String>, Option<String>);

async fn binding(pool: &SqlitePool, conversation: &str) -> Binding {
    let row = sqlx::query("SELECT program_id, lesson_id FROM conversations WHERE id=?")
        .bind(conversation)
        .fetch_one(pool)
        .await
        .expect("the chat survives");
    (row.get("program_id"), row.get("lesson_id"))
}

#[tokio::test]
async fn deleting_a_course_leaves_its_tutor_chats_as_ordinary_chats() {
    let course = course().await;
    let lesson = course.lesson(0, 0);
    let chat = create_tutor_chat(
        &course.database,
        &CreateTutorChatRequestDto {
            program_id: course.program.summary.id.clone(),
            lesson_id: Some(lesson.clone()),
            title: "Lesson 0-0 · Nov 3".into(),
        },
    )
    .await
    .expect("the chat opens on the lesson");
    assert_eq!(
        binding(&course.pool, &chat).await,
        (Some(course.program.summary.id.clone()), Some(lesson))
    );

    LearningRepository::new(course.database.clone())
        .delete(&course.program.summary.id)
        .await
        .expect("the course is deleted");

    assert_eq!(binding(&course.pool, &chat).await, (None, None));
    let note_written: NoteWritten = Arc::new(|| {});
    assert!(
        CourseTurn::resolve(
            &course.database,
            None,
            &chat,
            note_written,
            Arc::new(TurnNames::unstored()),
        )
        .await
        .expect("the chat's binding reads")
        .is_none(),
        "its turns run as a plain chat's"
    );
}

#[tokio::test]
async fn search_course_labels_each_passage_module_lesson_source_as_a_citation() {
    let course = course().await;
    let found = course
        .passages(
            "search_course",
            json!({ "query": "reciprocal rank fusion" }),
        )
        .await;

    let passage = found.passages.first().expect("a passage");
    assert!(
        passage
            .label
            .starts_with("Module 0 › Lesson 0-0 › Search notes"),
        "{}",
        passage.label
    );
    assert!(passage.label.ends_with(" [r1]"), "{}", passage.label);
    assert!(
        !passage.label.contains(&course.version),
        "{}",
        passage.label
    );
    assert!(passage.source.content.contains("sums one over k plus rank"));
    assert_eq!(
        passage.source.document_id,
        format!("{COURSE_SOURCE_PREFIX}{}", course.version)
    );
    assert!(passage.source.citation_id.is_none(), "the turn numbers it");
    assert!(passage.source.file_path.is_empty(), "it is no file on disk");
    assert_eq!(found.note, None);

    let nothing = course
        .passages("search_course", json!({ "query": "zebra" }))
        .await;
    assert!(nothing.passages.is_empty());
    assert!(nothing.note.expect("a note").contains("does not cover it"));
}

#[tokio::test]
async fn the_passages_of_one_search_have_ids_of_their_own_and_a_repeat_keeps_them() {
    let course = course().await;
    let query = json!({ "query": "rank fusion" });
    let first = course.passages("search_course", query.clone()).await;
    let second = course.passages("search_course", query).await;
    let ids = |found: &SourcePassages| -> Vec<String> {
        found
            .passages
            .iter()
            .map(|passage| passage.source.chunk_id.clone())
            .collect()
    };
    assert_eq!(ids(&first), ids(&second));
}

#[tokio::test]
async fn read_course_source_reads_on_from_where_it_stopped() {
    let course = course().await;
    let turn = course.turn().await;
    let first = turn
        .read_source(&course.version, 0, 620)
        .await
        .expect("it reads")
        .expect("the course has the source");
    let passage = first.passages.passages.first().expect("a stretch");
    assert_eq!(passage.source.content.chars().count(), 20);
    assert_eq!(first.next, Some(20));
    let note = first.passages.note.expect("a note");
    assert!(!note.contains("offset"), "{note}");

    let rest = turn
        .read_source(&course.version, 20, 20_000)
        .await
        .expect("it reads")
        .expect("the course has the source");
    let passage = rest.passages.passages.first().expect("the rest");
    assert!(passage
        .source
        .content
        .ends_with("term frequency and rarity."));
    assert_eq!(rest.next, None);
    assert!(rest
        .passages
        .note
        .expect("a note")
        .contains("the end of this source"));

    let past = turn
        .read_source(&course.version, 9_000, 20_000)
        .await
        .expect("it reads")
        .expect("the course has the source");
    assert!(past.passages.passages.is_empty());

    let nothing = course
        .refusal("read_course_source", json!({ "source": "[r9]" }), "source")
        .await;
    assert!(
        nothing.contains("[r9]"),
        "the model is told what it wrote: {nothing}"
    );
    let raw_id = id();
    let raw = course
        .refusal("read_course_source", json!({ "source": raw_id }), "source")
        .await;
    assert!(raw.contains(&raw_id), "an id is not a name: {raw}");
}

#[tokio::test]
async fn read_course_source_takes_the_name_a_passage_label_shows() {
    let course = course().await;
    let found = course
        .passages("search_course", json!({ "query": "rank fusion" }))
        .await;
    let label = &found.passages.first().expect("a passage").label;
    let name = label.rsplit(' ').next().expect("the name closes the label");
    let read = course
        .passages("read_course_source", json!({ "source": name }))
        .await;
    assert_eq!(read.passages.len(), 1);
    let bare = course
        .passages(
            "read_course_source",
            json!({ "source": name.trim_matches(['[', ']']) }),
        )
        .await;
    assert_eq!(bare.passages.len(), 1, "the brackets are optional");
}

/// What a source read is told to read on with is the call itself, not a name
/// for a place in it: its offset is the app's.
#[tokio::test]
async fn a_cut_source_read_carries_the_call_that_reads_on() {
    let course = course().await;
    let outline = course.text("course_outline", json!({})).await;
    let name = named_after(&outline, "Search notes ");
    let turn = course.turn().await;
    let cut = turn
        .execute_tool(
            FunctionCall::new(id(), "read_course_source", json!({ "source": name })),
            640,
        )
        .await
        .expect("it runs")
        .data
        .expect("a result");
    let read_on = cut.get("read_on").expect("where to read on");
    assert_eq!(read_on["tool"], "read_course_source");
    assert_eq!(read_on["arguments"]["source"], name);
    assert_eq!(read_on["arguments"]["offset"], 40, "the stretch it showed");

    let rest = turn
        .execute_tool(
            FunctionCall::new(id(), "read_course_source", read_on["arguments"].clone()),
            20_000,
        )
        .await
        .expect("it runs")
        .data
        .expect("a result");
    let rest: SourcePassages = serde_json::from_value(rest).expect("passages");
    assert!(rest
        .passages
        .first()
        .expect("the rest")
        .source
        .content
        .ends_with("term frequency and rarity."));
}

/// The model reads a source on with `read_more` and nothing else, and the
/// stretches it gets are the source, with nothing between them lost.
#[tokio::test]
async fn a_source_read_in_small_stretches_comes_back_whole_through_read_more() {
    let course = course().await;
    let outline = course.text("course_outline", json!({})).await;
    let name = named_after(&outline, "Search notes ");

    let reads = course
        .read_through("read_course_source", json!({ "source": name }), 640)
        .await;

    assert!(reads.len() > 1, "a small allowance cuts the source");
    let stretches: Vec<String> = reads
        .iter()
        .map(|read| match &read.body {
            SourceBody::Passages(found) => found
                .passages
                .first()
                .expect("a stretch")
                .source
                .content
                .clone(),
            SourceBody::Text(text) => panic!("text, not passages: {text}"),
        })
        .collect();
    assert_eq!(stretches.concat(), SOURCE_TEXT);
}

/// A recipe in French: most of its lines carry accented letters, so where a
/// character of it is and where its bytes are part ways from its first line.
const CREME_BRULEE: &str = "La crème brûlée cuit au bain-marie, à feu doux, dans des \
ramequins peu profonds. Une fois prise, elle refroidit ; on saupoudre alors le sucre, que \
l'on caramélise au chalumeau jusqu'à ce qu'il soit doré. Le caramel doit être fin et \
craquant : s'il brûle, il devient âcre.";

/// Where a passage of source version `version` is in the source, as the id
/// of its citation names it.
fn place_of(passage: &SourcePassage, version: &str) -> (usize, usize) {
    let span = passage
        .source
        .chunk_id
        .strip_prefix(&format!("{COURSE_SOURCE_PREFIX}{version}:"))
        .expect("a passage of the source");
    let (start, end) = span.split_once('-').expect("where it starts and ends");
    (
        start.parse().expect("a place"),
        end.parse().expect("a place"),
    )
}

/// A read of a source names each stretch by the place a search names a
/// passage by, the source's bytes, so a stretch of accented text and a
/// passage found in it cite the same text; and each read on starts where the
/// last stretch stopped.
#[tokio::test]
async fn a_source_in_accented_words_is_placed_by_its_reads_as_by_its_search() {
    let course = course().await;
    let version = add_source(
        &course.database,
        &course.program.summary.id,
        "Custard notes",
        CREME_BRULEE,
    )
    .await;
    let outline = course.text("course_outline", json!({})).await;
    let name = named_after(&outline, "Custard notes ");

    let reads = course
        .read_through("read_course_source", json!({ "source": name }), 640)
        .await;

    let mut stretches = String::new();
    for read in &reads {
        let SourceBody::Passages(found) = &read.body else {
            panic!("text, not passages")
        };
        let passage = found.passages.first().expect("a stretch");
        let (start, end) = place_of(passage, &version);
        assert_eq!(
            CREME_BRULEE.get(start..end),
            Some(passage.source.content.as_str()),
            "a read placed its stretch other than by the source's bytes: {start}-{end}"
        );
        if let Some(resume) = &read.read_on {
            assert_eq!(
                resume.arguments["offset"], end,
                "reading on starts where the stretch stopped"
            );
        }
        stretches.push_str(&passage.source.content);
    }
    assert!(reads.len() > 1, "a small allowance cuts the source");
    assert_eq!(stretches, CREME_BRULEE);

    let found = course
        .passages("search_course", json!({ "query": "caramel chalumeau" }))
        .await;
    let passage = found
        .passages
        .iter()
        .find(|passage| passage.source.document_id == format!("{COURSE_SOURCE_PREFIX}{version}"))
        .expect("the search finds the recipe");
    let (start, end) = place_of(passage, &version);
    assert_eq!(
        CREME_BRULEE.get(start..end),
        Some(passage.source.content.as_str()),
        "a search placed its passage other than by the source's bytes: {start}-{end}"
    );
}

/// A source with a page of blank lines in it is read on past them to its
/// end: a stretch of blank space is shown as any other.
#[tokio::test]
async fn a_source_read_on_through_a_page_of_blank_lines_reaches_its_end() {
    let course = course().await;
    let recipe = format!(
        "{CREME_BRULEE}{}Servir froid, le jour même.",
        "\n".repeat(90)
    );
    add_source(
        &course.database,
        &course.program.summary.id,
        "Custard notes",
        &recipe,
    )
    .await;
    let outline = course.text("course_outline", json!({})).await;
    let name = named_after(&outline, "Custard notes ");

    let reads = course
        .read_through("read_course_source", json!({ "source": name }), 640)
        .await;

    let shown: String = reads
        .iter()
        .flat_map(|read| match &read.body {
            SourceBody::Passages(found) => found
                .passages
                .iter()
                .map(|passage| passage.source.content.as_str()),
            SourceBody::Text(text) => panic!("text, not passages: {text}"),
        })
        .collect();
    assert_eq!(shown, recipe, "a stretch of blank lines ended the reading");
}

/// What a model that reads a source gives the tool is the source's name; where
/// to read on from is the app's.
#[test]
fn reading_a_source_takes_only_the_source_s_name() {
    let definition = super::tools::definitions()
        .into_iter()
        .find(|definition| definition.name == "read_course_source")
        .expect("the tool is offered");
    let properties = definition.parameters["properties"]
        .as_object()
        .expect("properties");
    assert_eq!(properties.keys().collect::<Vec<_>>(), ["source"]);
}

#[tokio::test]
async fn the_outline_names_what_the_learner_finished_and_the_sources() {
    let course = course().await;
    let lesson = course.lesson(0, 0);
    sqlx::query("UPDATE learning_lessons SET completed=1 WHERE id=?")
        .bind(&lesson)
        .execute(&course.pool)
        .await
        .expect("the lesson finishes");

    let outline = course.text("course_outline", json!({})).await;

    assert!(outline.contains("Module 1: Module 0"), "{outline}");
    assert!(
        outline.contains("1.1 Lesson 0-0 [finished] [l1]"),
        "{outline}"
    );
    assert!(outline.contains("1.2 Lesson 0-1 [l2]"), "{outline}");
    assert!(outline.contains("Search notes [r2]"), "{outline}");
    assert!(!outline.contains(&lesson), "{outline}");
    assert!(!outline.contains(&course.version), "{outline}");
}

#[tokio::test]
async fn due_reviews_shows_fronts_and_never_answers() {
    let course = course().await;
    let card = course.save_card("What does k flatten?").await;

    let due = course.text("due_reviews", json!({})).await;

    assert!(due.contains("- [c1]\n  What does k flatten?"), "{due}");
    assert!(
        !due.contains(&card),
        "a card is shown by its name only: {due}"
    );
    assert!(!due.contains("The hidden answer"), "{due}");
}

#[tokio::test]
async fn due_reviews_says_how_many_it_had_no_room_for() {
    let course = course().await;
    for number in 0..12 {
        course.save_card(&format!("Question {number}")).await;
    }
    let result = course
        .turn()
        .await
        .execute_tool(FunctionCall::new(id(), "due_reviews", json!({})), 300)
        .await
        .expect("it runs");
    let due = result.data.expect("a result");
    let due = due.as_str().expect("text");
    assert!(due.chars().count() <= 300, "{}", due.chars().count());
    assert!(due.contains("more did not fit"), "{due}");
}

#[test]
fn due_reviews_come_from_across_modules() {
    let card = |id: &str, group: &str| DueCard {
        id: id.into(),
        front: String::new(),
        options: vec![],
        group: group.into(),
    };
    let mixed: Vec<String> = interleaved(vec![
        card("a1", "module-a"),
        card("a2", "module-a"),
        card("a3", "module-a"),
        card("b1", "module-b"),
        card("c1", "module-c"),
    ])
    .into_iter()
    .map(|card| card.id)
    .collect();
    assert_eq!(mixed, ["a1", "b1", "c1", "a2", "a3"]);
}

#[tokio::test]
async fn a_card_answered_in_the_tutor_is_a_review_in_recall() {
    let course = course().await;
    let card = course.save_card("What does k flatten?").await;
    let recall = LearningRecallRepository::new(course.database.clone());
    let program = course.program.summary.id.clone();
    assert_eq!(
        recall.workspace(&program).await.expect("cards").due_count,
        1
    );
    let name = course.ask("What does k flatten?").await;

    let recorded = course
        .text("record_recall", json!({ "card": name, "rating": "good" }))
        .await;

    assert!(recorded.contains("Cards still due: 0"), "{recorded}");
    let workspace = recall.workspace(&program).await.expect("cards");
    assert_eq!(workspace.due_count, 0, "the Recall badge goes down");
    let scheduled = &workspace.cards[0].scheduler;
    assert_eq!(scheduled.review_count, 1);
    assert!(scheduled.stability.is_some(), "FSRS has its memory");
    assert!(scheduled.interval_days >= 1);
    let reviews: i64 = sqlx::query_scalar("SELECT count(*) FROM study_reviews WHERE card_id=?")
        .bind(&card)
        .fetch_one(&course.pool)
        .await
        .expect("the review row");
    assert_eq!(reviews, 1);
}

/// A second rating of the same answer, a regenerated reply's or a card the
/// tutor never asked, must not move the schedule twice.
#[tokio::test]
async fn a_card_that_is_not_due_keeps_its_schedule() {
    let course = course().await;
    let card = course.save_card("What does k flatten?").await;
    let name = course.ask("What does k flatten?").await;
    let rate = json!({ "card": name, "rating": "good" });
    course.text("record_recall", rate.clone()).await;
    let reviewed = course.schedule(&card).await;

    let again = course.call("record_recall", rate).await;

    assert!(!again.success);
    assert!(
        again.error_message.expect("why").contains("not due"),
        "the model is told why"
    );
    assert_eq!(course.schedule(&card).await, reviewed);
}

/// A review is an answer to a question: a rating for a card nobody asked is a
/// guess, and it would move the card as a real answer does. What a reply says
/// is the tutor's own prose: only `ask_card` records an asking.
#[tokio::test]
async fn a_card_the_tutor_never_asked_with_ask_card_keeps_its_schedule() {
    let course = course().await;
    let card = course.save_card("What does k flatten?").await;
    let name = course.card_name("What does k flatten?").await;
    let before = course.schedule(&card).await;
    reply(
        &course.pool,
        &course.conversation,
        1,
        "What does k flatten?",
    )
    .await;

    let result = course
        .call("record_recall", json!({ "card": name, "rating": "good" }))
        .await;

    assert!(!result.success);
    assert!(
        result.error_message.expect("why").contains("ask_card"),
        "the model is told how to ask it"
    );
    assert_eq!(course.schedule(&card).await, before);
}

/// A card asked in one turn is rated in the next by the name it had, and it
/// has that name in the next turn's facts.
#[tokio::test]
async fn a_card_asked_in_one_turn_is_rated_in_the_next_by_the_name_it_had() {
    let course = course().await;
    let card = course.save_card("What does k flatten?").await;
    course.save_card("What does BM25 score?").await;
    let name = course.ask("What does BM25 score?").await;

    let block = course
        .turn()
        .await
        .context_block(4_000, true, None)
        .await
        .unwrap();
    assert!(
        block.contains(&format!("- {name}\n  What does BM25 score?")),
        "{block}"
    );
    course
        .text("record_recall", json!({ "card": name, "rating": "easy" }))
        .await;

    assert_eq!(course.schedule(&card).await.0, 0, "the other card waits");
}

/// An asking counts for the card as it was then: after a review the card has
/// to be asked again.
#[tokio::test]
async fn a_card_must_be_asked_again_after_its_review() {
    let course = course().await;
    let card = course.save_card("What does k flatten?").await;
    let name = course.ask("What does k flatten?").await;
    let rate = json!({ "card": name, "rating": "good" });
    course.text("record_recall", rate.clone()).await;
    sqlx::query("UPDATE study_cards SET due_at=0 WHERE id=?")
        .bind(&card)
        .execute(&course.pool)
        .await
        .expect("the card falls due again");
    let before = course.schedule(&card).await;

    let result = course.call("record_recall", rate.clone()).await;

    assert!(!result.success);
    assert!(result.error_message.expect("why").contains("ask_card"));
    assert_eq!(course.schedule(&card).await, before);
    course.text("ask_card", json!({ "card": name })).await;
    course.text("record_recall", rate).await;
    assert_eq!(course.schedule(&card).await.0, 2);
}

#[tokio::test]
async fn ask_card_gives_the_card_as_written_and_never_its_answer() {
    let course = course().await;
    course.save_card("What does k flatten?").await;
    let name = course.card_name("What does k flatten?").await;

    let asked = course.text("ask_card", json!({ "card": name })).await;

    assert!(asked.contains("What does k flatten?"), "{asked}");
    assert!(asked.contains(&name), "{asked}");
    assert!(!asked.contains("The hidden answer"), "{asked}");
}

#[tokio::test]
async fn ask_card_refuses_a_card_that_is_not_due() {
    let course = course().await;
    let card = course.save_card("What does k flatten?").await;
    let name = course.ask("What does k flatten?").await;
    course
        .text("record_recall", json!({ "card": name, "rating": "good" }))
        .await;
    let before = course.schedule(&card).await;

    let again = course.call("ask_card", json!({ "card": name })).await;

    assert!(!again.success);
    assert!(again.error_message.expect("why").contains("not due"));
    assert_eq!(course.schedule(&card).await, before);
}

#[tokio::test]
async fn record_recall_refuses_a_name_that_names_nothing() {
    let course = course().await;
    for written in ["[c9]".to_string(), id()] {
        let message = course
            .refusal(
                "record_recall",
                json!({ "card": written, "rating": "good" }),
                "card",
            )
            .await;
        assert!(message.contains(&written), "{message}");
    }
}

#[tokio::test]
async fn record_recall_refuses_a_rating_it_cannot_read() {
    let course = course().await;
    let card = course.save_card("What does k flatten?").await;
    let name = course.ask("What does k flatten?").await;
    let before = course.schedule(&card).await;
    course
        .refusal(
            "record_recall",
            json!({ "card": name, "rating": "pretty good" }),
            "rating",
        )
        .await;
    let missing = course.call("record_recall", json!({ "card": name })).await;
    assert!(!missing.success, "a flashcard needs its rating");
    assert_eq!(course.schedule(&card).await, before);
}

#[tokio::test]
async fn a_multiple_choice_card_is_rated_by_the_option_the_learner_chose() {
    let course = course().await;
    let card = course
        .save_choice_card(
            "Which flattens the top ranks?",
            &["A smaller k", "A larger k"],
            1,
        )
        .await;

    let due = course.text("due_reviews", json!({})).await;
    assert!(due.contains("[o1] A smaller k"), "{due}");
    assert!(due.contains("[o2] A larger k"), "{due}");
    let name = course.ask("Which flattens the top ranks?").await;

    let unsaid = course
        .call("record_recall", json!({ "card": name, "rating": "good" }))
        .await;
    assert!(!unsaid.success, "the option decides the rating");

    course
        .text(
            "record_recall",
            json!({ "card": name, "rating": "easy", "option": "[o1]" }),
        )
        .await;
    assert_eq!(
        course.rating_of(&card).await,
        "again",
        "a wrong choice is a miss"
    );
}

/// The option is named, not counted: the one the learner chose is the one
/// whose name is written, however the card's list is numbered.
#[tokio::test]
async fn a_multiple_choice_option_names_the_option_and_not_its_position() {
    let course = course().await;
    let card = course
        .save_choice_card(
            "Which flattens the top ranks?",
            &["A smaller k", "A larger k"],
            1,
        )
        .await;
    let name = course.card_name("Which flattens the top ranks?").await;
    let asked = course.text("ask_card", json!({ "card": name })).await;
    let option = name_before(&asked, "A larger k");

    course
        .text("record_recall", json!({ "card": name, "option": option }))
        .await;

    assert_eq!(course.rating_of(&card).await, "good");
}

#[tokio::test]
async fn an_option_of_another_card_is_refused() {
    let course = course().await;
    course
        .save_choice_card("Which is larger?", &["Ten", "Two"], 0)
        .await;
    course
        .save_choice_card("Which is smaller?", &["Seven", "Three"], 1)
        .await;
    let larger = course.card_name("Which is larger?").await;
    course.text("ask_card", json!({ "card": larger })).await;
    let smaller = course.card_name("Which is smaller?").await;
    let asked = course.text("ask_card", json!({ "card": smaller })).await;
    let foreign = name_before(&asked, "Seven");

    let result = course
        .call(
            "record_recall",
            json!({ "card": larger, "option": foreign }),
        )
        .await;

    assert!(!result.success);
    assert!(result.error_message.expect("why").contains("another card"));
}

#[tokio::test]
async fn save_card_cites_its_source_and_joins_the_recall_deck() {
    let course = course().await;
    let outline = course.text("course_outline", json!({})).await;
    let source = named_after(&outline, "Search notes ");
    let saved = course
        .text(
            "save_card",
            json!({
                "question": "What does a larger k do?",
                "answer": "It flattens the weight of the top ranks.",
                "sources": [source],
            }),
        )
        .await;
    let name = named_after(&saved, "as card ");
    assert!(!saved.contains(&course.version), "{saved}");

    let workspace = LearningRecallRepository::new(course.database.clone())
        .workspace(&course.program.summary.id)
        .await
        .expect("cards");
    let card = workspace.cards.first().expect("the card");
    assert_eq!(
        card.source_version_ids,
        std::slice::from_ref(&course.version)
    );
    assert_eq!(workspace.due_count, 1, "the tutor can ask it at once");
    course.text("ask_card", json!({ "card": name })).await;
    course
        .text("record_recall", json!({ "card": name, "rating": "hard" }))
        .await;
    assert_eq!(course.schedule(&card.id).await.0, 1);
}

#[tokio::test]
async fn save_card_refuses_a_card_with_no_citation_when_the_course_has_sources() {
    let course = course().await;
    let result = course
        .call(
            "save_card",
            json!({ "question": "Q?", "answer": "A.", "sources": [] }),
        )
        .await;
    assert!(!result.success);
    assert!(result.error_message.expect("why").contains("source"));

    let outside = id();
    let message = course
        .refusal(
            "save_card",
            json!({ "question": "Q?", "answer": "A.", "sources": [outside] }),
            "sources",
        )
        .await;
    assert!(
        message.contains(&outside),
        "a source outside the course is refused by what was written: {message}"
    );
}

/// What the model writes for `sources` is a list of the names it was shown: a
/// number, a name nothing was shown under and a bare name are each refused in
/// words that name the parameter and what was written.
#[tokio::test]
async fn save_card_refuses_sources_that_are_not_a_list_of_shown_names() {
    let course = course().await;
    let outline = course.text("course_outline", json!({})).await;
    let shown = named_after(&outline, "Search notes ");
    for (written, shown_back) in [
        (json!([3]), "3".to_string()),
        (json!(["[r9]"]), "[r9]".to_string()),
        (json!(shown), shown.clone()),
    ] {
        let message = course
            .refusal(
                "save_card",
                json!({ "question": "Q?", "answer": "A.", "sources": written }),
                "sources",
            )
            .await;
        assert!(message.contains(&shown_back), "{message}");
    }
}

#[tokio::test]
async fn save_note_adds_the_summary_to_the_lesson_s_note() {
    let course = course().await;
    let lesson = course.lesson(0, 1);
    let outline = course.text("course_outline", json!({})).await;
    let name = named_after(&outline, "Lesson 0-1 ");
    let saved = course
        .text(
            "save_note",
            json!({ "summary": "Fusion adds up reciprocal ranks.", "lesson": name }),
        )
        .await;
    assert!(saved.contains("Lesson 0-1"), "{saved}");
    assert_eq!(course.notes_written.load(Ordering::SeqCst), 1);

    let memory = LearningRepository::new(course.database.clone())
        .memory_state(&course.program.summary.id)
        .await
        .expect("the notebook");
    let (noted, note_id) = memory.lesson_notes.first().expect("the note");
    assert_eq!(noted, &lesson);
    let notes = DailyNotesRepository::new(course.database.clone());
    let note = notes.get(note_id).await.expect("the note");
    assert!(note.content.contains("Fusion adds up reciprocal ranks."));

    course
        .text(
            "save_note",
            json!({ "summary": "And k flattens them.", "lesson": name }),
        )
        .await;
    let note = notes.get(note_id).await.expect("the note");
    assert!(
        note.content.contains("Fusion adds up reciprocal ranks.")
            && note.content.contains("And k flattens them."),
        "a later summary adds to the earlier one: {}",
        note.content
    );
}

#[tokio::test]
async fn save_note_without_a_lesson_uses_the_lesson_the_learner_is_on() {
    let course = course().await;
    course
        .text("save_note", json!({ "summary": "In my own words." }))
        .await;
    let memory = LearningRepository::new(course.database.clone())
        .memory_state(&course.program.summary.id)
        .await
        .expect("the notebook");
    let (noted, _) = memory.lesson_notes.first().expect("the note");
    assert_eq!(noted, &course.lesson(0, 0));
}

#[tokio::test]
async fn a_turn_s_first_passages_carry_the_course_label_and_fit_their_room() {
    let course = course().await;
    let turn = course.turn().await;
    let found = turn.passages("rank fusion", 20_000).await.unwrap();
    assert!(!found.is_empty());
    assert!(
        found[0].label.contains("Search notes"),
        "{}",
        found[0].label
    );
    assert!(
        turn.passages("rank fusion", 10).await.unwrap().is_empty(),
        "a passage that does not fit is left out"
    );
}

/// A lesson only focuses what the tutor reads: the first passages come from the
/// sources it cites, falling back on the whole course, and the tools still
/// reach everything.
#[tokio::test]
async fn a_chat_on_a_lesson_reads_the_sources_it_cites_first() {
    let course = course().await;
    let other = add_source(
        &course.database,
        &course.program.summary.id,
        "Other notes",
        "Rank fusion also appears in this other source.",
    )
    .await;
    let versions = |found: &[SourcePassage]| -> Vec<String> {
        found
            .iter()
            .map(|passage| {
                passage
                    .source
                    .document_id
                    .trim_start_matches(COURSE_SOURCE_PREFIX)
                    .to_string()
            })
            .collect()
    };

    course.open_on(&course.lesson(0, 0)).await;
    let found = course
        .turn()
        .await
        .passages("rank fusion", 20_000)
        .await
        .unwrap();
    assert_eq!(versions(&found), std::slice::from_ref(&course.version));
    let whole_course = course
        .passages("search_course", json!({ "query": "rank fusion" }))
        .await;
    assert!(
        versions(&whole_course.passages).contains(&other),
        "the tool reaches the whole course"
    );

    course.open_on(&course.lesson(1, 0)).await;
    let found = course
        .turn()
        .await
        .passages("rank fusion", 20_000)
        .await
        .unwrap();
    assert!(
        versions(&found).contains(&other),
        "a lesson that cites nothing reads the whole course"
    );
}

async fn reply(pool: &SqlitePool, conversation: &str, sequence: i64, text: &str) {
    sqlx::query("INSERT INTO conversation_messages (id,conversation_id,role,content,tokens,created_at,status,sequence) VALUES (?,?,'assistant',?,1,'2026-11-01T00:00:00Z','completed',?)")
        .bind(id())
        .bind(conversation)
        .bind(text)
        .bind(sequence)
        .execute(pool)
        .await
        .expect("the reply saves");
}

#[tokio::test]
async fn each_turn_carries_the_cards_due_and_the_replies_since_the_last_check() {
    let course = course().await;
    course.save_card("What does k flatten?").await;
    course.save_card("What does BM25 score?").await;
    reply(
        &course.pool,
        &course.conversation,
        1,
        "Fusion sums ranks [1].\n\nWhat does k do?",
    )
    .await;
    reply(
        &course.pool,
        &course.conversation,
        2,
        "Right: it flattens them [1].",
    )
    .await;
    reply(
        &course.pool,
        &course.conversation,
        3,
        "BM25 scores terms [2].",
    )
    .await;

    let block = course
        .turn()
        .await
        .context_block(4_000, true, None)
        .await
        .unwrap();

    assert!(
        block.contains("Course: A generic learning program."),
        "{block}"
    );
    assert!(block.contains("Cards due now: 2."), "{block}");
    assert!(
        block.contains("since you last asked the learner a question: 2."),
        "{block}"
    );
    assert!(block.contains("Lessons finished: 0 of 4."), "{block}");
    assert!(
        block.contains("Current lesson: Module 0 › Lesson 0-0."),
        "{block}"
    );
}

/// Tool results are gone by the next turn, so the name a card is rated by has
/// to come with the turn that rates it.
#[tokio::test]
async fn each_turn_shows_the_next_due_cards_by_name_and_never_their_answers() {
    let course = course().await;
    let card = course.save_card("What does k flatten?").await;

    let block = course
        .turn()
        .await
        .context_block(4_000, true, None)
        .await
        .unwrap();

    assert!(block.contains("- [c1]\n  What does k flatten?"), "{block}");
    assert!(!block.contains(&card), "{block}");
    assert!(!block.contains("The hidden answer"), "{block}");
    assert!(
        !course
            .turn()
            .await
            .context_block(4_000, false, None)
            .await
            .unwrap()
            .contains("- [c1]"),
        "a turn without tools cannot rate one"
    );
}

#[tokio::test]
async fn a_turn_shows_a_few_due_cards_and_counts_them_all() {
    let course = course().await;
    for number in 0..7 {
        course.save_card(&format!("Question {number}")).await;
    }

    let block = course
        .turn()
        .await
        .context_block(4_000, true, None)
        .await
        .unwrap();

    assert!(block.contains("Cards due now: 7."), "{block}");
    assert_eq!(block.matches("- [c").count(), 5, "{block}");
}

#[test]
fn a_chat_opened_from_a_lesson_names_it_and_a_turn_without_tools_says_so() {
    let facts = TurnFacts {
        title: "Search".into(),
        focus: Some(("Ranking › Fusion".into(), "Explain fusion".into())),
        sections: Some((
            "Ranking › Fusion".into(),
            vec!["How fusion works".into(), "When to tune k".into()],
        )),
        ..TurnFacts::default()
    };
    let block = render_context(&facts, false, 4_000);
    assert!(
        block.contains("opened from the lesson Ranking › Fusion"),
        "{block}"
    );
    assert!(block.contains("Explain fusion"), "{block}");
    assert!(
        block.contains("Sections of Ranking › Fusion: How fusion works, When to tune k."),
        "{block}"
    );
    assert!(block.contains("cannot call tools"), "{block}");
    let with_tools = render_context(&facts, true, 4_000);
    assert!(with_tools.contains("read_lesson"), "{with_tools}");
    assert!(with_tools.contains("search_course"), "{with_tools}");
    assert!(render_context(&facts, true, 12).chars().count() <= 12);
}

#[tokio::test]
async fn read_lesson_returns_sections_or_unprepared_notice_without_internal_ids() {
    let course = course().await;
    let default_read = course.text("read_lesson", json!({})).await;
    assert!(
        default_read.contains("Module 0 › Lesson 0-0"),
        "{default_read}"
    );
    assert!(
        default_read.contains("## Fusion (explanation)"),
        "{default_read}"
    );
    assert!(default_read.contains("Body"), "{default_read}");

    let outline = course.text("course_outline", json!({})).await;
    let second_lesson = named_after(&outline, "1.2 Lesson 0-1 ");
    let explicit_read = course
        .text("read_lesson", json!({ "lesson": second_lesson }))
        .await;
    assert!(
        explicit_read.contains("Module 0 › Lesson 0-1"),
        "{explicit_read}"
    );
    assert!(
        explicit_read.contains("This lesson has not been prepared yet."),
        "{explicit_read}"
    );
}

/// A lesson of bread, so no section's text is about software.
async fn course_with_bread_sections() -> Course {
    let course = course().await;
    course
        .add_section(
            1,
            "Kneading",
            &"Work the dough until it springs back. ".repeat(16),
        )
        .await;
    course
        .add_section(
            2,
            "Proofing",
            &"Let the dough rise until it doubles. ".repeat(16),
        )
        .await;
    course
}

#[tokio::test]
async fn a_section_is_read_by_the_name_the_turn_s_facts_or_a_read_showed() {
    let course = course_with_bread_sections().await;
    let facts = course
        .turn()
        .await
        .context_block(4_000, true, None)
        .await
        .unwrap();
    assert!(
        facts.contains(
            "Sections of Module 0 › Lesson 0-0: Fusion [e1], Kneading [e2], Proofing [e3]."
        ),
        "{facts}"
    );

    let by_facts = course
        .text(
            "read_lesson",
            json!({ "section": named_after(&facts, "Kneading ") }),
        )
        .await;
    assert!(
        by_facts.contains("## Kneading (explanation) [e2]"),
        "{by_facts}"
    );
    assert!(by_facts.contains("springs back"), "{by_facts}");
    assert!(!by_facts.contains("Proofing"), "{by_facts}");

    let whole = course.text("read_lesson", json!({})).await;
    let proofing = named_after(&whole, "## Proofing (explanation) ");
    let outline = course.text("course_outline", json!({})).await;
    let same_lesson = named_after(&outline, "1.1 Lesson 0-0 ");
    let by_read = course
        .text(
            "read_lesson",
            json!({ "section": proofing, "lesson": same_lesson }),
        )
        .await;
    assert!(by_read.contains("rise until it doubles"), "{by_read}");
    assert!(!by_read.contains("springs back"), "{by_read}");
}

/// A name the model wrote for a section is refused in words that name the
/// parameter and what it wrote, so it can write the right one.
#[tokio::test]
async fn a_section_the_model_names_wrongly_is_tool_error_text() {
    let course = course_with_bread_sections().await;
    let outline = course.text("course_outline", json!({})).await;
    let first_lesson = named_after(&outline, "1.1 Lesson 0-0 ");

    for (written, shown, why) in [
        (
            json!(first_lesson),
            first_lesson.as_str(),
            "a name of another kind",
        ),
        (json!("[e9]"), "[e9]", "a name nothing was shown under"),
        (json!(2), "2", "a position instead of a name"),
    ] {
        let message = course
            .refusal("read_lesson", json!({ "section": written }), "section")
            .await;
        assert!(message.contains(shown), "{why}: {message}");
    }
}

/// A section's name says which lesson it is in, so the model cannot ask for it
/// from another.
#[tokio::test]
async fn a_lesson_and_a_section_that_disagree_are_refused_naming_both() {
    let course = course_with_bread_sections().await;
    let outline = course.text("course_outline", json!({})).await;
    let second_lesson = named_after(&outline, "1.2 Lesson 0-1 ");
    let whole = course.text("read_lesson", json!({})).await;
    let kneading = named_after(&whole, "## Kneading (explanation) ");

    let message = course
        .refusal(
            "read_lesson",
            json!({ "section": kneading, "lesson": second_lesson }),
            "section",
        )
        .await;

    assert!(message.contains(&kneading), "{message}");
    assert!(message.contains(&second_lesson), "{message}");
}

/// A second lesson, prepared, with a section of its own.
async fn prepare_glazing(course: &Course) {
    sqlx::query("INSERT INTO learning_blocks(lesson_id,ordinal,kind,title,body,source_ids_json) VALUES(?,0,'explanation','Glazing',?,'[]')")
        .bind(course.lesson(0, 1))
        .bind("Dip the bisque ware and let the glaze dry before firing.")
        .execute(&course.pool)
        .await
        .expect("the section saves");
    sqlx::query("UPDATE learning_lessons SET preparation = 'ready' WHERE id = ?")
        .bind(course.lesson(0, 1))
        .execute(&course.pool)
        .await
        .expect("the lesson marks ready");
}

#[tokio::test]
async fn a_section_named_alone_is_read_from_its_own_lesson_whichever_lesson_the_chat_is_on() {
    let course = course_with_bread_sections().await;
    prepare_glazing(&course).await;
    let whole = course.text("read_lesson", json!({})).await;
    let kneading = named_after(&whole, "## Kneading (explanation) ");
    course.open_on(&course.lesson(0, 1)).await;

    let read = course
        .text("read_lesson", json!({ "section": kneading }))
        .await;

    assert!(read.contains("Lesson 0-0"), "{read}");
    assert!(read.contains("springs back"), "{read}");
    assert!(!read.contains("Glazing"), "{read}");
    let own = course.text("read_lesson", json!({})).await;
    assert!(
        own.contains("Glazing"),
        "the chat's own lesson is read when none is named: {own}"
    );
}

/// What a read shows is one lesson as it was read, whatever the course did
/// since the turn first looked at it.
#[tokio::test]
async fn a_read_shows_each_section_under_its_own_title_after_the_lesson_changed_under_the_turn() {
    let course = course_with_bread_sections().await;
    let turn = course.turn().await;
    turn.program().await.expect("the turn has read the course");
    sqlx::query("DELETE FROM learning_blocks WHERE lesson_id = ? AND ordinal = 0")
        .bind(course.lesson(0, 0))
        .execute(&course.pool)
        .await
        .expect("the first section goes");

    let read = turn
        .execute_tool(FunctionCall::new(id(), "read_lesson", json!({})), 20_000)
        .await
        .expect("it runs");

    assert!(read.success, "{:?}", read.error_message);
    let text = read.data.expect("a result");
    let text = text.as_str().expect("text");
    let (_, kneading) = text.split_once("## Kneading").expect("a section");
    let (kneading, proofing) = kneading.split_once("## Proofing").expect("the next");
    assert!(kneading.contains("springs back"), "{text}");
    assert!(!kneading.contains("Body"), "{text}");
    assert!(proofing.contains("rise until it doubles"), "{text}");
    assert!(!text.contains("## Fusion"), "{text}");
}

/// A check's case, and its reveal, which a check keeps back from the learner
/// until they answer.
const QUESTION: &str = "What decides how far the water rises on a quarter moon?";
const REVEAL: &str = "Neap tides come when the sun and the moon pull at right angles.";

async fn course_with_a_check() -> Course {
    let course = course_with_bread_sections().await;
    let body = format!("{QUESTION}\n\n{CHECK_REVEAL}\n\n{REVEAL}");
    sqlx::query("INSERT INTO learning_blocks(lesson_id,ordinal,kind,title,body,source_ids_json) VALUES(?,3,'check','A check',?,'[]')")
        .bind(course.lesson(0, 0))
        .bind(body)
        .execute(&course.pool)
        .await
        .expect("the check saves");
    course
}

/// The text of a read that is not passages.
fn text_of(read: &SourceResult) -> &str {
    match &read.body {
        SourceBody::Text(text) => text,
        SourceBody::Passages(_) => panic!("passages, not text"),
    }
}

/// What a cut read gives, with each stretch's closing note left off: each is
/// cut where the call that reads on says the next starts, the last at `whole`'s end.
fn joined(reads: &[SourceResult], whole: &str) -> String {
    let mut joined = String::new();
    for read in reads {
        let start = joined.len();
        let end = read.read_on.as_ref().map_or(whole.len(), |resume| {
            let offset = resume.arguments["offset"].as_u64();
            usize::try_from(offset.expect("an offset the app owns")).expect("a place")
        });
        let stretch = text_of(read)
            .get(..end - start)
            .expect("a stretch stops at a character, where the next starts");
        joined.push_str(stretch);
    }
    joined
}

#[tokio::test]
async fn a_lesson_cut_to_a_small_allowance_reads_on_to_a_checks_answer_key() {
    let course = course_with_a_check().await;
    let whole = course.text("read_lesson", json!({})).await;
    assert!(whole.contains(REVEAL), "{whole}");

    let reads = course.read_through("read_lesson", json!({}), 700).await;

    assert!(reads.len() > 1, "{} stretches", reads.len());
    for read in &reads {
        assert!(text_of(read).chars().count() <= 700, "{}", text_of(read));
    }
    let joined = joined(&reads, &whole);
    assert_eq!(joined, whole, "nothing between the stretches is lost");
    assert!(joined.contains(REVEAL));
}

#[tokio::test]
async fn one_section_cut_to_a_small_allowance_reads_on_to_its_end() {
    let course = course_with_bread_sections().await;
    let whole = course.text("read_lesson", json!({})).await;
    let kneading = named_after(&whole, "## Kneading (explanation) ");
    let section = course
        .text("read_lesson", json!({ "section": kneading }))
        .await;

    let reads = course
        .read_through("read_lesson", json!({ "section": kneading }), 450)
        .await;

    assert!(reads.len() > 1, "{} stretches", reads.len());
    assert_eq!(joined(&reads, &section), section);
    let resume = reads[0].read_on.as_ref().expect("a cut read goes on");
    assert_eq!(resume.tool, "read_lesson");
    assert_eq!(
        resume.arguments["section"], kneading,
        "it reads on the same section, not the lesson"
    );
}

/// A section in accented words is read on from where each stretch stopped,
/// so no letter between two stretches is lost or shown twice.
#[tokio::test]
async fn a_section_in_accented_words_reads_on_without_losing_a_letter() {
    let course = course().await;
    course.add_section(1, "Caramel", CREME_BRULEE).await;
    let lesson = course.text("read_lesson", json!({})).await;
    let caramel = named_after(&lesson, "## Caramel (explanation) ");
    let section = course
        .text("read_lesson", json!({ "section": caramel }))
        .await;

    let reads = course
        .read_through("read_lesson", json!({ "section": caramel }), 300)
        .await;

    assert!(reads.len() > 1, "{} stretches", reads.len());
    assert_eq!(
        joined(&reads, &section),
        section,
        "a letter between two stretches was lost or shown twice"
    );
}

#[tokio::test]
async fn an_outline_cut_to_a_small_allowance_reads_on_to_its_later_lessons() {
    let course = course().await;
    for (harbour, (module, lesson)) in [(0, 0), (0, 1), (1, 0), (1, 1)].into_iter().enumerate() {
        sqlx::query("UPDATE learning_lessons SET title = ? WHERE id = ?")
            .bind(format!(
                "Reading the tide table of harbour {harbour} in the long survey of the coast"
            ))
            .bind(course.lesson(module, lesson))
            .execute(&course.pool)
            .await
            .expect("the lesson is retitled");
    }
    let whole = course.text("course_outline", json!({})).await;
    let last = named_after(&whole, "harbour 3 in the long survey of the coast ");

    let reads = course.read_through("course_outline", json!({}), 320).await;

    assert!(reads.len() > 1, "{} stretches", reads.len());
    assert!(
        !text_of(&reads[0]).contains(&last),
        "the last lesson is not in the first stretch"
    );
    let joined = joined(&reads, &whole);
    assert_eq!(joined, whole);
    assert!(joined.contains(&last));
}

/// The tutor reads a check's answer key to judge the learner's answer, and is
/// told to hold it back until the learner has committed one.
#[tokio::test]
async fn a_checks_answer_key_comes_after_a_line_that_holds_it_back() {
    let course = course_with_a_check().await;

    let read = course.text("read_lesson", json!({})).await;

    let (_, after_question) = read.split_once(QUESTION).expect("the check's case");
    let (between, _) = after_question.split_once(REVEAL).expect("its answer key");
    assert!(
        !between.trim().is_empty(),
        "nothing tells the model to hold the key back: {read}"
    );
}

#[tokio::test]
async fn a_section_with_no_verified_text_says_so_instead_of_showing_nothing() {
    let course = course().await;
    course.add_section(1, "Kneading", "   \n  ").await;

    let read = course.text("read_lesson", json!({})).await;

    let (_, kneading) = read
        .split_once("## Kneading")
        .expect("the section is listed");
    let text: Vec<&str> = kneading.lines().skip(1).collect();
    assert!(
        !text.join("\n").trim().is_empty(),
        "the section is shown with nothing under it: {read}"
    );
}

/// Where a read starts is the app's: a call that carries one the app did not
/// write is refused for it, and not read from the start.
#[tokio::test]
async fn a_read_that_starts_nowhere_is_refused_naming_where() {
    let course = course().await;
    let message = course
        .refusal("read_lesson", json!({ "offset": "soon" }), "offset")
        .await;
    assert!(message.contains("soon"), "{message}");
}

/// A stretch that stops short ends with its note and then the line the turn adds
/// to say how to read on: with both it still fits the allowance, wherever in
/// the text it starts, so the turn never cuts what the read on would skip.
#[test]
fn a_stretch_read_from_anywhere_leaves_room_for_its_note_and_the_line_that_reads_on() {
    use super::stretch::Stretch;
    let text = "tide ".repeat(300);
    let handles = ToolHandles::unstored();
    let arguments = json!({});
    let line = CallView::new("read_lesson", &arguments, &handles).read_on_line("[m999]");
    for offset in [0, 1, 700, 1_020, 1_200, 1_300, 1_400, 1_499] {
        let stretch = Stretch::fitting(&text, offset, 500);
        let shown = format!("{}\n[{}]\n{line}", stretch.text(), stretch.note("lesson"));
        assert!(
            shown.chars().count() <= 500,
            "from {offset}: {} characters",
            shown.chars().count()
        );
    }
}

#[tokio::test]
async fn the_tutor_s_reads_run_together_and_its_writes_run_alone() {
    let course = course().await;
    let turn = course.turn().await;
    for tool in [
        "search_course",
        "read_course_source",
        "read_lesson",
        "course_outline",
        "due_reviews",
    ] {
        assert!(turn.owns_tool(tool) && turn.reads_only(tool), "{tool}");
    }
    for tool in ["ask_card", "record_recall", "save_card", "save_note"] {
        assert!(turn.owns_tool(tool) && !turn.reads_only(tool), "{tool}");
    }
    assert!(!turn.owns_tool("read_file"));

    let mut offered = Vec::new();
    turn.add_tools(&mut offered);
    turn.add_tools(&mut offered);
    assert_eq!(offered.len(), 9, "each tool once");
}

/// The model writes names it was shown and its own words: never an id, an
/// offset or a position.
#[test]
fn no_tool_asks_the_model_for_an_id_an_offset_or_a_position() {
    for definition in super::tools::definitions() {
        let properties = definition.parameters["properties"]
            .as_object()
            .expect("properties");
        for key in properties.keys() {
            assert!(
                ![
                    "card_id",
                    "source_id",
                    "source_ids",
                    "lesson_id",
                    "offset",
                    "selected_option"
                ]
                .contains(&key.as_str()),
                "{} takes {key}",
                definition.name
            );
            assert!(
                !["integer", "number"].contains(&properties[key]["type"].as_str().unwrap_or("")),
                "{} takes {key} as a number the model writes",
                definition.name
            );
        }
    }
}

/// A chat's names hold the tutor's things beside the library tools' things, so
/// no two of those kinds may share a prefix: the scope would refuse the second.
#[test]
fn the_tutor_s_kinds_and_the_library_tools_kinds_have_distinct_prefixes() {
    use super::names::{Card, Choice, Lesson, Section, Source};
    use lattice_core::application::services::model_contract::shown::Kind;
    use lattice_core::application::services::tool_handles as library;
    let prefixes = [
        Lesson::PREFIX,
        Source::PREFIX,
        Card::PREFIX,
        Choice::PREFIX,
        Section::PREFIX,
        library::Source::PREFIX,
        library::FolderFile::PREFIX,
        library::Document::PREFIX,
        library::Message::PREFIX,
        library::Picture::PREFIX,
        library::More::PREFIX,
    ];
    let distinct: std::collections::HashSet<_> = prefixes.iter().collect();
    assert_eq!(distinct.len(), prefixes.len(), "{prefixes:?}");
}

/// Nothing a tool shows holds an id of the app.
#[tokio::test]
async fn no_tool_result_shows_an_id() {
    let course = course().await;
    let card = course.save_card("What does k flatten?").await;
    let shown = [
        course.text("course_outline", json!({})).await,
        course.text("read_lesson", json!({})).await,
        course.text("due_reviews", json!({})).await,
        course.ask("What does k flatten?").await,
        serde_json::to_string(
            &course
                .passages("search_course", json!({ "query": "rank fusion" }))
                .await
                .passages
                .iter()
                .map(|passage| passage.label.clone())
                .collect::<Vec<_>>(),
        )
        .expect("labels"),
        course
            .turn()
            .await
            .context_block(4_000, true, None)
            .await
            .unwrap(),
    ]
    .join(
        "
",
    );
    for id in [
        card,
        course.version.clone(),
        course.lesson(0, 0),
        course.program.summary.id.clone(),
    ] {
        assert!(!shown.contains(&id), "{id} is shown: {shown}");
    }
}

/// What the model reads, byte for byte. The digest moves only when one of them
/// does, and then the tutor's evals run again (`evals/tutor`).
#[test]
fn the_tutor_s_prompt_and_tool_schemas_are_pinned() {
    use sha2::{Digest, Sha256};
    let templates: Vec<&str> = [CourseRole::Tutor, CourseRole::Tangent]
        .into_iter()
        .map(|role| {
            policy(role)
                .evidence_template
                .expect("a course turn's template")
        })
        .collect();
    let schemas = serde_json::to_string(&super::tools::definitions()).expect("the schemas");
    let digest = Sha256::digest(format!("{}\u{0}{schemas}", templates.join("\u{0}")));
    assert_eq!(
        format!("{digest:x}"),
        "ab8f53804317a35ae5bf6d53e52884906b14e1242628e75fc4fbcb2402773c59"
    );
}

/// A tutor must cite: every claim is checked as a chat's is, in a template
/// that asks for citations and carries the study methods.
#[test]
fn a_tutor_turn_cites_and_is_checked_as_a_chat_turn_is() {
    let policy = policy(CourseRole::Tutor);
    assert!(!policy.verifies_cited_only);
    assert!(policy.drops_session_talk);
    assert_eq!(policy.evidence_template, Some(TUTOR_TEMPLATE));
    assert!(policy.offers_library_tools, "it keeps a chat's tools");
    assert!(TUTOR_TEMPLATE.contains("{context}") && TUTOR_TEMPLATE.contains("{question}"));
    assert!(
        TUTOR_TEMPLATE.contains("put the bracketed label of the passage")
            && TUTOR_TEMPLATE.contains("[s1]")
    );
    for method in [
        "due_reviews",
        "ask_card",
        "record_recall",
        "save_card",
        "save_note",
        "mermaid",
    ] {
        assert!(TUTOR_TEMPLATE.contains(method), "{method}");
    }
    assert!(
        TUTOR_TEMPLATE.ends_with("Answer:"),
        "the learner's words end on the cue"
    );
}

/// A tangent's turn follows every rule of a tutor turn but its template: it
/// cites and is checked the same way, without the tutor's review session.
#[test]
fn a_tangent_turn_differs_from_a_tutor_turn_only_in_its_template() {
    let tutor = policy(CourseRole::Tutor);
    let tangent = policy(CourseRole::Tangent);
    assert_eq!(
        TurnSourcePolicy {
            evidence_template: tutor.evidence_template,
            ..tangent
        },
        tutor
    );
    let template = tangent.evidence_template.expect("a tangent's template");
    assert_ne!(template, TUTOR_TEMPLATE);
    assert!(template.contains("{context}") && template.contains("{question}"));
    assert!(
        template.contains("put the bracketed label of the passage") && template.contains("[s1]")
    );
    assert!(template.ends_with("Answer:"));
    for method in ["ask_card", "record_recall", "save_card"] {
        assert!(
            !template.contains(method),
            "a tangent runs no session: {method}"
        );
    }
}

/// The views a turn's tools change are what its tools say, once each, in the
/// order of the enum: the list a client reads again when a turn ends.
#[test]
fn the_views_a_course_turn_changes_are_the_ones_its_writing_tools_name() {
    use super::effects::CourseTurnEffect::{Notebook, PracticeDue, RecallCards};
    use super::tools::{tool_named, Access};
    let access = |tool: &str| tool_named(tool).expect("a course tool").access();

    assert_eq!(access("save_note"), Access::Writes(&[Notebook]));
    assert_eq!(
        access("save_card"),
        Access::Writes(&[RecallCards, PracticeDue])
    );
    assert_eq!(
        access("record_recall"),
        Access::Writes(&[RecallCards, PracticeDue])
    );
    assert_eq!(
        access("ask_card"),
        Access::Writes(&[]),
        "it records only that a card was asked, which no view of the course shows"
    );
    assert_eq!(
        super::course_turn_effects(),
        [Notebook, RecallCards, PracticeDue]
    );
}

/// A tool that changes a view of the course says which; a tool that reads
/// cannot, so no read leaves a view stale and none refreshes one for nothing.
#[test]
fn every_writing_tool_but_the_record_of_an_asking_names_a_view() {
    use super::tools::{definitions, tool_named, Access};
    let unnamed: Vec<String> = definitions()
        .into_iter()
        .filter(|definition| {
            tool_named(&definition.name).is_some_and(|tool| tool.access() == Access::Writes(&[]))
        })
        .map(|definition| definition.name)
        .collect();
    assert_eq!(unnamed, ["ask_card"]);
}

#[tokio::test]
async fn a_tutor_turn_whose_names_cannot_be_kept_fails() {
    let course = course().await;
    let names = KeptNames::new(Arc::new(UnkeptNames))
        .open(&course.conversation)
        .await
        .expect("the chat's names are readable");
    let turn = course.turn_on(names).await;

    let error = turn
        .execute_tool(FunctionCall::new(id(), "course_outline", json!({})), 20_000)
        .await
        .expect_err("an outline whose lesson names were not kept fails the turn");

    assert!(
        error.to_string().contains("the names could not be written"),
        "{error}"
    );
}

#[tokio::test]
async fn saved_deep_dives_and_their_sources_are_visible_to_the_tutor() {
    use crate::lessons::ready_lesson::deepening::section_sha256;
    use crate::repository::NewDeepDive;

    let course = course().await;
    let lesson_id = course.lesson(0, 0);
    let deep_source = add_source(
        &course.database,
        &course.program.summary.id,
        "Deep dive notes",
        "Harmonic decay governs how reciprocal rank fusion weights tail ranks.",
    )
    .await;
    let other_source = add_source(
        &course.database,
        &course.program.summary.id,
        "Unrelated notes",
        "Harmonic decay also appears in an uncited source.",
    )
    .await;

    let repo = LearningRepository::new(course.database.clone());
    repo.save_block_deep_dive(&NewDeepDive {
        program_id: &course.program.summary.id,
        lesson_id: &lesson_id,
        section_index: 0,
        section_sha256: &section_sha256("Fusion", "Body"),
        content: "### Why harmonic weights flatten outliers\n\nRank 1 contributes 1/(k+1) while tail ranks decay smoothly.",
        source_ids: std::slice::from_ref(&deep_source),
    })
    .await
    .expect("the deep dive saves");

    // 1. read_lesson includes the saved deep dive content beneath the section body.
    let read = course.text("read_lesson", json!({})).await;
    assert!(read.contains("#### Under the hood"), "{read}");
    assert!(
        read.contains("Rank 1 contributes 1/(k+1) while tail ranks decay smoothly."),
        "{read}"
    );

    // 2. A chat opened on the lesson focuses the deep dive's cited source and labels it with
    //    the lesson's module › lesson place (excluding uncited course sources).
    course.open_on(&lesson_id).await;
    let found = course
        .turn()
        .await
        .passages("harmonic decay", 20_000)
        .await
        .expect("focused passages");
    let versions: Vec<String> = found
        .iter()
        .map(|passage| {
            passage
                .source
                .document_id
                .trim_start_matches(COURSE_SOURCE_PREFIX)
                .to_string()
        })
        .collect();
    assert_eq!(versions, vec![deep_source.clone()]);
    let expected_place = format!(
        "{} › {}",
        course.program.modules[0].title, course.program.modules[0].lessons[0].title
    );
    assert!(
        found[0].label.contains(&expected_place),
        "expected deep-dive source label to carry lesson place `{expected_place}`: {}",
        found[0].label
    );
    assert!(
        !versions.contains(&other_source),
        "uncited source should not appear when focused lesson sources match"
    );
}
