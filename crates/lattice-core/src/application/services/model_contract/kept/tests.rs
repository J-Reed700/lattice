use super::super::shown::{Drawn, Kind};
use super::super::test_support::ClashingWith;
use super::*;
use serde_json::json;

struct Passage(&'static str);
struct Note(&'static str);

impl Kind for Passage {
    const PREFIX: &'static str = "s";
    const DRAWN: Drawn = Drawn::Number;
    type Ref = String;

    fn reference(&self) -> String {
        self.0.to_owned()
    }
}

impl Kind for Note {
    const PREFIX: &'static str = "n";
    const DRAWN: Drawn = Drawn::Name;
    type Ref = String;

    fn reference(&self) -> String {
        self.0.to_owned()
    }
}

fn passage(names: &TurnNames, id: &'static str) -> String {
    names.name(Passage(id)).unwrap().bracketed()
}

fn note(names: &TurnNames, id: &'static str) -> String {
    names.name(Note(id)).unwrap().bracketed()
}

fn store() -> Arc<MemoryNames> {
    Arc::new(MemoryNames::new())
}

fn kept(store: &Arc<MemoryNames>) -> KeptNames {
    KeptNames::new(store.clone())
}

#[tokio::test]
async fn names_survive_a_turn_and_are_the_same_in_the_next() {
    let store = store();
    let kept = kept(&store);
    let first = kept.open("chat").await.unwrap();
    assert_eq!(passage(&first, "alpha"), "[s1]");
    assert_eq!(passage(&first, "beta"), "[s2]");
    first.save().await.unwrap();
    drop(first);

    let next = kept.open("chat").await.unwrap();
    assert_eq!(passage(&next, "beta"), "[s2]");
    assert_eq!(passage(&next, "gamma"), "[s3]");
    let resolved = next.with(|scope| scope.resolve_any("s1"));
    assert_eq!(resolved, Some(("s".to_owned(), 1, json!("alpha"))));
}

#[tokio::test]
async fn two_kinds_keep_their_own_numbering() {
    let store = store();
    let kept = kept(&store);
    let names = kept.open("chat").await.unwrap();
    assert_eq!(passage(&names, "alpha"), "[s1]");
    assert_eq!(note(&names, "one"), "[n1]");
    assert_eq!(passage(&names, "beta"), "[s2]");
    assert_eq!(note(&names, "two"), "[n2]");
    names.save().await.unwrap();
    drop(names);

    let next = kept.open("chat").await.unwrap();
    assert_eq!(note(&next, "three"), "[n3]");
    assert_eq!(passage(&next, "gamma"), "[s3]");
}

#[tokio::test]
async fn saving_twice_writes_once() {
    let store = store();
    let names = kept(&store).open("chat").await.unwrap();
    passage(&names, "alpha");
    names.save().await.unwrap();
    names.save().await.unwrap();
    assert_eq!(store.writes(), 1);

    passage(&names, "beta");
    names.save().await.unwrap();
    assert_eq!(store.writes(), 2);
    assert_eq!(store.names("chat").await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_later_save_continues_after_the_names_a_turn_opened_with() {
    let store = store();
    let kept = kept(&store);
    let first = kept.open("chat").await.unwrap();
    passage(&first, "alpha");
    first.save().await.unwrap();
    drop(first);

    let next = kept.open("chat").await.unwrap();
    passage(&next, "beta");
    next.save().await.unwrap();

    let ordinals: Vec<u32> = store
        .names("chat")
        .await
        .unwrap()
        .iter()
        .map(|record| record.ordinal)
        .collect();
    assert_eq!(ordinals, vec![1, 2]);
}

#[tokio::test]
async fn two_turns_on_one_conversation_share_one_scope() {
    let store = store();
    let kept = kept(&store);
    let first = kept.open("chat").await.unwrap();
    let second = kept.open("chat").await.unwrap();
    assert!(Arc::ptr_eq(&first, &second));

    assert_eq!(passage(&first, "alpha"), "[s1]");
    assert_eq!(passage(&second, "beta"), "[s2]");
    let resolved = second.with(|scope| scope.resolve_any("s1"));
    assert_eq!(resolved, Some(("s".to_owned(), 1, json!("alpha"))));

    first.save().await.unwrap();
    second.save().await.unwrap();
    assert_eq!(store.writes(), 1);
    assert_eq!(store.names("chat").await.unwrap().len(), 2);
}

#[tokio::test]
async fn once_every_holder_is_gone_the_next_open_loads_what_was_kept() {
    let store = store();
    let kept = kept(&store);
    let first = kept.open("chat").await.unwrap();
    passage(&first, "alpha");
    first.save().await.unwrap();
    let second = kept.open("chat").await.unwrap();
    drop(first);
    drop(second);

    let next = kept.open("chat").await.unwrap();
    assert_eq!(passage(&next, "beta"), "[s2]");
}

#[tokio::test]
async fn a_copy_has_the_names_of_its_parent_and_goes_on_from_them() {
    let store = store();
    let kept = kept(&store);
    let parent = kept.open("parent").await.unwrap();
    passage(&parent, "alpha");
    note(&parent, "one");
    parent.save().await.unwrap();
    store.copy("parent", "branch");

    let branch = kept.open("branch").await.unwrap();
    assert_eq!(passage(&branch, "alpha"), "[s1]");
    assert_eq!(passage(&branch, "beta"), "[s2]");
    branch.save().await.unwrap();
    assert_eq!(store.names("parent").await.unwrap().len(), 2);
    assert_eq!(store.names("branch").await.unwrap().len(), 3);
}

#[tokio::test]
async fn an_unstored_turn_keeps_nothing() {
    let names = TurnNames::unstored();
    assert_eq!(passage(&names, "alpha"), "[s1]");
    names.save().await.unwrap();
}

#[tokio::test]
async fn a_written_position_cannot_be_written_again() {
    let store = store();
    let record = |reference: &str| Record {
        prefix: "s".into(),
        ordinal: 1,
        under: None,
        reference: json!(reference),
    };
    store.keep("chat", 0, &[record("alpha")]).await.unwrap();
    assert!(store.keep("chat", 0, &[record("other")]).await.is_err());
}

#[tokio::test]
async fn names_out_of_order_are_refused() {
    let store = store();
    store
        .keep(
            "chat",
            0,
            &[Record {
                prefix: "s".into(),
                ordinal: 2,
                under: None,
                reference: json!("alpha"),
            }],
        )
        .await
        .unwrap();
    assert!(kept(&store).open("chat").await.is_err());
}

#[test]
fn held_lists_a_kind_in_the_order_it_was_named() {
    let names = TurnNames::unstored();
    note(&names, "one");
    passage(&names, "alpha");
    note(&names, "two");
    note(&names, "one");
    let held: Vec<(String, String)> = names.with(|scope| {
        scope
            .held::<Note>()
            .into_iter()
            .map(|(handle, reference)| (handle.bracketed(), reference))
            .collect()
    });
    assert_eq!(
        held,
        vec![
            ("[n1]".to_owned(), "one".to_owned()),
            ("[n2]".to_owned(), "two".to_owned())
        ]
    );
}

#[test]
fn held_is_empty_for_a_kind_nothing_named() {
    let names = TurnNames::unstored();
    passage(&names, "alpha");
    assert!(names.with(|scope| scope.held::<Note>()).is_empty());
}

#[tokio::test]
async fn held_returns_the_names_a_stored_scope_restored() {
    let store = store();
    let kept = kept(&store);
    let first = kept.open("chat").await.unwrap();
    note(&first, "one");
    note(&first, "two");
    first.save().await.unwrap();
    drop(first);

    let next = kept.open("chat").await.unwrap();
    let held: Vec<(String, String)> = next.with(|scope| {
        scope
            .held::<Note>()
            .into_iter()
            .map(|(handle, reference)| (handle.written(), reference))
            .collect()
    });
    assert_eq!(
        held,
        vec![
            ("n1".to_owned(), "one".to_owned()),
            ("n2".to_owned(), "two".to_owned())
        ]
    );
}

#[test]
fn a_thing_has_one_name_however_often_it_is_named() {
    let names = TurnNames::unstored();
    let first = names.name(Passage("alpha")).unwrap();
    let again = names.name(Passage("alpha")).unwrap();
    let other = names.name(Passage("beta")).unwrap();
    assert_eq!(first, again);
    assert_ne!(first, other);
    assert_eq!(first.bracketed(), "[s1]");
    assert_eq!(other.number(), 2);
}

#[test]
fn things_are_named_in_the_order_given_and_a_repeated_one_by_its_own_name() {
    let names = TurnNames::unstored();
    let handles = names
        .name_all(&[Passage("beta"), Passage("alpha"), Passage("beta")])
        .unwrap();
    let written: Vec<String> = handles.iter().map(Handle::written).collect();
    assert_eq!(written, ["s1", "s2", "s1"]);
    assert!(names.name_all::<Passage>(&[]).unwrap().is_empty());
}

#[tokio::test]
async fn a_name_given_by_naming_is_kept_with_the_conversation() {
    let store = store();
    let kept = kept(&store);
    let first = kept.open("chat").await.unwrap();
    let alpha = first.name(Passage("alpha")).unwrap();
    first.save().await.unwrap();
    drop(first);

    let next = kept.open("chat").await.unwrap();
    assert_eq!(next.name(Passage("alpha")).unwrap(), alpha);
    assert_eq!(next.name(Passage("beta")).unwrap().number(), 2);
}

#[test]
fn a_thing_the_scope_cannot_mint_is_an_error_and_not_a_missing_name() {
    let names = TurnNames::unstored();
    names.name(Passage("alpha")).unwrap();
    let error = names.name(ClashingWith::<Passage>::new()).unwrap_err();
    assert!(error.to_string().contains("handle prefix 's'"), "{error}");
    assert!(names.name_all(&[ClashingWith::<Passage>::new()]).is_err());
}
