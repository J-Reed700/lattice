//! A copy of a conversation carries the state other features keep for it, and
//! commits or fails together with it.

use super::*;
use crate::features::conversation::repository::BranchRepository;
use crate::features::conversation::tangent_dto::CreateTangentRequestDto;
use async_trait::async_trait;
use lattice_core::application::ports::ConversationCopies;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::{Database, WriteTx};
use std::sync::{Arc, Mutex};

/// What one copy asked its owner of state to keep: the source, the copy, and
/// how many messages the copy opened with.
type Kept = (String, String, u32);

/// Records each copy it is asked to keep, writes to the copy inside the
/// transaction, and then fails when told to.
struct Recorder {
    seen: Mutex<Vec<Kept>>,
    fails: bool,
}

impl Recorder {
    fn new(fails: bool) -> Arc<Self> {
        Arc::new(Self {
            seen: Mutex::new(Vec::new()),
            fails,
        })
    }

    fn seen(&self) -> Vec<Kept> {
        self.seen.lock().unwrap().clone()
    }
}

#[async_trait]
impl ConversationCopies for Recorder {
    async fn keep(
        &self,
        tx: &mut WriteTx,
        source_id: &str,
        copy_id: &str,
        inherited_messages: u32,
    ) -> Result<()> {
        self.seen
            .lock()
            .unwrap()
            .push((source_id.into(), copy_id.into(), inherited_messages));
        sqlx::query("UPDATE conversations SET title = 'kept' WHERE id = ?")
            .bind(copy_id)
            .execute(&mut **tx)
            .await?;
        if self.fails {
            return Err(AppError::InvalidState("keep failed".into()));
        }
        Ok(())
    }
}

fn branches_with(pool: &SqlitePool, recorder: &Arc<Recorder>) -> BranchRepository {
    BranchRepository::new(Database::new(pool.clone()), recorder.clone())
}

async fn title_of(pool: &SqlitePool, id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT title FROM conversations WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_fork_and_a_continuation_hand_the_state_what_the_copy_inherited_in_their_transaction() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = seed_thread(&pool).await;
    let recorder = Recorder::new(false);
    let branches = branches_with(&pool, &recorder);

    branches
        .fork(&parent, Some("m2"), "branch", "Branch")
        .await
        .unwrap();
    branches
        .create_continuation(&parent, "next", "Next", "Summary", "{}")
        .await
        .unwrap();

    assert_eq!(
        recorder.seen(),
        vec![
            (parent.clone(), "branch".to_string(), 2),
            (parent, "next".to_string(), 1),
        ]
    );
    assert_eq!(title_of(&pool, "branch").await.as_deref(), Some("kept"));
    assert_eq!(title_of(&pool, "next").await.as_deref(), Some("kept"));
}

#[tokio::test]
async fn a_message_tangent_inherits_the_messages_it_copied() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = seed_thread(&pool).await;
    let recorder = Recorder::new(false);
    let branches = branches_with(&pool, &recorder);

    let tangent = branches
        .create_tangent(CreateTangentRequestDto {
            conversation_id: parent.clone(),
            message_id: "m2".into(),
            selected_text: "first answer".into(),
        })
        .await
        .unwrap();

    assert_eq!(recorder.seen(), vec![(parent, tangent.conversation_id, 2)]);
}

#[tokio::test]
async fn state_that_fails_to_copy_rolls_the_copy_back() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = seed_thread(&pool).await;
    let recorder = Recorder::new(true);
    let branches = branches_with(&pool, &recorder);

    assert!(branches
        .fork(&parent, None, "branch", "Branch")
        .await
        .is_err());
    assert!(branches
        .create_continuation(&parent, "next", "Next", "Summary", "{}")
        .await
        .is_err());

    assert_eq!(recorder.seen().len(), 2);
    assert_eq!(title_of(&pool, "branch").await, None);
    assert_eq!(title_of(&pool, "next").await, None);
    assert_eq!(message_ids(&pool, "branch").await.len(), 0);
}
