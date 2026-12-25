use super::*;
use lattice_core::application::ports::forge::{ForgeThreadId, ForgeUser};
use lattice_core::domain::git_review::forge_position::DiffPosition;
use lattice_core::domain::git_review::{
    capture, AnchorStatus, CommentKind, LineSpan, RepoPath, Side, SnapshotId,
};

fn person(login: &str) -> ForgeUser {
    ForgeUser {
        login: login.to_owned(),
        name: None,
        avatar_url: None,
        web_url: None,
    }
}

fn theirs(id: &str, who: &str, body: &str, at: i64) -> ForgeComment {
    ForgeComment {
        id: id.to_owned(),
        author: person(who),
        body: body.to_owned(),
        suggestion: None,
        suggestion_span: None,
        created_at: at,
        updated_at: at,
        url: Some(format!("https://host.example/c/{id}")),
    }
}

fn thread(id: &str, comments: Vec<ForgeComment>) -> ForgeThread {
    ForgeThread {
        id: ForgeThreadId::new(id),
        url: Some(format!("https://host.example/t/{id}")),
        position: DiffPosition::file(RepoPath::parse("src/a.rs").unwrap(), None),
        commit: None,
        resolved: false,
        outdated: false,
        comments,
    }
}

fn placed(line: u32) -> Placed {
    Placed {
        anchor: capture(
            SnapshotId::parse("s1").unwrap(),
            Side::Head,
            RepoPath::parse("src/a.rs").unwrap(),
            LineSpan::new(line, 1).unwrap(),
            None,
            "one\ntwo\nthree\nfour\n",
        )
        .unwrap(),
        status: AnchorStatus::Current,
    }
}

fn imported(thread: ForgeThread, line: u32) -> Imported {
    Imported {
        thread,
        placed: placed(line),
    }
}

fn review() -> ReviewId {
    ReviewId::parse("r1").unwrap()
}

fn counter() -> impl FnMut() -> String {
    let mut next = 0;
    move || {
        next += 1;
        format!("id-{next}")
    }
}

fn run(stored: &[Discussion], imported: &[Imported], truncated: bool) -> ThreadWrites {
    merge(
        stored,
        imported,
        truncated,
        &review(),
        Some("me"),
        &mut counter(),
    )
}

/// A thread as the first sync stores it.
fn stored_thread(thread: &ForgeThread, line: u32) -> Discussion {
    let mut ids = counter();
    let mut made = created(&imported(thread.clone(), line), &review(), &mut ids).unwrap();
    // Different ids from the ones a later run makes.
    made.id = DiscussionId::parse("stored-d").unwrap();
    for (position, comment) in made.comments.iter_mut().enumerate() {
        comment.id = CommentId::parse(&format!("stored-c{position}")).unwrap();
    }
    made
}

fn local_reply(id: &str, published_as: Option<&str>, at: i64) -> Comment {
    let mut reply = Comment::by_user(
        CommentId::parse(id).unwrap(),
        CommentKind::Comment,
        CommentBody::parse("Good point").unwrap(),
        None,
        at,
    );
    if let Some(forge_id) = published_as {
        reply.publish = PublishState::Published;
        reply.forge_comment_id = Some(forge_id.to_owned());
    }
    reply
}

#[test]
fn a_new_thread_is_imported_with_who_wrote_each_comment_and_where_it_is() {
    let held = thread(
        "T1",
        vec![
            theirs("c1", "bob", "Should this clamp?", 10),
            theirs("c2", "alice", "Yes", 20),
        ],
    );
    let writes = run(&[], &[imported(held, 2)], false);
    assert_eq!(writes.inserts.len(), 1);
    assert!(writes.updates.is_empty() && writes.deletes.is_empty());
    let made = &writes.inserts[0];
    assert_eq!(made.origin, Origin::Forge);
    assert_eq!(made.forge_thread_id.as_deref(), Some("T1"));
    assert_eq!(made.forge_url.as_deref(), Some("https://host.example/t/T1"));
    assert_eq!(made.state, DiscussionState::Open);
    assert_eq!(made.anchor.lines, LineSpan::new(2, 1).unwrap());
    assert_eq!((made.created_at, made.updated_at), (10, 20));
    assert_eq!(made.comments.len(), 2);
    let first = &made.comments[0];
    assert_eq!(first.author, Author::Forge);
    assert_eq!(first.publish, PublishState::Published);
    assert_eq!(first.forge_comment_id.as_deref(), Some("c1"));
    assert_eq!(
        first
            .forge_author
            .as_ref()
            .map(|author| author.login.as_str()),
        Some("bob")
    );
    assert_eq!(
        first.forge_url.as_deref(),
        Some("https://host.example/c/c1")
    );
    assert_eq!(made.validate(), Ok(()));
}

