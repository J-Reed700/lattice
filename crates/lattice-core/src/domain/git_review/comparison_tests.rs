//! Comparison rules (design §6.4): what is refused before and after
//! resolving, what a comparison really is, and the title a review starts with.

use super::change::HeadKind;
use super::comparison::{
    check_resolved, default_title, effective, ComparisonSpec, DocumentSource, RangeHead,
    ResolvedHead, ReviewSourceKind,
};
use super::error::GitReviewError;
use super::forge::{ChangeRequestRef, ForgeHost, ProjectPath};
use super::ids::{CommitId, RefName, RevSpec};

fn commit(n: u8) -> CommitId {
    CommitId::parse(&format!("{n:02x}").repeat(20)).unwrap()
}

fn rev(value: &str) -> RevSpec {
    RevSpec::parse(value).unwrap()
}

fn name(value: &str) -> RefName {
    RefName::parse(value).unwrap()
}

fn branch(head: &str, base: Option<&str>) -> ComparisonSpec {
    ComparisonSpec::Branch {
        head: rev(head),
        base: base.map(rev),
    }
}

fn range(base: &str, head: &str, three_dot: bool) -> ComparisonSpec {
    ComparisonSpec::Range {
        base: rev(base),
        head: RangeHead::Rev(rev(head)),
        three_dot,
    }
}

fn change_request(number: u64) -> ComparisonSpec {
    ComparisonSpec::ChangeRequest(ChangeRequestRef {
        host: ForgeHost::parse("github.com").unwrap(),
        project: ProjectPath::parse("owner/repo").unwrap(),
        number,
    })
}

fn every_mode() -> Vec<ComparisonSpec> {
    vec![
        ComparisonSpec::Uncommitted { untracked: true },
        ComparisonSpec::Staged,
        ComparisonSpec::Unstaged { untracked: false },
        branch("feat/x", None),
        branch("feat/x", Some("develop")),
        ComparisonSpec::Commit {
            commit: rev("abc1234"),
        },
        range("v1.0", "v2.0", true),
        ComparisonSpec::Range {
            base: rev("main"),
            head: RangeHead::Worktree,
            three_dot: true,
        },
        change_request(12),
        ComparisonSpec::Document {
            head: DocumentSource::File {
                path: "/docs/Draft.docx".to_owned(),
            },
        },
        ComparisonSpec::DocumentComparison {
            base: DocumentSource::Library {
                document_id: "doc-1".to_owned(),
                title: "Draft v1".to_owned(),
            },
            head: DocumentSource::Library {
                document_id: "doc-2".to_owned(),
                title: "Draft v2".to_owned(),
            },
        },
        ComparisonSpec::FolderBaseline {
            root: "/docs/Manuscript".to_owned(),
        },
        ComparisonSpec::FolderComparison {
            base_root: "/docs/Proposal v1".to_owned(),
            head_root: "/docs/Proposal v2".to_owned(),
        },
    ]
}

fn message(result: Result<(), GitReviewError>) -> String {
    result.unwrap_err().to_string()
}

// ---- validate -----------------------------------------------------------------------

#[test]
fn ordinary_comparisons_are_valid() {
    for spec in every_mode() {
        assert_eq!(spec.validate(), Ok(()), "{spec:?}");
    }
}

#[test]
fn a_branch_compared_with_itself_is_refused_before_resolving() {
    let err = branch("feat/x", Some("feat/x")).validate().unwrap_err();
    assert!(matches!(err, GitReviewError::InvalidComparison(_)));
    assert_eq!(
        err.to_string(),
        "These two sides are the same revision, so there is nothing to compare."
    );
}

