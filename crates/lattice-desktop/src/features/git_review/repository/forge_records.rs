//! How the code-host JSON columns are written: private serde twins of the
//! values they hold (design §11.9).
//!
//! As with the first migration's columns (`records`), the domain and the
//! ports have no serde, and the wire DTOs are not the storage format, so
//! each JSON column has a record of its own. Readers are lenient about
//! fields a later version adds; writers write every field. What a host sent
//! is untrusted: a stored value is read back through the same constructors
//! that checked it on the way in.

use crate::features::git_review::errors::unreadable;
use lattice_core::application::ports::forge::{
    ChangeRequest, ChangeRequestSummary, ChecksSummary, CrRevisions, ForgeUser, ReviewerStatus,
    Validators,
};
use lattice_core::domain::git_review::forge::{ChangeRequestState, ChecksState, ReviewerVerdict};
use lattice_core::domain::git_review::{ChangeRequestRef, CommitId, ForgeAuthor};
use lattice_core::shared::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

fn write_error(what: &str, error: impl std::fmt::Display) -> AppError {
    AppError::InternalError(format!("Could not store {what}: {error}"))
}

#[derive(Serialize, Deserialize)]
struct PersonRecord {
    login: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    avatar_url: Option<String>,
    #[serde(default)]
    web_url: Option<String>,
}

impl From<&ForgeUser> for PersonRecord {
    fn from(user: &ForgeUser) -> Self {
        Self {
            login: user.login.clone(),
            name: user.name.clone(),
            avatar_url: user.avatar_url.clone(),
            web_url: user.web_url.clone(),
        }
    }
}

impl From<PersonRecord> for ForgeUser {
    fn from(record: PersonRecord) -> Self {
        Self {
            login: record.login,
            name: record.name,
            avatar_url: record.avatar_url,
            web_url: record.web_url,
        }
    }
}

/// The JSON of a comment's `forge_author_json` column.
pub fn forge_author_to_json(author: &ForgeAuthor) -> Result<String> {
    serde_json::to_string(&PersonRecord {
        login: author.login.clone(),
        name: author.name.clone(),
        avatar_url: author.avatar_url.clone(),
        web_url: author.web_url.clone(),
    })
    .map_err(|error| write_error("a comment's author", error))
}

pub fn forge_author_from_json(json: &str) -> Result<ForgeAuthor> {
    let record: PersonRecord =
        serde_json::from_str(json).map_err(|error| unreadable("comment author", error))?;
    ForgeAuthor::new(
        &record.login,
        record.name.as_deref(),
        record.avatar_url.as_deref(),
        record.web_url.as_deref(),
    )
    .map_err(|error| unreadable("comment author", error))
}

