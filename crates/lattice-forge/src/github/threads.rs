//! Code threads (GraphQL) and the conversation (REST).
//!
//! GitHub's REST review comments say nothing about whether a thread is
//! resolved or outdated; its GraphQL `reviewThreads` do. A thread's id here
//! is GraphQL's own node id, which is also what resolving needs.

use std::collections::HashSet;

use lattice_core::application::ports::forge::{
    Fetched, ForgeComment, ForgeThread, ForgeThreadId, ForgeUser, Listing, TimelineItem, Validators,
};
use lattice_core::domain::git_review::forge::{ChangeRequestState, ReviewerVerdict};
use lattice_core::domain::git_review::forge_position::{DiffPosition, LinePoint, PositionTarget};
use lattice_core::domain::git_review::{ChangeRequestRef, CommitId, ForgeKind, RepoPath, Side};
use lattice_core::shared::error::Result;
use reqwest::StatusCode;
use serde::de::DeserializeOwned;
use serde_json::json;

use super::wire::{
    self, author, state_after, verdict_of, Event, GqlComment, GqlThread, IssueComment, Review,
    ThreadCommentsData, ThreadsData,
};
use super::{owner_and_repo, GithubForge};
use crate::client::PAGES_BODY_LIMIT;
use crate::common::{commit_id, digest_of, millis, same_host, sort_timeline, PER_PAGE};
use crate::markers::strip_markers;
use crate::positions::split_suggestion;

/// What a sync keeps of the threads, to tell whether the next read differs.
const THREADS: &str = "threads";
/// A pull request's `closed` and `merged` events are made in one moment; this
/// is how far apart two may be and still be one.
const SAME_MOMENT_MS: i64 = 1_000;

pub(super) const THREADS_QUERY: &str = "
query($owner: String!, $name: String!, $number: Int!, $after: String) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      headRefOid
      reviewThreads(first: 100, after: $after) {
        pageInfo { hasNextPage endCursor }
        nodes {
          id
          isResolved
          isOutdated
          path
          line
          originalLine
          startLine
          originalStartLine
          diffSide
          startDiffSide
          subjectType
          comments(first: 100) {
            totalCount
            pageInfo { hasNextPage endCursor }
            nodes {
              state
              fullDatabaseId
              url
              body
              createdAt
              updatedAt
              author { login avatarUrl url ... on User { name } }
              commit { oid }
              originalCommit { oid }
            }
          }
        }
      }
    }
  }
}";

pub(super) const THREAD_COMMENTS_QUERY: &str = "
query($id: ID!, $after: String) {
  node(id: $id) {
    ... on PullRequestReviewThread {
      comments(first: 100, after: $after) {
        totalCount
        pageInfo { hasNextPage endCursor }
        nodes {
          state
          fullDatabaseId
          url
          body
          createdAt
          updatedAt
          author { login avatarUrl url ... on User { name } }
          commit { oid }
          originalCommit { oid }
        }
      }
    }
  }
}";

pub(super) const ROOT_COMMENT_QUERY: &str = "
query($id: ID!) {
  node(id: $id) {
    ... on PullRequestReviewThread {
      comments(first: 1) { nodes { fullDatabaseId } }
    }
  }
}";

/// A comment's 64-bit REST id, as the queries here ask for it.
const FULL_ID: &str = "fullDatabaseId";
/// The 32-bit id it replaces, which is all that GitHub Enterprise Server
/// before 3.16 has.
const LEGACY_ID: &str = "databaseId";

/// Which id field the server has, learned from its first answer so that a
/// read of many pages is refused once at most.
enum CommentIds {
    Full,
    Legacy,
}

