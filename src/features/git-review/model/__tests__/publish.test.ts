import { describe, expect, it } from 'vitest';

import type * as Wire from '@/lib/bindings';

import { anchorFixture, commentFixture, discussionFixture, draftFixture } from '../../__tests__/discussionFixtures';
import { forgeCommentFixture, forgeThreadFixture, ownCommentFixture } from '../../components/forge/__tests__/forgeFixtures';
import { forgeLabels } from '../forgeLabels';
import {
  describeOutgoing,
  describePublishState,
  describeSubmit,
  describeTarget,
  hasFailed,
  isIncomplete,
  newestLocalComment,
  queuedEntries,
  unplaceable,
  VERDICT_HINTS,
  type PendingEntry,
} from '../publish';

const own = (id: string, publishState: Wire.CommentDto['publishState'], over: Partial<Wire.CommentDto> = {}) =>
  ownCommentFixture({ id, publishState, ...over });

describe('the comment to gather into the review', () => {
  it('is the newest of the reader’s own that nothing has been done with', () => {
    const discussion = discussionFixture({
      comments: [
        own('old', 'local', { createdAt: 10 }),
        own('new', 'local', { createdAt: 30 }),
        own('queued', 'pending', { createdAt: 40 }),
        own('posted', 'published', { createdAt: 50 }),
      ],
    });
    expect(newestLocalComment(discussion)?.id).toBe('new');
  });

  it('is a draft of the model’s once the reader has accepted it, as it is for the backend', () => {
    const accepted = own('accepted', 'local', { author: 'assistant', status: 'posted' });
    expect(newestLocalComment(discussionFixture({ comments: [accepted] }))?.id).toBe('accepted');
  });

  it('is none when the discussion holds only the host’s comments, a draft, or comments already gathered', () => {
    expect(newestLocalComment(forgeThreadFixture())).toBeNull();
    expect(newestLocalComment(discussionFixture({ comments: [draftFixture({ publishState: 'local' })] }))).toBeNull();
    expect(newestLocalComment(discussionFixture({ comments: [own('a', 'pending'), own('b', 'failed')] }))).toBeNull();
  });
});

describe('what a review will publish', () => {
  it('lists the reader’s pending comments in reading order, and nothing the reader has not kept', () => {
    const entries = queuedEntries([
      discussionFixture({ id: 'd2', anchor: anchorFixture({ path: 'src/b.rs', startLine: 3 }), comments: [own('b', 'pending')] }),
      discussionFixture({
        id: 'd1',
        anchor: anchorFixture({ path: 'src/a.rs', startLine: 9 }),
        comments: [own('a2', 'pending', { createdAt: 20 }), own('a1', 'pending', { createdAt: 10 }), own('local', 'local')],
      }),
      discussionFixture({ id: 'd3', anchor: anchorFixture({ path: 'src/a.rs', startLine: 2 }), comments: [own('first', 'pending')] }),
      // A draft is not the reader's until accepted, and what the host wrote is not theirs to publish.
      discussionFixture({ id: 'd4', comments: [draftFixture({ publishState: 'pending' }), forgeCommentFixture({ publishState: 'pending' })] }),
    ]);
    expect(entries.map((entry) => entry.comment.id)).toEqual(['first', 'a1', 'a2', 'b']);
  });

  it('includes a draft of the model’s the reader accepted, which the backend publishes like their own', () => {
    const entries = queuedEntries([
      discussionFixture({ comments: [own('accepted', 'pending', { author: 'assistant', status: 'posted' })] }),
    ]);
    expect(entries.map((entry) => entry.comment.id)).toEqual(['accepted']);
  });

  it('includes what failed to go, which a retry sends again, and says which it is', () => {
    const entries = queuedEntries([
      discussionFixture({ comments: [own('a', 'failed', { publishError: 'Not allowed', createdAt: 5 }), own('b', 'published')] }),
      forgeThreadFixture({ id: 'x', comments: [forgeCommentFixture(), own('c', 'failed', { createdAt: 6 })] }),
      discussionFixture({ id: 'y', comments: [own('d', 'pending', { createdAt: 7 })] }),
    ]);
    expect(entries.map((entry) => entry.comment.id)).toEqual(['a', 'c', 'd']);
    expect(entries.map(hasFailed)).toEqual([true, true, false]);
  });
});