#[test]
fn a_range_with_the_same_text_on_both_sides_is_refused() {
    for three_dot in [true, false] {
        let err = range("v1", "v1", three_dot).validate().unwrap_err();
        assert!(err.to_string().contains("nothing to compare"), "{err}");
    }
    // Different spellings are the resolver's to compare, not this rule's.
    assert_eq!(range("main", "refs/heads/main", true).validate(), Ok(()));
    // A worktree head is never "the same" as a base revision.
    let uncommitted_on_top = ComparisonSpec::Range {
        base: rev("HEAD"),
        head: RangeHead::Worktree,
        three_dot: false,
    };
    assert_eq!(uncommitted_on_top.validate(), Ok(()));
}

#[test]
fn a_change_request_numbers_from_one() {
    let err = change_request(0).validate().unwrap_err();
    assert!(err.to_string().contains("starts at 1"), "{err}");
    assert_eq!(change_request(1).validate(), Ok(()));
}

// ---- check_replaceable --------------------------------------------------------------

#[test]
fn only_a_change_requests_review_keeps_its_comparison() {
    for spec in every_mode() {
        let result = spec.check_replaceable();
        if matches!(spec, ComparisonSpec::ChangeRequest(_)) {
            assert!(
                matches!(result, Err(GitReviewError::Refused(_))),
                "{spec:?}"
            );
        } else {
            assert_eq!(result, Ok(()), "{spec:?}");
        }
    }
}

// ---- check_resolved ---------------------------------------------------------------------

#[test]
fn two_different_commits_can_be_compared() {
    for spec in [
        branch("feat/x", None),
        ComparisonSpec::Commit { commit: rev("a1") },
        range("v1", "v2", false),
        change_request(7),
    ] {
        assert_eq!(
            check_resolved(
                &spec,
                Some(&commit(1)),
                ResolvedHead::Commit(&commit(2)),
                None,
                None
            ),
            Ok(()),
            "{spec:?}"
        );
    }
}

#[test]
fn a_root_commit_has_no_base_and_that_is_fine() {
    let spec = ComparisonSpec::Commit { commit: rev("a1") };
    assert_eq!(
        check_resolved(&spec, None, ResolvedHead::Commit(&commit(1)), None, None),
        Ok(())
    );
}

#[test]
fn the_same_commit_on_both_sides_has_nothing_to_compare() {
    for spec in [
        range("v1", "v1-again", false),
        change_request(7),
        ComparisonSpec::Commit { commit: rev("a1") },
        branch("feat/x", Some("develop")),
    ] {
        let result = check_resolved(
            &spec,
            Some(&commit(1)),
            ResolvedHead::Commit(&commit(1)),
            None,
            None,
        );
        assert!(
            matches!(result, Err(GitReviewError::InvalidComparison(_))),
            "{spec:?}"
        );
        assert_eq!(
            message(result),
            "These two sides are the same commit, so there is nothing to compare."
        );
    }
}

#[test]
fn an_index_or_worktree_head_is_never_the_same_as_the_base() {
    for (spec, head) in [
        (ComparisonSpec::Staged, ResolvedHead::Index),
        (
            ComparisonSpec::Uncommitted { untracked: true },
            ResolvedHead::Worktree,
        ),
        (
            ComparisonSpec::Unstaged { untracked: false },
            ResolvedHead::Worktree,
        ),
    ] {
        assert_eq!(
            check_resolved(&spec, Some(&commit(1)), head, None, None),
            Ok(())
        );
        // An unborn HEAD has no base commit at all.
        assert_eq!(check_resolved(&spec, None, head, None, None), Ok(()));
    }
    let on_top = ComparisonSpec::Range {
        base: rev("main"),
        head: RangeHead::Worktree,
        three_dot: true,
    };
    assert_eq!(
        check_resolved(
            &on_top,
            Some(&commit(1)),
            ResolvedHead::Worktree,
            None,
            None
        ),
        Ok(())
    );
}