impl GithubForge {
    /// Runs `query`, which asks for [`FULL_ID`], falling back to [`LEGACY_ID`]
    /// on a server without it. Also returns the answer's size in bytes.
    async fn query_comments<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: &serde_json::Value,
        ids: &mut CommentIds,
    ) -> Result<(T, u64)> {
        if matches!(ids, CommentIds::Full) {
            if let Some(answer) = self
                .client
                .graphql_query_unless_missing(query, FULL_ID, variables)
                .await?
            {
                return Ok(answer);
            }
            *ids = CommentIds::Legacy;
        }
        self.client
            .graphql_query_counted(&query.replace(FULL_ID, LEGACY_ID), variables)
            .await
    }

    pub(super) async fn read_threads(
        &self,
        cr: &ChangeRequestRef,
        seen: &Validators,
    ) -> Result<Fetched<Listing<ForgeThread>>> {
        let threads = self.fetch_threads(cr).await?;
        // GraphQL has no ETag, so the answer is compared by what is in it.
        let digest = digest_of(&threads);
        if seen.get(THREADS) == Some(digest.as_str()) {
            return Ok(Fetched::NotModified);
        }
        Ok(Fetched::Fresh(
            threads,
            Validators::new().with(THREADS, digest),
        ))
    }

    /// Every code thread of the pull request, paginating both `reviewThreads`
    /// and each thread's nested `comments` up to [`PAGES_BODY_LIMIT`] physical
    /// OOM protection.
    pub(super) async fn fetch_threads(
        &self,
        cr: &ChangeRequestRef,
    ) -> Result<Listing<ForgeThread>> {
        same_host(self.client.host(), cr)?;
        let (owner, repo) = owner_and_repo(&cr.project)?;
        let mut threads = Vec::new();
        let mut truncated = false;
        let mut cursor: Option<String> = None;
        let mut ids = CommentIds::Full;
        let mut seen_thread_cursors: HashSet<String> = HashSet::new();
        let mut read_bytes = 0u64;
        loop {
            let variables = json!({
                "owner": owner,
                "name": repo,
                "number": cr.number,
                "after": cursor,
            });
            let (data, size): (ThreadsData, u64) = self
                .query_comments(THREADS_QUERY, &variables, &mut ids)
                .await?;
            read_bytes = read_bytes.saturating_add(size);
            let pull = data
                .repository
                .and_then(|repository| repository.pull_request)
                .ok_or_else(|| self.client.status_error(StatusCode::NOT_FOUND, None, false))?;
            let head = commit_id(ForgeKind::GitHub, &pull.head_ref_oid)?;
            let page_had_threads = !pull.review_threads.nodes.is_empty();
            for mut node in pull.review_threads.nodes.into_iter().flatten() {
                if node.comments.page_info.has_next_page {
                    self.fetch_remaining_thread_comments(
                        &mut node,
                        &mut ids,
                        &mut read_bytes,
                        &mut truncated,
                    )
                    .await?;
                }
                truncated |= has_unread_comments(&node);
                if let Some(thread) = thread_from(node, &head) {
                    threads.push(thread);
                }
            }
            let page = pull.review_threads.page_info;
            if !page.has_next_page {
                return Ok(Listing {
                    items: threads,
                    truncated,
                });
            }
            if !page_had_threads || read_bytes >= PAGES_BODY_LIMIT {
                return Ok(Listing {
                    items: threads,
                    truncated: true,
                });
            }
            let Some(next) = page
                .end_cursor
                .filter(|c| !c.is_empty() && seen_thread_cursors.insert(c.clone()))
            else {
                return Ok(Listing {
                    items: threads,
                    truncated: true,
                });
            };
            cursor = Some(next);
        }
    }

    async fn fetch_remaining_thread_comments(
        &self,
        node: &mut GqlThread,
        ids: &mut CommentIds,
        read_bytes: &mut u64,
        truncated: &mut bool,
    ) -> Result<()> {
        let mut seen_cursors: HashSet<String> = HashSet::new();
        while node.comments.page_info.has_next_page {
            if *read_bytes >= PAGES_BODY_LIMIT {
                *truncated = true;
                break;
            }
            let Some(after) = node
                .comments
                .page_info
                .end_cursor
                .clone()
                .filter(|c| !c.is_empty() && seen_cursors.insert(c.clone()))
            else {
                *truncated = true;
                break;
            };
            let variables = json!({
                "id": node.id,
                "after": after,
            });
            let (data, size): (ThreadCommentsData, u64) = self
                .query_comments(THREAD_COMMENTS_QUERY, &variables, ids)
                .await?;
            *read_bytes = read_bytes.saturating_add(size);
            let Some(more) = data.node.and_then(|n| n.comments) else {
                *truncated = true;
                break;
            };
            if more.nodes.is_empty() {
                if more.page_info.has_next_page {
                    *truncated = true;
                } else {
                    node.comments.page_info = more.page_info;
                }
                break;
            }
            node.comments.total_count = node.comments.total_count.max(more.total_count);
            node.comments.nodes.extend(more.nodes);
            node.comments.page_info = more.page_info;
        }
        Ok(())
    }

    // --- The conversation ---------------------------------------------

    pub(super) async fn read_timeline(
        &self,
        cr: &ChangeRequestRef,
    ) -> Result<Listing<TimelineItem>> {
        same_host(self.client.host(), cr)?;
        let (owner, repo) = owner_and_repo(&cr.project)?;
        let number = cr.number.to_string();
        let per_page = [("per_page", PER_PAGE)];

        let comments_url = self.client.url_with(
            &["repos", owner, repo, "issues", &number, "comments"],
            &per_page,
        )?;
        let comments = self
            .client
            .get_pages::<IssueComment>(comments_url, usize::MAX)
            .await?;
        let reviews_url = self.client.url_with(
            &["repos", owner, repo, "pulls", &number, "reviews"],
            &per_page,
        )?;
        let reviews = self
            .client
            .get_pages::<Review>(reviews_url, usize::MAX)
            .await?;
        let events_url = self.client.url_with(
            &["repos", owner, repo, "issues", &number, "events"],
            &per_page,
        )?;
        let events = self
            .client
            .get_pages::<Event>(events_url, usize::MAX)
            .await?;
        let commits = self.list_commits(cr).await?;
        let truncated = comments.more || reviews.more || events.more || commits.truncated;

        let mut items: Vec<TimelineItem> = Vec::new();
        for comment in comments.items {
            items.push(TimelineItem::Comment {
                id: comment.id.to_string(),
                author: author(comment.user),
                body_md: strip_markers(&comment.body.unwrap_or_default()),
                at: millis(Some(&comment.created_at)),
                url: comment.html_url,
            });
        }
        for review in reviews.items {
            let Some(verdict) = verdict_of(&review.state) else {
                continue;
            };
            // A review's summary carries Lattice's hidden marker when Lattice
            // sent it; nobody is shown that.
            let body_md = strip_markers(&review.body.unwrap_or_default());
            // A review that only holds inline comments is those threads, not
            // a line in the conversation.
            if verdict == ReviewerVerdict::Commented && body_md.trim().is_empty() {
                continue;
            }
            items.push(TimelineItem::Review {
                author: author(review.user),
                verdict,
                body_md,
                at: millis(review.submitted_at.as_deref()),
            });
        }
        for event in events.items {
            let Some(state) = state_after(&event.event) else {
                continue;
            };
            items.push(TimelineItem::State {
                state,
                by: event.actor.map(ForgeUser::from),
                at: millis(Some(&event.created_at)),
            });
        }
        drop_closed_at_merge(&mut items);
        items.extend(crate::common::pushes(&commits.items));
        sort_timeline(&mut items);
        Ok(Listing { items, truncated })
    }

    // --- Finding a thread's parts -------------------------------------

    /// The REST id of a thread's first comment, which replies are posted to.
    pub(super) async fn root_comment_id(&self, thread: &ForgeThreadId) -> Result<u64> {
        let variables = json!({ "id": thread.as_str() });
        let (data, _): (wire::RootCommentData, u64) = self
            .query_comments(ROOT_COMMENT_QUERY, &variables, &mut CommentIds::Full)
            .await?;
        data.node
            .and_then(|node| node.comments)
            .and_then(|comments| comments.nodes.into_iter().flatten().next())
            .and_then(|comment| comment.comment_id())
            .ok_or_else(|| self.client.status_error(StatusCode::NOT_FOUND, None, false))
    }

    /// The thread whose first comment is the REST comment `comment_id`.
    pub(super) async fn thread_of_comment(
        &self,
        cr: &ChangeRequestRef,
        comment_id: u64,
    ) -> Result<Option<ForgeThreadId>> {
        let wanted = comment_id.to_string();
        Ok(self
            .fetch_threads(cr)
            .await?
            .items
            .into_iter()
            .find(|thread| {
                thread
                    .comments
                    .first()
                    .is_some_and(|first| first.id == wanted)
            })
            .map(|thread| thread.id))
    }
}