#[test]
fn a_resolved_thread_imports_resolved() {
    let mut held = thread("T1", vec![theirs("c1", "bob", "Fixed", 10)]);
    held.resolved = true;
    let writes = run(&[], &[imported(held, 1)], false);
    assert_eq!(writes.inserts[0].state, DiscussionState::Resolved);
}

#[test]
fn syncing_what_is_already_stored_changes_nothing() {
    let held = thread("T1", vec![theirs("c1", "bob", "Hi", 10)]);
    let stored = stored_thread(&held, 2);
    let writes = run(&[stored], &[imported(held, 2)], false);
    assert!(writes.is_empty(), "{writes:?}");
}

#[test]
fn a_new_reply_and_a_resolved_thread_update_the_stored_one() {
    let first = thread("T1", vec![theirs("c1", "bob", "Hi", 10)]);
    let stored = stored_thread(&first, 2);
    let mut now = thread(
        "T1",
        vec![
            theirs("c1", "bob", "Hi", 10),
            theirs("c2", "alice", "Hello", 30),
        ],
    );
    now.resolved = true;
    let writes = run(std::slice::from_ref(&stored), &[imported(now, 2)], false);
    assert_eq!(writes.updates.len(), 1);
    let update = &writes.updates[0];
    assert_eq!(update.before, stored);
    assert_eq!(update.after.state, DiscussionState::Resolved);
    assert_eq!(update.after.comments.len(), 2);
    assert_eq!(update.after.updated_at, 30);
    assert_eq!(update.anchor, None, "the lines did not move");
}

#[test]
fn a_comment_edited_on_the_host_is_edited_here_and_one_deleted_there_goes() {
    let first = thread(
        "T1",
        vec![
            theirs("c1", "bob", "Hi", 10),
            theirs("c2", "bob", "Oops", 20),
        ],
    );
    let stored = stored_thread(&first, 2);
    let mut edited = theirs("c1", "bob", "Hi there", 10);
    edited.updated_at = 50;
    let now = thread("T1", vec![edited]);
    let writes = run(&[stored], &[imported(now, 2)], false);
    let after = &writes.updates[0].after;
    assert_eq!(after.comments.len(), 1);
    assert_eq!(after.comments[0].body.as_str(), "Hi there");
    assert_eq!(after.comments[0].edited_at, Some(50));
}

#[test]
fn a_thread_that_moved_on_the_host_moves_here() {
    let held = thread("T1", vec![theirs("c1", "bob", "Hi", 10)]);
    let stored = stored_thread(&held, 2);
    let writes = run(&[stored], &[imported(held, 3)], false);
    let update = &writes.updates[0];
    let moved = update.anchor.as_ref().unwrap();
    assert_eq!(moved.anchor.lines, LineSpan::new(3, 1).unwrap());
    assert_eq!(update.after.anchor, moved.anchor);
}