#[test]
fn the_head_must_be_the_kind_the_comparison_asks_for() {
    let cases = [
        (
            ComparisonSpec::Staged,
            ResolvedHead::Worktree,
            "This staged comparison can't end at the files on disk.",
        ),
        (
            ComparisonSpec::Uncommitted { untracked: true },
            ResolvedHead::Index,
            "This uncommitted comparison can't end at the staged files.",
        ),
        (
            change_request(3),
            ResolvedHead::Index,
            "This change request comparison can't end at the staged files.",
        ),
    ];
    for (spec, head, expected) in cases {
        assert_eq!(
            message(check_resolved(&spec, None, head, None, None)),
            expected
        );
    }
    let two = commit(2);
    assert!(check_resolved(
        &branch("feat/x", None),
        Some(&commit(1)),
        ResolvedHead::Worktree,
        None,
        None
    )
    .is_err());
    assert!(check_resolved(
        &ComparisonSpec::Unstaged { untracked: false },
        None,
        ResolvedHead::Commit(&two),
        None,
        None
    )
    .is_err());
    assert_eq!(ResolvedHead::Commit(&two).kind(), HeadKind::Commit);
    assert_eq!(ResolvedHead::Index.kind(), HeadKind::Index);
    assert_eq!(ResolvedHead::Worktree.kind(), HeadKind::Worktree);
}

fn same_commit_on(
    spec: &ComparisonSpec,
    default: Option<&str>,
    head_ref: Option<&str>,
) -> Result<(), GitReviewError> {
    let (default, head_ref) = (default.map(name), head_ref.map(name));
    check_resolved(
        spec,
        Some(&commit(1)),
        ResolvedHead::Commit(&commit(1)),
        default.as_ref(),
        head_ref.as_ref(),
    )
}

#[test]
fn reviewing_the_default_branch_against_itself_says_which_branch_to_leave() {
    let spec = branch("main", None);
    let refusal = same_commit_on(&spec, Some("refs/heads/main"), Some("refs/heads/main"));
    assert!(matches!(refusal, Err(GitReviewError::InvalidComparison(_))));
    assert_eq!(message(refusal), "Pick a branch other than main");
}

#[test]
fn the_branch_is_named_by_its_short_name_wherever_it_is_seen_from() {
    let spec = branch("main", None);
    // The default is the remote's, the head the local branch of the same name.
    assert_eq!(
        message(same_commit_on(
            &spec,
            Some("refs/remotes/origin/main"),
            Some("refs/heads/main")
        )),
        "Pick a branch other than main"
    );
    // And the other way round.
    assert_eq!(
        message(same_commit_on(
            &spec,
            Some("refs/heads/main"),
            Some("refs/remotes/origin/main")
        )),
        "Pick a branch other than main"
    );
    // A branch with a slash in it.
    assert_eq!(
        message(same_commit_on(
            &branch("release/1.0", None),
            Some("refs/remotes/upstream/release/1.0"),
            Some("refs/heads/release/1.0")
        )),
        "Pick a branch other than release/1.0"
    );
}

#[test]
fn another_branch_on_the_same_commit_is_just_the_same_commit() {
    let spec = branch("feat/x", None);
    assert_eq!(
        message(same_commit_on(
            &spec,
            Some("refs/heads/main"),
            Some("refs/heads/feat/x")
        )),
        "These two sides are the same commit, so there is nothing to compare."
    );
}

#[test]
fn the_default_branch_message_needs_a_branch_review_without_a_base_of_its_own() {
    let generic = "These two sides are the same commit, so there is nothing to compare.";
    // An explicit base: the user chose both sides.
    assert_eq!(
        message(same_commit_on(
            &branch("main", Some("origin/main")),
            Some("refs/heads/main"),
            Some("refs/heads/main")
        )),
        generic
    );
    // Not a branch review.
    assert_eq!(
        message(same_commit_on(
            &range("v1", "main", false),
            Some("refs/heads/main"),
            Some("refs/heads/main")
        )),
        generic
    );
    // A tag that happens to be called main is not the default branch.
    assert_eq!(
        message(same_commit_on(
            &branch("main", None),
            Some("refs/heads/main"),
            Some("refs/tags/main")
        )),
        generic
    );
    // Nothing known about the default branch or what the head named.
    let spec = branch("main", None);
    assert_eq!(
        message(same_commit_on(&spec, None, Some("refs/heads/main"))),
        generic
    );
    assert_eq!(
        message(same_commit_on(&spec, Some("refs/heads/main"), None)),
        generic
    );
}

