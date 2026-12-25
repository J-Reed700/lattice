use super::*;
use lattice_core::application::contracts::git_review::{ChangeKindDto, ViewedDto};

fn file(path: &str, new_blob: Option<&str>) -> FileChangeDto {
    FileChangeDto {
        path: path.to_owned(),
        old_path: None,
        status: ChangeKindDto::Modified,
        similarity: None,
        old_blob: None,
        new_blob: new_blob.map(str::to_owned),
        old_mode: None,
        new_mode: None,
        added: Some(1),
        removed: Some(1),
        binary: false,
        generated: None,
        whitespace_only: None,
        language: None,
        viewed: ViewedDto::No,
        open_discussions: 0,
    }
}

#[test]
fn a_file_counts_as_changed_since_when_it_is_new_gone_or_another_version() {
    let earlier = vec![
        ("a.rs".to_owned(), Some("1".to_owned())),
        ("b.rs".to_owned(), Some("1".to_owned())),
        ("gone.rs".to_owned(), Some("1".to_owned())),
    ];
    let now = [
        file("a.rs", Some("1")),
        file("b.rs", Some("2")),
        file("new.rs", Some("1")),
    ];
    // b.rs changed, gone.rs left, new.rs arrived; a.rs did not move.
    assert_eq!(files_changed_since(&earlier, &now), 3);
    assert_eq!(files_changed_since(&[], &[]), 0);
    assert_eq!(files_changed_since(&earlier[..1], &now[..1]), 0);
}

#[test]
fn totals_leave_generated_files_out_as_the_summary_does() {
    let mut generated = file("Cargo.lock", Some("1"));
    generated.generated = Some("lockfile".to_owned());
    generated.added = Some(900);
    let list = FileChangeListDto {
        snapshot_id: "s".to_owned(),
        files: vec![file("a.rs", Some("1")), generated],
        total: 2,
        hidden_by: Vec::new(),
        truncated: false,
    };
    assert_eq!(counted(&list, |file| file.added), 1);
    assert!(!list.files.iter().any(pending_stats));
}

#[test]
fn a_version_in_a_list_says_which_round_it_is_of() {
    let latest = SnapshotId::parse("s2").unwrap();
    let head = RevisionFileRef::InSnapshot {
        snapshot_id: "s2".to_owned(),
        side: RevisionSide::Head,
        path: "src/a.rs".to_owned(),
    };
    assert_eq!(
        version_line("[r2]", &head, &latest),
        "[r2] src/a.rs, head version, this round"
    );
    let old = RevisionFileRef::InSnapshot {
        snapshot_id: "s1".to_owned(),
        side: RevisionSide::Base,
        path: "src/a.rs".to_owned(),
    };
    assert_eq!(
        version_line("[r1]", &old, &latest),
        "[r1] src/a.rs, base version, an earlier round"
    );
    let at = RevisionFileRef::AtCommit {
        commit: "d4e5f6a1b2c3".to_owned(),
        path: "src/a.rs".to_owned(),
    };
    assert_eq!(
        version_line("[r3]", &at, &latest),
        "[r3] src/a.rs at commit d4e5f6a"
    );
}

#[test]
fn a_focus_of_another_round_or_review_is_dropped_and_a_bad_part_is_left_out() {
    let latest = SnapshotId::parse("s2").unwrap();
    let focus = |review: &str, snapshot: &str, path: Option<&str>| GitReviewFocusDto {
        review_id: review.to_owned(),
        snapshot_id: snapshot.to_owned(),
        path: path.map(str::to_owned),
        side: None,
        selection: None,
        visible_paths: vec!["src/a.rs".to_owned(), "../outside".to_owned()],
        filter: None,
    };
    assert!(PageFocus::read(&focus("r", "s1", None), "r", &latest).is_none());
    assert!(PageFocus::read(&focus("other", "s2", None), "r", &latest).is_none());

    let read = PageFocus::read(&focus("r", "s2", Some("../x")), "r", &latest).unwrap();
    assert!(read.file.is_none(), "an escaping path is no focus");
    assert_eq!(
        read.visible,
        [RepoPath::parse("src/a.rs").unwrap()],
        "a bad path is left out of the columns on screen"
    );

    let read = PageFocus::read(&focus("r", "s2", Some("src/a.rs")), "r", &latest).unwrap();
    let file = read.file.unwrap();
    assert_eq!((file.path.as_str(), file.side), ("src/a.rs", Side::Head));
    assert!(file.selection.is_none());
}