#[test]
fn the_persons_replies_stay_when_the_thread_is_synced() {
    let held = thread("T1", vec![theirs("c1", "bob", "Hi", 10)]);
    let mut stored = stored_thread(&held, 2);
    stored.comments.push(local_reply("mine", None, 15));
    let now = thread(
        "T1",
        vec![
            theirs("c1", "bob", "Hi", 10),
            theirs("c9", "carol", "Also", 40),
        ],
    );
    let writes = run(&[stored], &[imported(now, 2)], false);
    let after = &writes.updates[0].after;
    let ids: Vec<&str> = after.comments.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(after.comments.len(), 3);
    assert!(ids.contains(&"mine"));
    assert_eq!(
        after.comments.last().map(|c| c.forge_comment_id.clone()),
        Some(Some("c9".to_owned())),
        "the new one is last, by time"
    );
}

#[test]
fn a_comment_the_person_published_is_not_copied_back_as_the_hosts() {
    let held = thread("T1", vec![theirs("c1", "bob", "Hi", 10)]);
    let mut stored = stored_thread(&held, 2);
    stored.comments.push(local_reply("mine", Some("c2"), 20));
    let now = thread(
        "T1",
        vec![
            theirs("c1", "bob", "Hi", 10),
            theirs("c2", "me", "Good point", 20),
        ],
    );
    let writes = run(&[stored], &[imported(now, 2)], false);
    let after = &writes.updates[0].after;
    assert_eq!(after.comments.len(), 2, "not copied back: {writes:?}");
    let mine = after.comment(&CommentId::parse("mine").unwrap()).unwrap();
    assert_eq!(mine.author, Author::User);
    assert_eq!(
        mine.forge_url.as_deref(),
        Some("https://host.example/c/c2"),
        "it links to where the host has it"
    );

    // With the link already kept, there is nothing to write.
    let mut linked = stored_thread(&held, 2);
    let mut own = local_reply("mine", Some("c2"), 20);
    own.forge_url = Some("https://host.example/c/c2".to_owned());
    linked.comments.push(own);
    let now = thread(
        "T1",
        vec![
            theirs("c1", "bob", "Hi", 10),
            theirs("c2", "me", "Good point", 20),
        ],
    );
    assert!(run(&[linked], &[imported(now, 2)], false).is_empty());
}

#[test]
fn a_comment_of_the_persons_that_the_host_holds_is_published_whatever_it_was_before() {
    // A review whose answer was lost leaves its comments pending, though
    // the host has them.
    let held = thread("T1", vec![theirs("c1", "bob", "Hi", 10)]);
    let mut stored = stored_thread(&held, 2);
    let mut waiting = local_reply("mine", Some("c2"), 20);
    waiting.publish = PublishState::Pending;
    stored.comments.push(waiting);
    let now = thread(
        "T1",
        vec![
            theirs("c1", "bob", "Hi", 10),
            theirs("c2", "me", "Good point", 20),
        ],
    );
    let writes = run(&[stored], &[imported(now, 2)], false);
    let after = &writes.updates[0].after;
    let mine = after.comment(&CommentId::parse("mine").unwrap()).unwrap();
    assert_eq!(mine.publish, PublishState::Published);
    assert_eq!(after.validate(), Ok(()));
}

/// A place on `path` for the discussion and thread that are there.
fn on_file(path: &str, mut thread: ForgeThread, line: u32) -> Imported {
    thread.position = DiffPosition::file(RepoPath::parse(path).unwrap(), None);
    let mut made = imported(thread, line);
    made.placed.anchor = capture(
        SnapshotId::parse("s1").unwrap(),
        Side::Head,
        RepoPath::parse(path).unwrap(),
        LineSpan::new(line, 1).unwrap(),
        None,
        "one\ntwo\nthree\nfour\n",
    )
    .unwrap();
    made
}

fn started_on(path: &str, id: &str, comment: Comment) -> Discussion {
    let mut anchor = placed(2).anchor;
    anchor.path = RepoPath::parse(path).unwrap();
    Discussion::start(
        DiscussionId::parse(id).unwrap(),
        review(),
        anchor,
        comment,
        10,
    )
    .unwrap()
}