#[derive(Serialize, Deserialize)]
struct ChecksRecord {
    state: String,
    passed: u32,
    failed: u32,
    pending: u32,
    #[serde(default)]
    web_url: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct ReviewerRecord {
    user: PersonRecord,
    verdict: String,
}

/// A change request as last read from its host, without the host, project and
/// number that name it (they are columns of the row beside it).
#[derive(Serialize, Deserialize)]
struct ChangeRequestRecord {
    title: String,
    author: PersonRecord,
    state: String,
    updated_at: i64,
    review_requested: bool,
    description_md: String,
    source_branch: String,
    target_branch: String,
    base: String,
    start: String,
    head: String,
    web_url: String,
    labels: Vec<String>,
    reviewers: Vec<ReviewerRecord>,
    #[serde(default)]
    checks: Option<ChecksRecord>,
    commits: u32,
    created_at: i64,
}

pub fn change_request_to_json(request: &ChangeRequest) -> Result<String> {
    let record = ChangeRequestRecord {
        title: request.summary.title.clone(),
        author: PersonRecord::from(&request.summary.author),
        state: request.summary.state.as_str().to_owned(),
        updated_at: request.summary.updated_at,
        review_requested: request.summary.review_requested,
        description_md: request.description_md.clone(),
        source_branch: request.source_branch.clone(),
        target_branch: request.target_branch.clone(),
        base: request.revisions.base.as_str().to_owned(),
        start: request.revisions.start.as_str().to_owned(),
        head: request.revisions.head.as_str().to_owned(),
        web_url: request.web_url.clone(),
        labels: request.labels.clone(),
        reviewers: request
            .reviewers
            .iter()
            .map(|reviewer| ReviewerRecord {
                user: PersonRecord::from(&reviewer.user),
                verdict: reviewer.verdict.as_str().to_owned(),
            })
            .collect(),
        checks: request.checks.as_ref().map(|checks| ChecksRecord {
            state: checks.state.as_str().to_owned(),
            passed: checks.passed,
            failed: checks.failed,
            pending: checks.pending,
            web_url: checks.web_url.clone(),
        }),
        commits: request.commits,
        created_at: request.created_at,
    };
    serde_json::to_string(&record).map_err(|error| write_error("a change request", error))
}

/// The change request `cr` as stored.
pub fn change_request_from_json(json: &str, cr: &ChangeRequestRef) -> Result<ChangeRequest> {
    let bad = |error: &dyn std::fmt::Display| unreadable("change request", error);
    let record: ChangeRequestRecord = serde_json::from_str(json).map_err(|error| bad(&error))?;
    let commit = |value: &str| CommitId::parse(value).map_err(|error| bad(&error));
    let reviewers = record
        .reviewers
        .into_iter()
        .map(|reviewer| {
            Ok(ReviewerStatus {
                user: reviewer.user.into(),
                verdict: ReviewerVerdict::parse(&reviewer.verdict).map_err(|error| bad(&error))?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let checks = record
        .checks
        .map(|checks| -> Result<ChecksSummary> {
            Ok(ChecksSummary {
                state: ChecksState::parse(&checks.state).map_err(|error| bad(&error))?,
                passed: checks.passed,
                failed: checks.failed,
                pending: checks.pending,
                web_url: checks.web_url,
            })
        })
        .transpose()?;
    Ok(ChangeRequest {
        summary: ChangeRequestSummary {
            cr: cr.clone(),
            title: record.title,
            author: record.author.into(),
            state: ChangeRequestState::parse(&record.state).map_err(|error| bad(&error))?,
            updated_at: record.updated_at,
            review_requested: record.review_requested,
        },
        description_md: record.description_md,
        source_branch: record.source_branch,
        target_branch: record.target_branch,
        revisions: CrRevisions {
            base: commit(&record.base)?,
            start: commit(&record.start)?,
            head: commit(&record.head)?,
        },
        web_url: record.web_url,
        labels: record.labels,
        reviewers,
        checks,
        commits: record.commits,
        created_at: record.created_at,
    })
}

/// What a sync sends back to the host to learn whether anything changed: the
/// validators of the two calls it makes, kept apart because each call asks
/// about its own endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StoredValidators {
    /// For the change request itself.
    pub request: Validators,
    /// For its code threads.
    pub threads: Validators,
}

#[derive(Serialize, Deserialize, Default)]
struct ValidatorsRecord {
    #[serde(default)]
    request: BTreeMap<String, String>,
    #[serde(default)]
    threads: BTreeMap<String, String>,
}

fn entries(validators: &Validators) -> BTreeMap<String, String> {
    validators
        .entries()
        .map(|(endpoint, validator)| (endpoint.to_owned(), validator.to_owned()))
        .collect()
}

pub fn validators_to_json(validators: &StoredValidators) -> Result<String> {
    serde_json::to_string(&ValidatorsRecord {
        request: entries(&validators.request),
        threads: entries(&validators.threads),
    })
    .map_err(|error| write_error("what a sync last saw", error))
}

pub fn validators_from_json(json: &str) -> Result<StoredValidators> {
    let record: ValidatorsRecord =
        serde_json::from_str(json).map_err(|error| unreadable("sync state", error))?;
    Ok(StoredValidators {
        request: Validators::from_entries(record.request),
        threads: Validators::from_entries(record.threads),
    })
}

/// A review's submission that has not finished: the ids that let a retry
/// continue it and not start another (design §11.7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingReview {
    /// The value every retry of this submission carries to the host.
    pub submission: String,
    /// The id the host gave the review's summary on an earlier try, when it
    /// gives one.
    #[serde(default)]
    pub body_forge_id: Option<String>,
    /// The head the review was made for: a submission made for another head
    /// is another submission.
    #[serde(default)]
    pub head: Option<String>,
}

pub fn pending_review_to_json(pending: &PendingReview) -> Result<String> {
    serde_json::to_string(pending).map_err(|error| write_error("an unfinished review", error))
}

pub fn pending_review_from_json(json: &str) -> Result<PendingReview> {
    serde_json::from_str(json).map_err(|error| unreadable("unfinished review", error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::domain::git_review::{ForgeHost, ProjectPath};

    fn cr() -> ChangeRequestRef {
        ChangeRequestRef::new(
            ForgeHost::parse("github.com").unwrap(),
            ProjectPath::parse("o/r").unwrap(),
            7,
        )
        .unwrap()
    }

    fn person(login: &str) -> ForgeUser {
        ForgeUser {
            login: login.to_owned(),
            name: Some("Name".to_owned()),
            avatar_url: Some("https://avatars.example/u".to_owned()),
            web_url: None,
        }
    }

    fn request() -> ChangeRequest {
        let commit = |digit: char| CommitId::parse(&digit.to_string().repeat(40)).unwrap();
        ChangeRequest {
            summary: ChangeRequestSummary {
                cr: cr(),
                title: "Title".to_owned(),
                author: person("alice"),
                state: ChangeRequestState::Draft,
                updated_at: 10,
                review_requested: true,
            },
            description_md: "Body".to_owned(),
            source_branch: "feat".to_owned(),
            target_branch: "main".to_owned(),
            revisions: CrRevisions {
                base: commit('a'),
                start: commit('b'),
                head: commit('c'),
            },
            web_url: "https://github.com/o/r/pull/7".to_owned(),
            labels: vec!["x".to_owned()],
            reviewers: vec![ReviewerStatus {
                user: person("bob"),
                verdict: ReviewerVerdict::ChangesRequested,
            }],
            checks: Some(ChecksSummary {
                state: ChecksState::Pending,
                passed: 1,
                failed: 0,
                pending: 2,
                web_url: Some("https://github.com/o/r/actions".to_owned()),
            }),
            commits: 4,
            created_at: 5,
        }
    }

    #[test]
    fn a_change_request_reads_back_as_it_was_stored() {
        let stored = change_request_to_json(&request()).unwrap();
        assert_eq!(change_request_from_json(&stored, &cr()).unwrap(), request());
        let without_checks = ChangeRequest {
            checks: None,
            ..request()
        };
        let stored = change_request_to_json(&without_checks).unwrap();
        assert_eq!(
            change_request_from_json(&stored, &cr()).unwrap(),
            without_checks
        );
    }

    #[test]
    fn a_stored_change_request_that_cannot_be_read_says_so() {
        for json in ["", "{}", r#"{"title":"x"}"#] {
            assert!(
                matches!(
                    change_request_from_json(json, &cr()),
                    Err(AppError::InvalidData(_))
                ),
                "{json:?}"
            );
        }
        let broken = change_request_to_json(&request())
            .unwrap()
            .replace(&"c".repeat(40), "not-a-commit");
        assert!(change_request_from_json(&broken, &cr()).is_err());
    }

    #[test]
    fn an_author_is_read_back_through_the_domains_checks() {
        let author = ForgeAuthor::new(
            "alice",
            Some("Alice"),
            Some("https://avatars.example/a"),
            None,
        )
        .unwrap();
        let stored = forge_author_to_json(&author).unwrap();
        assert_eq!(forge_author_from_json(&stored).unwrap(), author);
        let tampered = r#"{"login":"alice","avatar_url":"javascript:alert(1)"}"#;
        assert_eq!(
            forge_author_from_json(tampered).unwrap().avatar_url,
            None,
            "a stored address that isn't a web address is dropped"
        );
        assert!(forge_author_from_json(r#"{"login":" "}"#).is_err());
    }

    #[test]
    fn validators_are_kept_per_call() {
        let stored = StoredValidators {
            request: Validators::new().with("pull", "\"abc\""),
            threads: Validators::new().with("threads", "digest"),
        };
        let json = validators_to_json(&stored).unwrap();
        assert_eq!(validators_from_json(&json).unwrap(), stored);
        assert_eq!(
            validators_from_json("{}").unwrap(),
            StoredValidators::default(),
            "a row made before any sync has nothing to send"
        );
        assert!(validators_from_json("[").is_err());
    }

    #[test]
    fn an_unfinished_review_remembers_which_submission_it_is() {
        let pending = PendingReview {
            submission: "sub-1".to_owned(),
            body_forge_id: Some("draft-9".to_owned()),
            head: Some("a".repeat(40)),
        };
        let json = pending_review_to_json(&pending).unwrap();
        assert_eq!(pending_review_from_json(&json).unwrap(), pending);
        let bare = pending_review_from_json(r#"{"submission":"s"}"#).unwrap();
        assert_eq!((bare.body_forge_id, bare.head), (None, None));
    }
}