/// A GraphQL thread as a domain thread, or `None` when it has nothing Lattice
/// can place (no comments, or a path that isn't one).
///
/// A thread GitHub calls outdated keeps the position it was made at, on the
/// commit it was made on; any other is where it is now, on the head.
fn thread_from(node: GqlThread, head: &CommitId) -> Option<ForgeThread> {
    let path = RepoPath::parse(&node.path).ok()?;
    let target = target_of(&node);
    // A comment still in the viewer's own pending review is on GitHub for
    // nobody else yet, and v1 doesn't import such drafts (design §11.6): a
    // thread of only those is left out, and a pending reply is left out of
    // its thread.
    let visible: Vec<GqlComment> = node
        .comments
        .nodes
        .into_iter()
        .flatten()
        .filter(|comment| !is_pending(comment))
        .collect();
    let first = visible.first()?;
    let commit = if node.is_outdated {
        first
            .original_commit
            .as_ref()
            .or(first.commit.as_ref())
            .and_then(|commit| CommitId::parse(&commit.oid).ok())
    } else {
        Some(head.clone())
    };
    let url = first.url.clone();
    let comments: Vec<ForgeComment> = visible.into_iter().filter_map(comment_from).collect();
    if comments.is_empty() {
        return None;
    }
    Some(ForgeThread {
        id: ForgeThreadId::new(node.id),
        url,
        position: DiffPosition {
            path,
            old_path: None,
            target,
        },
        commit,
        resolved: node.is_resolved,
        outdated: node.is_outdated,
        comments,
    })
}

