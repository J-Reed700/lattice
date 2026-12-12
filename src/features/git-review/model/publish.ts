/**
 * What of a linked review is going to the code host, and in what state (design
 * §11.7): pure functions over the backend's discussions. The backend decides
 * where a comment stands (local, pending, published, failed) and whether it can
 * be placed; this finds them, names their targets and words the outcome.
 *
 * Only a comment of the reader's own can be published. A draft the model wrote
 * is not pending until the reader has accepted it, so a list built here never
 * holds anything the reader hasn't seen and kept (design §11.7).
 */

import type * as Wire from '@/lib/bindings';

import { anchorLabel } from './discussions';
import { displayName } from './forge';
import { plural } from './format';

import type { ForgeLabels } from './forgeLabels';

export type PublishMode = Wire.PublishModeDto;
export type PublishState = Wire.CommentDto['publishState'];

/** A comment waiting to be published, with the discussion it is in. */
export interface PendingEntry {
  discussion: Wire.DiscussionDto;
  comment: Wire.CommentDto;
}

/**
 * A comment of the reader's, posted: what may be published. It is the reader's own whoever wrote it first: a draft
 * the model made and the reader accepted is posted, and the backend publishes it like any other. Only what the host
 * wrote is not theirs to send.
 */
const isPublishable = (comment: Wire.CommentDto): boolean => comment.author !== 'forge' && comment.status === 'posted';

/** The newest comment of the reader's in a discussion that has not been gathered or published, if there is one. */
export function newestLocalComment(discussion: Pick<Wire.DiscussionDto, 'comments'>): Wire.CommentDto | null {
  let newest: Wire.CommentDto | null = null;
  for (const comment of discussion.comments) {
    if (isPublishable(comment) && comment.publishState === 'local' && (newest === null || comment.createdAt >= newest.createdAt)) {
      newest = comment;
    }
  }
  return newest;
}

/**
 * Every comment the next submit sends, in the order they will be read: by file, by lines, by when they were written.
 * Those gathered into the review, and those that failed the last time, which a retry sends again unless the reader
 * leaves them out.
 */
export function queuedEntries(discussions: readonly Wire.DiscussionDto[]): PendingEntry[] {
  return discussions
    .flatMap((discussion) =>
      discussion.comments
        .filter((comment) => isPublishable(comment) && (comment.publishState === 'pending' || comment.publishState === 'failed'))
        .map((comment) => ({ discussion, comment })),
    )
    .sort(
      (a, b) =>
        a.discussion.anchor.path.localeCompare(b.discussion.anchor.path) ||
        a.discussion.anchor.startLine - b.discussion.anchor.startLine ||
        a.comment.createdAt - b.comment.createdAt,
    );
}

/** Whether the host refused the comment the last time it was sent. */
export const hasFailed = ({ comment }: PendingEntry): boolean => comment.publishState === 'failed';

/**
 * Whether a comment can go as a comment on its file when its lines can't hold it: the first comment of a discussion
 * the host doesn't have. A reply, or a comment in a thread the host has, is posted into that thread, never on a file.
 */
export const canBeOnFile = ({ discussion, comment }: PendingEntry): boolean =>
  discussion.origin !== 'forge' && discussion.comments[0]?.id === comment.id;

/** Where a comment lands, in words: "Reply to Bob · src/a.rs, lines 4–5 (head)" or "src/a.rs, line 9 (head)". */
export function describeTarget({ discussion, comment }: PendingEntry): string {
  const place = `${discussion.anchor.path}, ${anchorLabel(discussion.anchor)}`;
  const first = discussion.comments[0];
  const isReply = first !== undefined && first.id !== comment.id;
  if (!isReply) return place;
  const toWhom = first.author === 'forge' && first.forgeAuthor ? displayName(first.forgeAuthor) : 'the thread';
  return `Reply to ${toWhom} · ${place}`;
}

/**
 * Why a comment can't be sent where it was written, or `null` when it can: its lines or its file are not in the
 * round. A thread that is on the host already has its place there, so a reply to it needs no lines.
 */
export function unplaceable({ discussion }: PendingEntry): string | null {
  if (discussion.origin === 'forge') return null;
  if (discussion.anchorStatus === 'file_gone') return 'The file this was written on is not in this round.';
  if (discussion.anchorStatus === 'outdated') return 'The lines this was written on have changed since.';
  return null;
}

const STATE_LABELS: Record<PublishState, string> = {
  local: 'Only in Lattice',
  pending: 'Posts with your review',
  published: 'Published',
  failed: 'Failed',
};

export const describePublishState = (state: PublishState): string => STATE_LABELS[state];

/** Whether a submit left part of the review unsent: a comment that didn't go, or the summary. */
export const isIncomplete = (outcome: Wire.SubmitOutcomeDto): boolean => outcome.failed.length > 0 || outcome.summaryError !== null;

/**
 * What a submit did, in a sentence: how many went, and whether the verdict did. A host that keeps a review's
 * comments to itself until all of them are in (`privateUntilSent`) has published none of them while part failed:
 * what went is only waiting there.
 */
export function describeSubmit(outcome: Wire.SubmitOutcomeDto, words: Pick<ForgeLabels, 'host' | 'privateUntilSent'>): string {
  const sent = plural(outcome.published, 'comment', 'comments');
  if (!isIncomplete(outcome)) {
    return outcome.verdictApplied ? `Published ${sent} and your verdict.` : `Published ${sent}.`;
  }
  const left = outcome.failed.length > 0 ? `${plural(outcome.failed.length, 'comment', 'comments')} didn't go.` : "The summary didn't go.";
  if (words.privateUntilSent) {
    const one = outcome.published === 1;
    return `${sent} ${one ? 'is' : 'are'} kept on ${words.host} as ${one ? 'a private draft' : 'private drafts'}, and nothing is public yet. ${left}`;
  }
  return `Published ${sent}. ${left}`;
}

/** What each verdict says, under the picker: the words that tell a person what they are about to do. */
export const VERDICT_HINTS: Readonly<Record<Wire.ReviewVerdictDto, string>> = {
  comment: 'Feedback only: it neither approves nor blocks.',
  approve: 'Say this is good to go.',
  requestChanges: 'Ask for changes before it goes on.',
};

/** What a submit will send, in one line: "3 comments on 2 files · Approve". */
export function describeOutgoing(entries: readonly PendingEntry[], verdict: string): string {
  const files = new Set(entries.map((entry) => entry.discussion.anchor.path)).size;
  const comments =
    entries.length === 0 ? 'No comments' : `${plural(entries.length, 'comment', 'comments')} on ${plural(files, 'file', 'files')}`;
  return `${comments} · ${verdict}`;
}
