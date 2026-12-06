//! A copy of a course chat, made through the branching port the container hands
//! the chat, is the same kind of course chat as its source: Learning's copies
//! are wired into the conversation feature's forks, continuations and tangents.
use super::Container;
use crate::features::conversation::chat::ports::{ChatStorage, ConversationBranches};
use crate::features::conversation::repository::ConversationRepository;
use crate::features::conversation::space_dto::ListConversationsExplorerQueryDto;
use crate::features::conversation::tangent_dto::CreateTangentRequestDto;
use crate::features::learning::repository::LearningRepository;
use crate::features::learning::tutor::{create_tutor_chat, CourseTurn, CreateTutorChatRequestDto};
use crate::tests::common::setup_test_container;
use lattice_core::application::ports::turn_source::{TurnSourcePolicy, TurnSourcePort};
use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::domain::conversation::MessageRole;
use lattice_core::shared::persistence::Database;
use lattice_learning::dto::{CreateLearningTangentRequestDto, LearningProgramStatus};
use std::collections::BTreeSet;
use std::sync::Arc;

/// What a course tangent registers: its course, module, lesson, section,
/// selected passage and the number of messages it inherited.
type Registration = (
    String,
    String,
    String,
    Option<i64>,
    Option<String>,
    String,
    i64,
);

const SELECTION: &str = "What decides the pace of a tide?";

struct Course {
    container: Container,
    db: Database,
    program: String,
    module: String,
    lesson: String,
    tutor: String,
    tangent: String,
    /// The course tangent's messages: the seeded passage, a question, a reply.
    tangent_messages: Vec<String>,
}

impl Course {
    async fn open() -> Course {
        let container = setup_test_container().await.expect("the container opens");
        let db = container.database().clone();
        let conversations = ConversationRepository::new(db.clone());
        let learning = LearningRepository::new(db.clone());
        let mut program = lattice_learning::test_support::fixture();
        program.summary.status = LearningProgramStatus::Active;
        learning.create(&program).await.expect("the course saves");
        let module = program.modules[0].id.clone();
        let tutor_lesson = program.modules[0].lessons[0].id.clone();
        let lesson = program.modules[0].lessons[1].id.clone();

        let tutor = create_tutor_chat(
            &db,
            &CreateTutorChatRequestDto {
                program_id: program.summary.id.clone(),
                lesson_id: Some(tutor_lesson),
                title: "Tutor".into(),
            },
        )
        .await
        .expect("the tutor chat saves");
        exchange(&conversations, &tutor).await;

        let tangent = learning
            .create_tangent(&CreateLearningTangentRequestDto {
                program_id: program.summary.id.clone(),
                module_id: module.clone(),
                lesson_id: lesson.clone(),
                section_index: Some(2),
                section_title: Some("Currents".into()),
                selected_text: SELECTION.into(),
            })
            .await
            .expect("the tangent opens")
            .conversation_id;
        exchange(&conversations, &tangent).await;
        let tangent_messages = conversations
            .get_messages(&tangent)
            .await
            .expect("the tangent's messages")
            .into_iter()
            .map(|message| message.id.to_string())
            .collect();
        Course {
            container,
            db,
            program: program.summary.id,
            module,
            lesson,
            tutor,
            tangent,
            tangent_messages,
        }
    }

    fn branches(&self) -> Arc<dyn ConversationBranches> {
        self.container.conversation_branches()
    }

    /// The course tangent's registration, when the conversation has one.
    async fn registration(&self, conversation: &str) -> Option<Registration> {
        let mut read = self.db.begin_read().await.expect("a read begins");
        let registration = sqlx::query_as(
            "SELECT program_id, module_id, lesson_id, section_index, section_title, \
                    selected_text, context_message_count \
             FROM learning_tangents WHERE conversation_id = ?",
        )
        .bind(conversation)
        .fetch_optional(&mut *read)
        .await
        .expect("the registration reads");
        read.commit().await.expect("the read ends");
        registration
    }

    /// What a copy of the course tangent registers when it shows `passage` and
    /// inherits `inherited` messages: the tangent's own section.
    fn section_of_the_tangent(&self, passage: &str, inherited: i64) -> Option<Registration> {
        Some((
            self.program.clone(),
            self.module.clone(),
            self.lesson.clone(),
            Some(2),
            Some("Currents".into()),
            passage.into(),
            inherited,
        ))
    }

    /// The conversation's own course columns.
    async fn bound_columns(&self, conversation: &str) -> (Option<String>, Option<String>) {
        let mut read = self.db.begin_read().await.expect("a read begins");
        let columns =
            sqlx::query_as("SELECT program_id, lesson_id FROM conversations WHERE id = ?")
                .bind(conversation)
                .fetch_one(&mut *read)
                .await
                .expect("the conversation reads");
        read.commit().await.expect("the read ends");
        columns
    }

    /// How the conversation's next turn treats its course: none for a plain
    /// chat, the tutor's for a tutor chat, the tangent's for a course tangent.
    async fn turn_policy(&self, conversation: &str) -> Option<TurnSourcePolicy> {
        CourseTurn::resolve(
            &self.db,
            None,
            conversation,
            Arc::new(|| {}),
            Arc::new(TurnNames::unstored()),
        )
        .await
        .expect("the binding reads")
        .map(|turn| turn.policy())
    }