fn is_pending(comment: &GqlComment) -> bool {
    comment.state.as_deref() == Some("PENDING")
}

/// Whether GitHub holds more comments of the thread than it sent.
fn has_unread_comments(node: &GqlThread) -> bool {
    node.comments.page_info.has_next_page
        || usize::try_from(node.comments.total_count)
            .is_ok_and(|total| total > node.comments.nodes.len())
}

/// A pull request's `closed` and `merged` events are made together when it
/// is merged, and "merged" says it all: the `closed` beside one is dropped.
fn drop_closed_at_merge(items: &mut Vec<TimelineItem>) {
    let merged: Vec<i64> = items
        .iter()
        .filter_map(|item| match item {
            TimelineItem::State {
                state: ChangeRequestState::Merged,
                at,
                ..
            } => Some(*at),
            _ => None,
        })
        .collect();
    items.retain(|item| {
        !matches!(
            item,
            TimelineItem::State { state: ChangeRequestState::Closed, at, .. }
                if merged.iter().any(|when| (when - at).abs() <= SAME_MOMENT_MS)
        )
    });
}

fn target_of(node: &GqlThread) -> PositionTarget {
    if node.subject_type.as_deref() == Some("FILE") {
        return PositionTarget::File;
    }
    let (line, start_line) = if node.is_outdated {
        (node.original_line, node.original_start_line)
    } else {
        (node.line.or(node.original_line), node.start_line)
    };
    let Some(line) = line else {
        return PositionTarget::File;
    };
    let end = point(node.diff_side.as_deref(), line);
    let start = match start_line {
        Some(first) => point(
            node.start_diff_side
                .as_deref()
                .or(node.diff_side.as_deref()),
            first,
        ),
        None => end,
    };
    PositionTarget::Lines { start, end }
}

/// GitHub names a line by its number and a side: `LEFT` is the base.
fn point(side: Option<&str>, line: u32) -> LinePoint {
    match side {
        Some("LEFT") => LinePoint {
            side: Side::Base,
            old_line: Some(line),
            new_line: None,
        },
        _ => LinePoint {
            side: Side::Head,
            old_line: None,
            new_line: Some(line),
        },
    }
}

fn comment_from(comment: GqlComment) -> Option<ForgeComment> {
    // The comment may be one Lattice sent, with its hidden marker.
    let (body, suggestion) =
        split_suggestion(&strip_markers(comment.body.as_deref().unwrap_or_default()));
    Some(ForgeComment {
        id: comment.comment_id()?.to_string(),
        author: comment
            .author
            .map_or_else(crate::common::ghost, ForgeUser::from),
        body,
        suggestion,
        suggestion_span: None,
        created_at: millis(comment.created_at.as_deref()),
        updated_at: millis(
            comment
                .updated_at
                .as_deref()
                .or(comment.created_at.as_deref()),
        ),
        url: comment.url,
    })
}

#[cfg(test)]
#[path = "threads_tests.rs"]
mod tests;