#[test]
fn the_default_branch_ahead_of_its_remote_is_a_real_comparison() {
    // Local `main` has commits `origin/main` doesn't: base and head differ.
    let spec = branch("main", None);
    let (default, head_ref) = (name("refs/remotes/origin/main"), name("refs/heads/main"));
    assert_eq!(
        check_resolved(
            &spec,
            Some(&commit(1)),
            ResolvedHead::Commit(&commit(2)),
            Some(&default),
            Some(&head_ref)
        ),
        Ok(())
    );
}

// ---- effective ------------------------------------------------------------------------------

#[test]
fn unstaged_against_an_empty_index_is_uncommitted_with_the_same_untracked() {
    for untracked in [true, false] {
        assert_eq!(
            effective(&ComparisonSpec::Unstaged { untracked }, true),
            ComparisonSpec::Uncommitted { untracked }
        );
    }
}

#[test]
fn unstaged_against_a_real_index_stays_unstaged() {
    let spec = ComparisonSpec::Unstaged { untracked: true };
    assert_eq!(effective(&spec, false), spec);
}

#[test]
fn every_other_comparison_is_what_it_was_asked_as() {
    for spec in every_mode() {
        if matches!(spec, ComparisonSpec::Unstaged { .. }) {
            continue;
        }
        for index_is_empty in [true, false] {
            assert_eq!(effective(&spec, index_is_empty), spec);
        }
    }
}

// ---- default_title -----------------------------------------------------------------------------

#[test]
fn the_worktree_modes_have_fixed_titles() {
    assert_eq!(
        default_title(&ComparisonSpec::Uncommitted { untracked: true }, None),
        "Uncommitted changes"
    );
    assert_eq!(
        default_title(&ComparisonSpec::Staged, None),
        "Staged changes"
    );
    assert_eq!(
        default_title(&ComparisonSpec::Unstaged { untracked: false }, Some("main")),
        "Unstaged changes"
    );
}

#[test]
fn a_branch_title_names_its_base_or_the_default_branch() {
    assert_eq!(
        default_title(&branch("feat/x", Some("develop")), Some("main")),
        "feat/x against develop"
    );
    assert_eq!(
        default_title(&branch("feat/x", None), Some("main")),
        "feat/x against main"
    );
    assert_eq!(
        default_title(&branch("feat/x", None), None),
        "feat/x against the default branch"
    );
}

#[test]
fn a_commit_title_shortens_a_full_object_id() {
    assert_eq!(
        default_title(
            &ComparisonSpec::Commit {
                commit: rev("HEAD~2")
            },
            None
        ),
        "Commit HEAD~2"
    );
    assert_eq!(
        default_title(
            &ComparisonSpec::Commit {
                commit: rev("abc1234")
            },
            None
        ),
        "Commit abc1234"
    );
    let full = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
    assert_eq!(
        default_title(&ComparisonSpec::Commit { commit: rev(full) }, None),
        "Commit a1b2c3d"
    );
    // A 64-character (SHA-256) id too.
    assert_eq!(
        default_title(
            &ComparisonSpec::Commit {
                commit: rev(&"ab".repeat(32))
            },
            None
        ),
        "Commit abababa"
    );
}

#[test]
fn a_range_title_has_three_dots_or_two_and_names_the_worktree() {
    assert_eq!(default_title(&range("v1", "v2", true), None), "v1…v2");
    assert_eq!(default_title(&range("v1", "v2", false), None), "v1..v2");
    let on_top = ComparisonSpec::Range {
        base: rev("main"),
        head: RangeHead::Worktree,
        three_dot: true,
    };
    assert_eq!(default_title(&on_top, None), "main…working tree");
    let on_top_two_dots = ComparisonSpec::Range {
        base: rev("main"),
        head: RangeHead::Worktree,
        three_dot: false,
    };
    assert_eq!(default_title(&on_top_two_dots, None), "main..working tree");
    // Full ids are shortened here too.
    let full = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
    assert_eq!(default_title(&range(full, "v2", true), None), "a1b2c3d…v2");
}

