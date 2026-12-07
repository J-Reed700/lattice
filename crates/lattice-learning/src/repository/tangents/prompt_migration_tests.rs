//! The migration that clears the prompts creating a tangent used to store, over
//! a database from before it: a course tangent loses exactly the system prompt
//! it was given, a course space exactly the prompt it was made with, and no
//! other conversation, space or prompt is touched.
use super::migration_harness::{database_before, exec, tides_course};
use sqlx::SqlitePool;

/// The migration under test.
const COURSE_TANGENT_PROMPTS: i64 = 20_261_204_000_000;

/// What creating a tangent stored as the conversation's system prompt: the
/// course, its goal, the place in it and the selected passage.
const GENERATED: &str = "You are an interactive AI study tutor for the course \"Tides\".\n\
Course Goal: Read a tide table\n\nCurrent Context:\n- Module: Reading tables\n  Summary: How a table is laid out\n\
- Lesson: High water\n  Objective: Find the next high water\n- Section: Neap tides\n\n\
The learner initiated this tangent from the following study guide passage:\n\"\"\"\nHigh water comes later each day.\n\"\"\"\n\
Help the learner explore their questions deeply while connecting insights back to the course concepts.";

/// What creating a tangent stored as the prompt of the course's space.
const GENERATED_SPACE: &str = "You are a study guide tutor for the course \"Tides\" (Goal: Read a tide table). \
Help the learner explore side-questions and tangents deeply while connecting insights back to the course curriculum.";

async fn conversation(pool: &SqlitePool, id: &str, prompt: Option<&str>, tangent: bool) {
    sqlx::query("INSERT INTO conversations (id, title, system_prompt, space_id) VALUES (?, ?, ?, 'space_learning_p1')")
        .bind(id)
        .bind(id)
        .bind(prompt)
        .execute(pool)
        .await
        .unwrap();
    if tangent {
        exec(
            pool,
            &format!("INSERT INTO learning_tangents (conversation_id, program_id, module_id, lesson_id, selected_text, created_at) VALUES ('{id}', 'p1', 'm1', 'l1', 'a passage', 1000)"),
        )
        .await;
    }
}

async fn space(pool: &SqlitePool, id: &str, prompt: Option<&str>) {
    sqlx::query("INSERT INTO conversation_spaces (id, name, space_prompt) VALUES (?, ?, ?)")
        .bind(id)
        .bind(id)
        .bind(prompt)
        .execute(pool)
        .await
        .unwrap();
}

async fn space_prompt_of(pool: &SqlitePool, id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT space_prompt FROM conversation_spaces WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn prompt_of(pool: &SqlitePool, id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT system_prompt FROM conversations WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_tangent_made_before_loses_the_prompt_creating_it_stored_and_nothing_else_does() {
    let (pool, migrator) = database_before(COURSE_TANGENT_PROMPTS).await;
    tides_course(&pool).await;
    let learner_prompt = "Answer in one paragraph, like a harbour pilot.";
    conversation(&pool, "generated", Some(GENERATED), true).await;
    conversation(&pool, "learners-own", Some(learner_prompt), true).await;
    conversation(&pool, "no-prompt", None, true).await;
    let added_to = format!("{GENERATED}\n\n{learner_prompt}");
    conversation(&pool, "added-to", Some(&added_to), true).await;
    // The same words on a conversation that is no course tangent are the
    // learner's to keep.
    conversation(&pool, "plain-chat", Some(GENERATED), false).await;

    migrator.run(&pool).await.unwrap();

    assert_eq!(prompt_of(&pool, "generated").await, None);
    assert_eq!(
        prompt_of(&pool, "learners-own").await.as_deref(),
        Some(learner_prompt),
        "a prompt the learner set on a tangent is theirs"
    );
    assert_eq!(prompt_of(&pool, "no-prompt").await, None);
    assert_eq!(
        prompt_of(&pool, "added-to").await.as_deref(),
        Some(added_to.as_str()),
        "a generated prompt the learner added to is theirs"
    );
    assert_eq!(
        prompt_of(&pool, "plain-chat").await.as_deref(),
        Some(GENERATED),
        "only a course tangent's generated prompt is cleared"
    );
}

#[tokio::test]
async fn a_course_space_made_before_loses_the_prompt_creating_a_tangent_wrote_and_nothing_else_does(
) {
    let (pool, migrator) = database_before(COURSE_TANGENT_PROMPTS).await;
    let learner_prompt = "Keep every answer under three sentences.";
    space(&pool, "space_learning_p1", Some(GENERATED_SPACE)).await;
    space(&pool, "space_learning_p2", Some(learner_prompt)).await;
    space(&pool, "space_learning_p3", None).await;
    let added_to = format!("{GENERATED_SPACE}\n{learner_prompt}");
    space(&pool, "space_learning_p5", Some(&added_to)).await;
    // Another space with a prompt of its own, and a space that is no course's
    // with the very same words: neither is the migration's to clear. The second
    // id differs from a course space's only where the prefix has an underscore.
    space(&pool, "space_notes", Some(learner_prompt)).await;
    space(&pool, "spaceXlearningXp4", Some(GENERATED_SPACE)).await;

    migrator.run(&pool).await.unwrap();

    assert_eq!(space_prompt_of(&pool, "space_learning_p1").await, None);
    assert_eq!(
        space_prompt_of(&pool, "space_learning_p2").await.as_deref(),
        Some(learner_prompt),
        "a prompt the learner set on a course space is theirs"
    );
    assert_eq!(space_prompt_of(&pool, "space_learning_p3").await, None);
    assert_eq!(
        space_prompt_of(&pool, "space_learning_p5").await.as_deref(),
        Some(added_to.as_str()),
        "a generated prompt the learner added to is theirs"
    );
    assert_eq!(
        space_prompt_of(&pool, "space_notes").await.as_deref(),
        Some(learner_prompt)
    );
    assert_eq!(
        space_prompt_of(&pool, "spaceXlearningXp4").await.as_deref(),
        Some(GENERATED_SPACE),
        "only a course space's generated prompt is cleared"
    );
}
