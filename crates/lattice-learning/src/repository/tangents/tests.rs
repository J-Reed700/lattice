//! Opening a tangent on a course's lesson, and listing the course's tangents.
use crate::dto::{CreateLearningTangentRequestDto, LearningProgramDto, LearningProgramStatus};
use crate::repository::LearningRepository;
use crate::test_support::{fixture, pool};
use lattice_core::shared::persistence::Database;
use sqlx::SqlitePool;
use std::collections::BTreeSet;

/// The passage each tangent here is opened on.
const PASSAGE: &str = "What decides the pace of a tide?";

/// An accepted course, its database and its repository.
struct Course {
    pool: SqlitePool,
    db: Database,
    repository: LearningRepository,
    program: LearningProgramDto,
}

async fn accepted_course() -> Course {
    let pool = pool().await.unwrap();
    let db = Database::new(pool.clone());
    let repository = LearningRepository::new(db.clone());
    let mut program = fixture();
    program.summary.status = LearningProgramStatus::Active;
    repository.create(&program).await.unwrap();
    Course {
        pool,
        db,
        repository,
        program,
    }
}

impl Course {
    /// Opens a tangent on the course's first lesson.
    async fn open_tangent(&self) -> String {
        self.repository
            .create_tangent(&CreateLearningTangentRequestDto {
                program_id: self.program.summary.id.clone(),
                module_id: self.program.modules[0].id.clone(),
                lesson_id: self.program.modules[0].lessons[0].id.clone(),
                section_index: None,
                section_title: None,
                selected_text: PASSAGE.into(),
            })
            .await
            .unwrap()
            .conversation_id
    }

    /// Adds a document of the learner's library to the course's sources.
    async fn add_library_document(&self, document: &str) {
        sqlx::query("INSERT INTO documents (id, file_path, file_name, size_bytes, modified_at, checksum) VALUES (?, ?, ?, 2048, '2026-01-01T00:00:00Z', ?)")
            .bind(document)
            .bind(format!("/notes/{document}.pdf"))
            .bind(format!("{document}.pdf"))
            .bind(format!("sum-{document}"))
            .execute(&self.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO learning_source_library (id, program_id, kind, origin, requested_url, freshness_policy, active_version_id, pending_version_id, revision, created_at, updated_at) VALUES (?, ?, 'document', ?, NULL, 'fixed', NULL, NULL, 0, 100, 100)")
            .bind(format!("library-{document}"))
            .bind(&self.program.summary.id)
            .bind(document)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    /// Adds a web page to the course's sources.
    async fn add_web_page(&self, url: &str) {
        sqlx::query("INSERT INTO learning_sources (id, program_id, title, url, excerpt, acquired_at) VALUES (?, ?, 'Tide notes', ?, 'How the tide turns', 100)")
            .bind(format!("version-{url}"))
            .bind(&self.program.summary.id)
            .bind(url)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    async fn linked_documents(&self, conversation: &str) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT document_id FROM conversation_documents WHERE conversation_id = ?",
        )
        .bind(conversation)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn linked_pages(&self, conversation: &str) -> Vec<String> {
        sqlx::query_scalar("SELECT url FROM conversation_web_sources WHERE conversation_id = ?")
            .bind(conversation)
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    async fn spaces_of(&self, document: &str) -> Vec<String> {
        sqlx::query_scalar("SELECT space_id FROM document_space_memberships WHERE document_id = ?")
            .bind(document)
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    /// Branches a side thread from the tangent's opening message, as the
    /// conversation feature writes one, and registers it as a copy of the
    /// tangent.
    async fn branch_side_thread(&self, tangent: &str, side: &str) {
        sqlx::query(
            "INSERT INTO conversations \
                 (id, title, space_id, tangent_parent_id, tangent_selection, \
                  tangent_context_message_count) \
             SELECT ?, 'the moon', space_id, id, 'the moon', 1 \
             FROM conversations WHERE id = ?",
        )
        .bind(side)
        .bind(tangent)
        .execute(&self.pool)
        .await
        .unwrap();
        let mut tx = self.db.begin_write().await.unwrap();
        LearningRepository::tangent_copies()
            .keep(&mut tx, tangent, side, 1)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    /// Promotes a side thread to a chat of its own, as the conversation feature
    /// does.
    async fn promote(&self, side: &str) {
        sqlx::query("UPDATE conversations SET tangent_parent_id = NULL WHERE id = ?")
            .bind(side)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    async fn listed(&self) -> BTreeSet<String> {
        self.repository
            .list_tangents(Some(&self.program.summary.id))
            .await
            .unwrap()
            .into_iter()
            .map(|tangent| tangent.conversation_id)
            .collect()
    }
}

#[tokio::test]
async fn a_new_tangent_links_none_of_the_courses_sources_and_moves_no_document() {
    let course = accepted_course().await;
    course.add_library_document("tide-tables").await;
    course.add_web_page("https://tides.example/neap").await;

    let tangent = course.open_tangent().await;

    assert_eq!(
        course.linked_documents(&tangent).await,
        Vec::<String>::new(),
        "a new tangent links no document: its turn reads the course's passages"
    );
    assert_eq!(
        course.linked_pages(&tangent).await,
        Vec::<String>::new(),
        "a new tangent links no web page: its turn reads the course's passages"
    );
    assert_eq!(
        course.spaces_of("tide-tables").await,
        Vec::<String>::new(),
        "opening a tangent puts no document of the course in the course's space"
    );
}

#[tokio::test]
async fn a_side_thread_of_a_tangent_is_listed_under_its_parent_until_it_is_promoted() {
    let course = accepted_course().await;
    let tangent = course.open_tangent().await;
    course.branch_side_thread(&tangent, "side").await;

    assert_eq!(
        course.listed().await,
        BTreeSet::from([tangent.clone()]),
        "a side thread is not one of the course's tangents while it is a side thread"
    );

    course.promote("side").await;

    assert_eq!(
        course.listed().await,
        BTreeSet::from([tangent, "side".to_string()])
    );
}

#[tokio::test]
async fn a_promoted_side_thread_shows_its_own_selection_instead_of_its_parents() {
    let course = accepted_course().await;
    let tangent = course.open_tangent().await;
    course.branch_side_thread(&tangent, "side").await;
    course.promote("side").await;

    // A plain fork, with no selection of its own, keeps the parent's.
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, tangent_parent_id, tangent_selection) \
         SELECT 'forked', title, space_id, NULL, NULL FROM conversations WHERE id = ?",
    )
    .bind(&tangent)
    .execute(&course.pool)
    .await
    .unwrap();
    let mut tx = course.db.begin_write().await.unwrap();
    LearningRepository::tangent_copies()
        .keep(&mut tx, &tangent, "forked", 1)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let listed = course
        .repository
        .list_tangents(Some(&course.program.summary.id))
        .await
        .unwrap();
    let selection_of = |id: &str| -> String {
        listed
            .iter()
            .find(|item| item.conversation_id == id)
            .expect("listed tangent")
            .selected_text
            .clone()
    };

    assert_eq!(selection_of(&tangent), PASSAGE);
    assert_eq!(selection_of("side"), "the moon");
    assert_eq!(selection_of("forked"), PASSAGE);
}