#[test]
fn a_change_request_title_is_a_placeholder_for_the_feature_to_replace() {
    assert_eq!(
        default_title(&change_request(12), None),
        "Change request 12"
    );
}

#[test]
fn every_comparison_has_a_title() {
    for spec in every_mode() {
        assert!(!default_title(&spec, Some("main")).is_empty(), "{spec:?}");
    }
}

// ---- non-git document and folder sources ---------------------------------------------

#[test]
fn non_git_sources_report_worktree_head_and_source_predicates() {
    let doc = ComparisonSpec::Document {
        head: DocumentSource::File {
            path: "/tmp/Draft.docx".to_owned(),
        },
    };
    assert_eq!(doc.mode(), "document");
    assert_eq!(doc.head_kind(), HeadKind::Worktree);
    assert!(!doc.includes_untracked());
    assert!(!doc.is_git());
    assert!(doc.is_single_document());
    assert_eq!(doc.source_kind(), ReviewSourceKind::Document);

    let doc_cmp = ComparisonSpec::DocumentComparison {
        base: DocumentSource::File {
            path: "/tmp/v1.md".to_owned(),
        },
        head: DocumentSource::File {
            path: "/tmp/v2.md".to_owned(),
        },
    };
    assert_eq!(doc_cmp.mode(), "document_comparison");
    assert_eq!(doc_cmp.head_kind(), HeadKind::Worktree);
    assert!(!doc_cmp.is_git());
    assert!(!doc_cmp.is_single_document());
    assert_eq!(doc_cmp.source_kind(), ReviewSourceKind::DocumentComparison);

    let folder_base = ComparisonSpec::FolderBaseline {
        root: "/tmp/Manuscript".to_owned(),
    };
    assert_eq!(folder_base.mode(), "folder_baseline");
    assert_eq!(folder_base.head_kind(), HeadKind::Worktree);
    assert!(!folder_base.is_git());
    assert!(!folder_base.is_single_document());
    assert_eq!(folder_base.source_kind(), ReviewSourceKind::FolderBaseline);

    let folder_cmp = ComparisonSpec::FolderComparison {
        base_root: "/tmp/Proposal v1".to_owned(),
        head_root: "/tmp/Proposal v2".to_owned(),
    };
    assert_eq!(folder_cmp.mode(), "folder_comparison");
    assert_eq!(folder_cmp.head_kind(), HeadKind::Worktree);
    assert!(!folder_cmp.is_git());
    assert!(!folder_cmp.is_single_document());
    assert_eq!(folder_cmp.source_kind(), ReviewSourceKind::FolderComparison);

    assert!(ComparisonSpec::Staged.is_git());
    assert_eq!(ComparisonSpec::Staged.source_kind(), ReviewSourceKind::Git);
    assert!(change_request(5).is_git());
    assert_eq!(
        change_request(5).source_kind(),
        ReviewSourceKind::ChangeRequest
    );
}

