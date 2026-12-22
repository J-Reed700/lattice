//! Memories held by the hidden conversations of the Memory Hub and the Memory
//! page, managed from an ordinary chat.

use super::knowledge::{request, setup};
use super::*;
use crate::features::conversation::repository::ConversationRepository;
use lattice_core::shared::persistence::Database;

#[tokio::test]
async fn hub_inbox_memories_can_be_verified_rescoped_and_dated_from_readable_pool_chat() {
    let (pool, repo) = setup().await;
    let inbox = "hub_inbox:space_general";
    sqlx::query(
        "INSERT INTO conversations(id, title, space_id, is_system_ledger) \
         VALUES (?, 'Memory Hub Inbox', 'space_general', 1)",
    )
    .bind(inbox)
    .execute(&pool)
    .await
    .unwrap();
    let item_id = remember_in(&pool, inbox, "pool").await;

    // Chat in another space cannot manage a space_general inbox item.
    let mut foreign = request("three", "verify");
    foreign.item_id = Some(item_id.clone());
    assert!(repo.knowledge(&foreign).await.is_err());

    // Chat in the same space can verify, set dates, and re-scope it.
    let mut verify = request("one", "verify");
    verify.item_id = Some(item_id.clone());
    repo.knowledge(&verify).await.unwrap();

    let mut dates = request("one", "dates");
    dates.item_id = Some(item_id.clone());
    dates.valid_from = Some("2026-01-01T00:00:00Z".into());
    dates.valid_until = Some("2027-01-01T00:00:00Z".into());
    repo.knowledge(&dates).await.unwrap();

    let mut scope = request("one", "scope");
    scope.item_id = Some(item_id.clone());
    scope.scope = Some("personal".into());
    repo.knowledge(&scope).await.unwrap();

    // Once personal, chat in another space can read and verify it too.
    let visible = repo.list_knowledge("three", 0, true).await.unwrap();
    assert_eq!(visible.items.len(), 1);
    assert_eq!(visible.items[0].id, item_id);
    assert_eq!(visible.items[0].scope, "personal");
    assert!(visible.items[0].verified_at.is_some());
    assert_eq!(
        visible.items[0].valid_from.as_deref(),
        Some("2026-01-01T00:00:00.000Z")
    );
    assert_eq!(
        visible.items[0].valid_until.as_deref(),
        Some("2027-01-01T00:00:00.000Z")
    );
    repo.knowledge(&foreign).await.unwrap();
}

#[tokio::test]
async fn memories_saved_on_the_memory_page_reach_only_chats_in_their_space() {
    let (pool, repo) = setup().await;
    let anchor = "manual_memory:space_general";
    sqlx::query(
        "INSERT INTO conversations(id, title, space_id, is_system_ledger) \
         VALUES (?, 'Saved Memories', 'space_general', 1)",
    )
    .bind(anchor)
    .execute(&pool)
    .await
    .unwrap();
    let item_id = remember_in(&pool, anchor, "pool").await;

    let same_space = repo.list_knowledge("one", 0, true).await.unwrap();
    assert!(same_space.items.iter().any(|item| item.id == item_id));
    let other_space = repo.list_knowledge("three", 0, true).await.unwrap();
    assert!(other_space.items.iter().all(|item| item.id != item_id));

    let mut foreign = request("three", "forget");
    foreign.item_id = Some(item_id.clone());
    assert!(repo.knowledge(&foreign).await.is_err());

    let mut forget = request("one", "forget");
    forget.item_id = Some(item_id.clone());
    repo.knowledge(&forget).await.unwrap();
    let after = repo.list_knowledge("one", 0, true).await.unwrap();
    assert!(after.items.iter().all(|item| item.id != item_id));
}

async fn remember_in(pool: &SqlitePool, conversation_id: &str, scope: &str) -> String {
    let repo = ConversationRepository::new(Database::new(pool.clone()));
    let mut r = request(conversation_id, "remember");
    r.text = Some("Hub inbox fact about release cadence.".into());
    r.scope = Some(scope.into());
    repo.knowledge(&r).await.unwrap().items[0].id.clone()
}
