use lattice_core::application::ports::forge::ForgeUser;
use lattice_core::domain::git_review::forge::ChangeRequestState;
use serde_json::json;

use super::*;

#[test]
fn an_opened_request_is_open_or_draft_and_every_other_state_is_its_own() {
    assert_eq!(state_of("opened", false), ChangeRequestState::Open);
    assert_eq!(state_of("opened", true), ChangeRequestState::Draft);
    assert_eq!(state_of("merged", false), ChangeRequestState::Merged);
    assert_eq!(state_of("closed", false), ChangeRequestState::Closed);
    // Locked is closed while a merge is prepared.
    assert_eq!(state_of("locked", false), ChangeRequestState::Closed);
}

#[test]
fn a_draft_flag_never_hides_that_a_request_is_merged_or_closed() {
    assert_eq!(state_of("merged", true), ChangeRequestState::Merged);
    assert_eq!(state_of("closed", true), ChangeRequestState::Closed);
    assert_eq!(state_of("locked", true), ChangeRequestState::Closed);
}

#[test]
fn a_state_gitlab_adds_later_is_taken_as_open() {
    assert_eq!(state_of("something_new", false), ChangeRequestState::Open);
}

fn request(extra: serde_json::Value) -> MergeRequest {
    let mut value = json!({ "iid": 3, "title": "t", "state": "opened" });
    if let Some(extra) = extra.as_object() {
        for (key, field) in extra {
            value[key] = field.clone();
        }
    }
    serde_json::from_value(value).unwrap()
}

#[test]
fn either_draft_flag_makes_a_draft() {
    assert!(request(json!({ "draft": true })).is_draft());
    // GitLab before 14.0 sent only the old name.
    assert!(request(json!({ "work_in_progress": true })).is_draft());
    assert!(!request(json!({ "draft": false, "work_in_progress": false })).is_draft());
    assert!(!request(json!({})).is_draft());
}

#[test]
fn a_null_where_a_list_or_a_flag_belongs_reads_as_empty_or_false() {
    let mr: MergeRequest = serde_json::from_value(json!({
        "iid": 3,
        "title": null,
        "description": null,
        "state": "opened",
        "draft": null,
        "work_in_progress": null,
        "labels": null,
        "reviewers": null,
        "author": null,
        "diff_refs": null,
        "head_pipeline": null,
        "source_branch": null,
    }))
    .unwrap();
    assert_eq!(mr.title, "");
    assert!(mr.labels.is_empty() && mr.reviewers.is_empty());
    assert!(!mr.is_draft());
    assert!(mr.diff_refs.is_none() && mr.head_pipeline.is_none() && mr.author.is_none());
}

#[test]
fn fields_this_adapter_doesnt_read_are_ignored() {
    let discussion: Discussion = serde_json::from_value(json!({
        "id": "abc123",
        "individual_note": false,
        "something_new": { "nested": [1, 2, 3] },
        "notes": [{
            "id": 5,
            "type": "DiffNote",
            "body": "Looks odd.",
            "noteable_iid": 3,
            "attachment": null,
            "position": null,
        }],
    }))
    .unwrap();
    assert_eq!(discussion.id, "abc123");
    assert_eq!(discussion.notes.len(), 1);
    assert!(discussion.notes[0].position.is_none());
    assert!(!discussion.notes[0].system && !discussion.notes[0].resolvable);
}

#[test]
fn a_user_becomes_a_forge_user_and_a_blank_name_is_none() {
    let user: User = serde_json::from_value(json!({
        "id": 7,
        "username": "alice",
        "name": "  ",
        "avatar_url": "https://gitlab.example.com/uploads/alice.png",
        "web_url": "https://gitlab.example.com/alice",
    }))
    .unwrap();
    let forge: ForgeUser = (&user).into();
    assert_eq!(forge.login, "alice");
    assert_eq!(forge.name, None);
    assert_eq!(
        forge.avatar_url.as_deref(),
        Some("https://gitlab.example.com/uploads/alice.png")
    );
    assert_eq!(
        forge.web_url.as_deref(),
        Some("https://gitlab.example.com/alice")
    );
    assert_eq!(user.id, 7);
}

#[test]
fn a_missing_author_is_the_ghost() {
    assert_eq!(author(None).login, "ghost");
    let user: User = serde_json::from_value(json!({ "username": "bob", "name": "Bob" })).unwrap();
    assert_eq!(author(Some(&user)).login, "bob");
    assert_eq!(author(Some(&user)).name.as_deref(), Some("Bob"));
}

#[test]
fn a_tree_entry_reads_its_type_and_a_diff_entry_its_modes() {
    let entry: TreeEntry = serde_json::from_value(json!({
        "id": "a".repeat(40),
        "name": "main.rs",
        "type": "blob",
        "path": "src/main.rs",
        "mode": "100644",
    }))
    .unwrap();
    assert_eq!(
        (entry.kind.as_str(), entry.name.as_str()),
        ("blob", "main.rs")
    );
    assert_eq!(entry.mode.as_deref(), Some("100644"));

    let diff: DiffEntry = serde_json::from_value(json!({
        "old_path": "a",
        "new_path": "b",
        "a_mode": "100644",
        "b_mode": "100755",
        "new_file": false,
        "renamed_file": true,
        "deleted_file": false,
        "diff": null,
    }))
    .unwrap();
    assert!(diff.renamed_file && diff.diff.is_empty());
    assert_eq!(diff.b_mode.as_deref(), Some("100755"));
}