#[test]
fn non_git_validation_rejects_empty_and_identical_sides() {
    for invalid in [
        ComparisonSpec::Document {
            head: DocumentSource::File {
                path: "   ".to_owned(),
            },
        },
        ComparisonSpec::Document {
            head: DocumentSource::File {
                path: "/tmp/a\0b.md".to_owned(),
            },
        },
        ComparisonSpec::Document {
            head: DocumentSource::Library {
                document_id: "  ".to_owned(),
                title: "Draft".to_owned(),
            },
        },
        ComparisonSpec::DocumentComparison {
            base: DocumentSource::File {
                path: "/tmp/a.md".to_owned(),
            },
            head: DocumentSource::File {
                path: "/tmp/a.md".to_owned(),
            },
        },
        ComparisonSpec::DocumentComparison {
            base: DocumentSource::Library {
                document_id: "doc-1".to_owned(),
                title: "Old title".to_owned(),
            },
            head: DocumentSource::Library {
                document_id: "doc-1".to_owned(),
                title: "New title".to_owned(),
            },
        },
        ComparisonSpec::FolderBaseline {
            root: "".to_owned(),
        },
        ComparisonSpec::FolderComparison {
            base_root: "/tmp/proposal/".to_owned(),
            head_root: "/tmp/proposal".to_owned(),
        },
    ] {
        assert!(
            matches!(
                invalid.validate(),
                Err(GitReviewError::InvalidComparison(_))
            ),
            "{invalid:?} must be rejected"
        );
    }
}

#[test]
fn check_replaceable_with_blocks_crossing_git_and_non_git_boundaries() {
    let git_spec = ComparisonSpec::Uncommitted { untracked: true };
    let git_branch = branch("feat/x", None);
    let doc = ComparisonSpec::Document {
        head: DocumentSource::File {
            path: "/tmp/Draft.docx".to_owned(),
        },
    };
    let doc_cmp = ComparisonSpec::DocumentComparison {
        base: DocumentSource::File {
            path: "/tmp/v1.docx".to_owned(),
        },
        head: DocumentSource::File {
            path: "/tmp/v2.docx".to_owned(),
        },
    };

    assert_eq!(git_spec.check_replaceable_with(&git_branch), Ok(()));
    assert_eq!(doc.check_replaceable_with(&doc_cmp), Ok(()));
    assert!(matches!(
        git_spec.check_replaceable_with(&doc),
        Err(GitReviewError::Refused(_))
    ));
    assert!(matches!(
        doc.check_replaceable_with(&git_spec),
        Err(GitReviewError::Refused(_))
    ));
    assert!(matches!(
        git_spec.check_replaceable_with(&change_request(4)),
        Err(GitReviewError::Refused(_))
    ));
}

#[test]
fn non_git_default_titles_are_human_friendly() {
    assert_eq!(
        default_title(
            &ComparisonSpec::Document {
                head: DocumentSource::File {
                    path: "/Users/me/Docs/Draft.docx".to_owned(),
                },
            },
            None
        ),
        "Draft.docx"
    );
    assert_eq!(
        default_title(
            &ComparisonSpec::DocumentComparison {
                base: DocumentSource::Library {
                    document_id: "d1".to_owned(),
                    title: "Draft v1".to_owned(),
                },
                head: DocumentSource::Library {
                    document_id: "d2".to_owned(),
                    title: "Draft v2".to_owned(),
                },
            },
            None
        ),
        "Draft v1 → Draft v2"
    );
    assert_eq!(
        default_title(
            &ComparisonSpec::FolderBaseline {
                root: "/Users/me/Manuscript/".to_owned(),
            },
            None
        ),
        "Manuscript/"
    );
    assert_eq!(
        default_title(
            &ComparisonSpec::FolderComparison {
                base_root: "/Users/me/Proposal v1".to_owned(),
                head_root: "/Users/me/Proposal v2".to_owned(),
            },
            None
        ),
        "Proposal v1 → Proposal v2"
    );
}

#[test]
fn review_source_kind_round_trips_through_str() {
    for kind in [
        ReviewSourceKind::Git,
        ReviewSourceKind::ChangeRequest,
        ReviewSourceKind::Document,
        ReviewSourceKind::DocumentComparison,
        ReviewSourceKind::FolderBaseline,
        ReviewSourceKind::FolderComparison,
    ] {
        assert_eq!(ReviewSourceKind::parse(kind.as_str()), Ok(kind));
        assert_eq!(kind.to_string(), kind.as_str());
    }
    assert!(matches!(
        ReviewSourceKind::parse("unknown"),
        Err(GitReviewError::UnknownValue {
            kind: "review source kind",
            ..
        })
    ));
}