    /// The conversations the Tutor tab lists for the course.
    async fn listed_in_the_tutor_tab(&self) -> BTreeSet<String> {
        ConversationRepository::new(self.db.clone())
            .list_conversations_explorer(ListConversationsExplorerQueryDto {
                space_id: None,
                program_id: Some(self.program.clone()),
                query: None,
                saved_only: None,
                bookmarked_only: None,
                pinned_only: None,
                has_message_bookmarks: None,
                include_archived: None,
                limit: None,
                offset: None,
            })
            .await
            .expect("the list reads")
            .conversations
            .into_iter()
            .map(|conversation| conversation.id)
            .collect()
    }

    /// The conversations the course lists as its tangents.
    async fn listed_as_tangents(&self) -> BTreeSet<String> {
        LearningRepository::new(self.db.clone())
            .list_tangents(Some(&self.program))
            .await
            .expect("the tangents list")
            .into_iter()
            .map(|tangent| tangent.conversation_id)
            .collect()
    }
}

/// A question and its reply, after whatever the conversation opened with.
async fn exchange(conversations: &ConversationRepository, conversation: &str) {
    for (role, content) in [
        (MessageRole::User, "And why then?"),
        (MessageRole::Assistant, "Because of the moon."),
    ] {
        conversations
            .add_message_with_status(conversation, role, content, 0, None, "completed")
            .await
            .expect("the message saves");
    }
}

fn ids<const N: usize>(ids: [&str; N]) -> BTreeSet<String> {
    ids.into_iter().map(str::to_owned).collect()
}

#[tokio::test]
async fn a_fork_and_a_continuation_of_a_tutor_chat_are_tutor_chats_of_the_course() {
    let course = Course::open().await;
    let branches = course.branches();
    let tutor_policy = course.turn_policy(&course.tutor).await;
    assert!(
        tutor_policy.is_some(),
        "the tutor chat runs as a course turn"
    );
    assert_ne!(
        tutor_policy,
        course.turn_policy(&course.tangent).await,
        "a tutor chat and a tangent treat the course differently"
    );

    branches
        .fork(&course.tutor, None, "tutor-fork", "Fork")
        .await
        .expect("the fork is written");
    branches
        .create_continuation(&course.tutor, "tutor-next", "Next", "Summary", "{}")
        .await
        .expect("the continuation is written");

    let source_columns = course.bound_columns(&course.tutor).await;
    for copy in ["tutor-fork", "tutor-next"] {
        assert_eq!(course.turn_policy(copy).await, tutor_policy, "{copy}");
        assert_eq!(course.bound_columns(copy).await, source_columns, "{copy}");
        assert_eq!(course.registration(copy).await, None, "{copy}");
    }
    assert_eq!(
        course.listed_in_the_tutor_tab().await,
        ids([&course.tutor, "tutor-fork", "tutor-next"]),
        "a tutor chat's fork and continuation are listed with it as the course's tutor chats"
    );
}

#[tokio::test]
async fn a_copy_of_a_course_tangent_is_a_tangent_of_the_same_section() {
    let course = Course::open().await;
    let branches = course.branches();
    let tangent_policy = course.turn_policy(&course.tangent).await;
    assert!(
        tangent_policy.is_some(),
        "the tangent runs as a course turn"
    );

    let [_, question, reply] = course.tangent_messages.as_slice() else {
        panic!(
            "the tangent holds three messages: {:?}",
            course.tangent_messages
        );
    };
    branches
        .fork(&course.tangent, Some(question), "tangent-fork", "Fork")
        .await
        .expect("the fork is written");
    branches
        .create_continuation(&course.tangent, "tangent-next", "Next", "Summary", "{}")
        .await
        .expect("the continuation is written");
    let nested_passage = "the moon";
    let message_tangent = branches
        .create_tangent(CreateTangentRequestDto {
            conversation_id: course.tangent.clone(),
            message_id: reply.clone(),
            selected_text: nested_passage.into(),
        })
        .await
        .expect("the message tangent is written")
        .conversation_id;

    assert_eq!(
        course.registration(&course.tangent).await,
        course.section_of_the_tangent(SELECTION, 1)
    );
    // A fork and a continuation show the tangent's passage; a message tangent
    // shows the passage it was opened on.
    for (copy, passage, inherited) in [
        ("tangent-fork", SELECTION, 2),
        ("tangent-next", SELECTION, 1),
        (message_tangent.as_str(), nested_passage, 3),
    ] {
        assert_eq!(
            course.registration(copy).await,
            course.section_of_the_tangent(passage, inherited),
            "{copy} registers the tangent's section, the passage it shows and what it inherited"
        );
        assert_eq!(course.turn_policy(copy).await, tangent_policy, "{copy}");
        assert_eq!(course.bound_columns(copy).await, (None, None), "{copy}");
    }
    assert_eq!(
        course.listed_as_tangents().await,
        ids([&course.tangent, "tangent-fork", "tangent-next"]),
        "a side thread is listed under the tangent it was branched from, not among the course's tangents"
    );
    assert_eq!(
        course.listed_in_the_tutor_tab().await,
        ids([&course.tutor]),
        "a course's tangents never fill its Tutor tab"
    );
}

#[tokio::test]
async fn a_copy_of_a_plain_chat_is_a_plain_chat() {
    let course = Course::open().await;
    let plain = ConversationRepository::new(course.db.clone())
        .create("Plain", None)
        .await
        .expect("the chat saves")
        .id
        .to_string();
    let branches = course.branches();

    branches
        .fork(&plain, None, "plain-fork", "Fork")
        .await
        .expect("the fork is written");
    branches
        .create_continuation(&plain, "plain-next", "Next", "Summary", "{}")
        .await
        .expect("the continuation is written");

    for copy in ["plain-fork", "plain-next"] {
        assert_eq!(course.turn_policy(copy).await, None, "{copy}");
        assert_eq!(course.registration(copy).await, None, "{copy}");
    }
}