#[test]
fn two_threads_that_hold_the_same_words_of_the_persons_are_each_their_own_discussions() {
    // GitLab reads a published comment back under another id, so it is
    // found by who wrote it and what it says; "Good point" on two files is
    // two comments.
    let a = started_on("src/a.rs", "d-a", local_reply("on-a", Some("draft-1"), 10));
    let b = started_on("src/b.rs", "d-b", local_reply("on-b", Some("draft-2"), 10));
    let thread_a = on_file(
        "src/a.rs",
        thread("T1", vec![theirs("n1", "me", "Good point", 10)]),
        2,
    );
    let thread_b = on_file(
        "src/b.rs",
        thread("T2", vec![theirs("n2", "me", "Good point", 10)]),
        2,
    );
    let writes = run(&[a, b], &[thread_a, thread_b], false);
    assert!(writes.inserts.is_empty(), "both are paired: {writes:?}");
    let paired: Vec<(&str, Option<&str>)> = writes
        .updates
        .iter()
        .map(|update| {
            (
                update.after.id.as_str(),
                update.after.forge_thread_id.as_deref(),
            )
        })
        .collect();
    assert_eq!(paired, vec![("d-a", Some("T1")), ("d-b", Some("T2"))]);
}

#[test]
fn a_thread_on_another_file_is_not_the_discussion_that_says_the_same_thing() {
    let a = started_on("src/a.rs", "d-a", local_reply("on-a", Some("draft-1"), 10));
    let thread_b = on_file(
        "src/b.rs",
        thread("T2", vec![theirs("n2", "me", "Good point", 10)]),
        2,
    );
    let writes = run(&[a], &[thread_b], false);
    assert_eq!(writes.inserts.len(), 1, "a new thread, not a's");
    assert!(writes.updates.is_empty());
}

#[test]
fn a_discussion_started_here_and_published_is_paired_with_its_thread_by_its_comment() {
    let mut local = Discussion::start(
        DiscussionId::parse("local-d").unwrap(),
        review(),
        placed(2).anchor,
        local_reply("mine", Some("c1"), 10),
        10,
    )
    .unwrap();
    local.updated_at = 10;
    let now = thread(
        "T9",
        vec![
            theirs("c1", "me", "Good point", 10),
            theirs("c2", "bob", "Thanks", 30),
        ],
    );
    let writes = run(&[local.clone()], &[imported(now, 3)], false);
    assert!(writes.inserts.is_empty(), "paired, not duplicated");
    let update = &writes.updates[0];
    assert_eq!(update.after.id, local.id);
    assert_eq!(update.after.origin, Origin::Forge);
    assert_eq!(update.after.forge_thread_id.as_deref(), Some("T9"));
    assert_eq!(update.after.comments.len(), 2);
    assert_eq!(
        update.after.anchor, local.anchor,
        "the lines it was made on are the person's, not the host's guess"
    );
    assert_eq!(update.after.validate(), Ok(()));
}

#[test]
fn a_comment_the_host_published_under_another_id_is_found_by_who_wrote_it_and_what_it_says() {
    // GitLab turns a draft note into a note with an id of its own.
    let held = thread("T1", vec![theirs("c1", "bob", "Hi", 10)]);
    let mut stored = stored_thread(&held, 2);
    stored
        .comments
        .push(local_reply("mine", Some("draft-5"), 20));
    let now = thread(
        "T1",
        vec![
            theirs("c1", "bob", "Hi", 10),
            theirs("note-77", "me", "Good point", 20),
        ],
    );
    let writes = run(&[stored.clone()], &[imported(now.clone(), 2)], false);
    let after = &writes.updates[0].after;
    assert_eq!(after.comments.len(), 2, "not shown twice");
    let mine = after.comment(&CommentId::parse("mine").unwrap()).unwrap();
    assert_eq!(mine.forge_comment_id.as_deref(), Some("note-77"));
    assert_eq!(mine.author, Author::User);

    // Someone else saying the same thing is someone else.
    let now = thread(
        "T1",
        vec![
            theirs("c1", "bob", "Hi", 10),
            theirs("note-78", "carol", "Good point", 20),
        ],
    );
    let writes = run(&[stored], &[imported(now, 2)], false);
    assert_eq!(writes.updates[0].after.comments.len(), 3);
}