describe('where a comment lands', () => {
  it('names the file and the lines, with the side', () => {
    const entry = { discussion: discussionFixture({ anchor: anchorFixture({ path: 'src/a.rs', startLine: 4, lineCount: 2 }) }), comment: own('c1', 'pending') };
    expect(describeTarget(entry)).toBe('src/a.rs, lines 4–5 (head)');
  });

  it('names who a reply is to', () => {
    const thread = forgeThreadFixture({ comments: [forgeCommentFixture(), own('mine', 'pending')] });
    expect(describeTarget({ discussion: thread, comment: own('mine', 'pending') })).toBe('Reply to Bob Stone · src/a.rs, lines 4–5 (head)');
    const local = discussionFixture({ comments: [own('first', 'local'), own('second', 'pending')] });
    expect(describeTarget({ discussion: local, comment: own('second', 'pending') })).toBe('Reply to the thread · src/a.rs, lines 4–5 (head)');
  });

  it('says why a comment cannot be placed, and is silent for one that can', () => {
    const entry = (anchorStatus: Wire.AnchorStatusDto) => ({ discussion: discussionFixture({ anchorStatus }), comment: own('c', 'pending') });
    expect(unplaceable(entry('current'))).toBeNull();
    expect(unplaceable(entry('moved'))).toBeNull();
    expect(unplaceable(entry('outdated'))).toMatch(/lines this was written on have changed/);
    expect(unplaceable(entry('file_gone'))).toMatch(/file this was written on is not in this round/);
  });

  it('asks no lines of a reply to a thread that is on the host, whatever became of the lines', () => {
    const thread = forgeThreadFixture({ anchorStatus: 'outdated', comments: [forgeCommentFixture(), own('mine', 'pending')] });
    expect(unplaceable({ discussion: thread, comment: own('mine', 'pending') })).toBeNull();
  });
});

describe('words', () => {
  it('names each state of a comment', () => {
    expect(describePublishState('local')).toBe('Only in Lattice');
    expect(describePublishState('pending')).toBe('Posts with your review');
    expect(describePublishState('published')).toBe('Published');
    expect(describePublishState('failed')).toBe('Failed');
  });

  it('says what a submit did', () => {
    const outcome = (over: Partial<Wire.SubmitOutcomeDto>): Wire.SubmitOutcomeDto => ({
      published: 3,
      failed: [],
      summaryError: null,
      resolveErrors: [],
      verdictApplied: true,
      verdictError: null,
      webUrl: 'https://git.example.com/review/1',
      ...over,
    });
    const github = forgeLabels('github');
    const gitlab = forgeLabels('gitlab');
    expect(describeSubmit(outcome({}), github)).toBe('Published 3 comments and your verdict.');
    expect(describeSubmit(outcome({ published: 1, verdictApplied: false }), github)).toBe('Published 1 comment.');
    const partial = outcome({ published: 2, verdictApplied: false, failed: [{ commentId: 'c', error: 'No' }] });
    expect(describeSubmit(partial, github)).toBe("Published 2 comments. 1 comment didn't go.");
    // Where a host keeps the review to itself until it is whole, nothing is public while part of it failed.
    expect(describeSubmit(partial, gitlab)).toBe(
      "2 comments are kept on GitLab as private drafts, and nothing is public yet. 1 comment didn't go.",
    );
    expect(describeSubmit({ ...partial, published: 1 }, gitlab)).toBe(
      "1 comment is kept on GitLab as a private draft, and nothing is public yet. 1 comment didn't go.",
    );
    const summary = outcome({ published: 3, verdictApplied: false, summaryError: 'No' });
    expect(describeSubmit(summary, github)).toBe("Published 3 comments. The summary didn't go.");
  });

  it('counts a summary that did not go as part of the review that did not', () => {
    const outcome: Wire.SubmitOutcomeDto = {
      published: 1,
      failed: [],
      summaryError: null,
      resolveErrors: [],
      verdictApplied: true,
      verdictError: null,
      webUrl: null,
    };
    expect(isIncomplete(outcome)).toBe(false);
    expect(isIncomplete({ ...outcome, summaryError: 'No' })).toBe(true);
    expect(isIncomplete({ ...outcome, failed: [{ commentId: 'c', error: 'No' }] })).toBe(true);
  });
});

describe('describeOutgoing', () => {
  const entry = (path: string): PendingEntry => ({
    discussion: discussionFixture({ anchor: anchorFixture({ path }) }),
    comment: commentFixture(),
  });

  it('counts the comments and the files they are on, with the verdict', () => {
    expect(describeOutgoing([entry('a.rs'), entry('a.rs'), entry('b.rs')], 'Approve')).toBe('3 comments on 2 files · Approve');
    expect(describeOutgoing([entry('a.rs')], 'Comment')).toBe('1 comment on 1 file · Comment');
  });

  it('has the verdict alone when there is nothing else to send', () => {
    expect(describeOutgoing([], 'Request changes')).toBe('No comments · Request changes');
  });

  it('has something to say for every verdict', () => {
    expect(Object.keys(VERDICT_HINTS).sort()).toEqual(['approve', 'comment', 'requestChanges']);
    for (const hint of Object.values(VERDICT_HINTS)) expect(hint).not.toBe('');
  });
});
