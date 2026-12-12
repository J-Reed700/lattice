import { describe, expect, it } from 'vitest';

import type * as Wire from '@/lib/bindings';

import { anchorFixture, commentFixture, discussionFixture, draftFixture } from '../../__tests__/discussionFixtures';
import { forgeCommentFixture, forgeThreadFixture, ownCommentFixture } from '../../components/forge/__tests__/forgeFixtures';
import {
  describeOutgoing,
  describePublishState,
  describeSubmit,
  describeTarget,
  failedComments,
  newestLocalComment,
  pendingEntries,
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

  it('is none when the discussion holds only the host’s comments, a draft, or comments already gathered', () => {
    expect(newestLocalComment(forgeThreadFixture())).toBeNull();
    expect(newestLocalComment(discussionFixture({ comments: [draftFixture({ publishState: 'local' })] }))).toBeNull();
    expect(newestLocalComment(discussionFixture({ comments: [own('a', 'pending'), own('b', 'failed')] }))).toBeNull();
  });
});

describe('what a review will publish', () => {
  it('lists the reader’s pending comments in reading order, and nothing the reader has not kept', () => {
    const entries = pendingEntries([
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

  it('finds what failed to go, for a retry', () => {
    const failed = failedComments([
      discussionFixture({ comments: [own('a', 'failed', { publishError: 'Not allowed' }), own('b', 'published')] }),
      forgeThreadFixture({ id: 'x', comments: [forgeCommentFixture(), own('c', 'failed')] }),
    ]);
    expect(failed.map((entry) => entry.comment.id)).toEqual(['a', 'c']);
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
      resolveErrors: [],
      verdictApplied: true,
      verdictError: null,
      webUrl: 'https://git.example.com/review/1',
      ...over,
    });
    expect(describeSubmit(outcome({}))).toBe('Published 3 comments and your verdict.');
    expect(describeSubmit(outcome({ published: 1, verdictApplied: false }))).toBe('Published 1 comment.');
    expect(describeSubmit(outcome({ published: 2, verdictApplied: false, failed: [{ commentId: 'c', error: 'No' }] }))).toBe(
      "Published 2 comments. 1 comment didn't go.",
    );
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