#[test]
fn a_thread_the_host_dropped_is_deleted_unless_it_holds_replies_that_never_reached_it() {
    let held = thread("T1", vec![theirs("c1", "bob", "Hi", 10)]);
    let plain = stored_thread(&held, 2);
    let writes = run(std::slice::from_ref(&plain), &[], false);
    assert_eq!(writes.deletes, vec![plain.id.clone()]);

    let mut with_reply = stored_thread(&held, 2);
    with_reply.comments.push(local_reply("mine", None, 15));
    let writes = run(&[with_reply.clone()], &[], false);
    assert!(writes.deletes.is_empty());
    let after = &writes.updates[0].after;
    assert_eq!(after.origin, Origin::Local);
    assert_eq!(after.forge_thread_id, None);
    assert_eq!(after.comments.len(), 1);
    assert_eq!(after.comments[0].id.as_str(), "mine");
    assert_eq!(after.validate(), Ok(()));

    let mut published_reply = stored_thread(&held, 2);
    published_reply
        .comments
        .push(local_reply("mine", Some("c2"), 15));
    let writes = run(&[published_reply.clone()], &[], false);
    assert_eq!(
        writes.deletes,
        vec![published_reply.id],
        "a reply the host had goes with its thread"
    );
}

#[test]
fn a_list_the_host_cut_short_deletes_nothing() {
    let held = thread("T1", vec![theirs("c1", "bob", "Hi", 10)]);
    let stored = stored_thread(&held, 2);
    let writes = run(&[stored], &[], true);
    assert!(writes.is_empty());
}

#[test]
fn a_discussion_started_here_is_never_deleted_by_a_sync() {
    let local = Discussion::start(
        DiscussionId::parse("local-d").unwrap(),
        review(),
        placed(2).anchor,
        local_reply("mine", None, 10),
        10,
    )
    .unwrap();
    let writes = run(&[local], &[], false);
    assert!(writes.is_empty());
}

#[test]
fn a_comment_with_no_text_or_too_much_still_imports() {
    let mut only_suggestion = theirs("c1", "bob", "  ", 10);
    only_suggestion.suggestion = Some("let x = 1;\n".to_owned());
    let nothing = theirs("c2", "bob", "", 11);
    let huge = theirs("c3", "bob", &"x".repeat(CommentBody::MAX_BYTES + 10), 12);
    let writes = run(
        &[],
        &[imported(
            thread("T1", vec![only_suggestion, nothing, huge]),
            1,
        )],
        false,
    );
    let comments = &writes.inserts[0].comments;
    assert_eq!(comments.len(), 3);
    assert_eq!(comments[0].body.as_str(), SUGGESTION_ONLY);
    assert_eq!(
        comments[0].suggestion.as_ref().map(Suggestion::as_str),
        Some("let x = 1;\n")
    );
    assert_eq!(comments[1].body.as_str(), NO_TEXT);
    assert!(comments[2].body.as_str().ends_with(CUT_NOTE));
    assert!(comments[2].body.as_str().len() <= CommentBody::MAX_BYTES);
}

#[test]
fn an_author_the_host_did_not_name_is_a_ghost() {
    let writes = run(
        &[],
        &[imported(
            thread("T1", vec![theirs("c1", "  ", "Hi", 10)]),
            1,
        )],
        false,
    );
    assert_eq!(
        writes.inserts[0].comments[0]
            .forge_author
            .as_ref()
            .map(|author| author.login.as_str()),
        Some("ghost")
    );
}

#[test]
fn a_multi_byte_text_is_cut_on_a_character_not_in_the_middle_of_one() {
    let text = "é".repeat(CommentBody::MAX_BYTES);
    let writes = run(
        &[],
        &[imported(
            thread("T1", vec![theirs("c1", "bob", &text, 10)]),
            1,
        )],
        false,
    );
    assert!(writes.inserts[0].comments[0]
        .body
        .as_str()
        .ends_with(CUT_NOTE));
}
