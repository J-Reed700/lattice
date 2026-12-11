import { beforeEach, describe, expect, it } from 'vitest';

import { COMMAND_PLUGINS } from '@/shared/ipc/routes.generated';
import { mockIPC } from '@/tests/setup';

import { anchorFixture } from '../../__tests__/discussionFixtures';
import { gitReviewDiscussionsApi } from '../discussionsClient';

const lastCall = () => mockIPC.mock.calls[mockIPC.mock.calls.length - 1] as [string, Record<string, unknown>];

beforeEach(() => {
  mockIPC.mockReset();
  mockIPC.mockResolvedValue(null);
});

describe('gitReviewDiscussionsApi', () => {
  it('sends every method to a registered command through the plugin that owns it', async () => {
    for (const [name, call] of Object.entries(gitReviewDiscussionsApi) as [string, (...args: unknown[]) => Promise<unknown>][]) {
      mockIPC.mockClear();
      await call('arg-1', 'arg-2', 'arg-3');
      const [route] = lastCall();
      const [, plugin, command] = /^plugin:([^|]+)\|(.+)$/.exec(route) ?? [];
      expect(command, `${name} → ${route}`).toMatch(/^git_review_/);
      expect(COMMAND_PLUGINS[command as keyof typeof COMMAND_PLUGINS], `${name} → ${route}`).toBe(plugin);
    }
  });

  it('names its arguments as the commands receive them', async () => {
    await gitReviewDiscussionsApi.gitReviewDiscussions('r1');
    expect(lastCall()).toEqual(['plugin:git-review|git_review_discussions', { reviewId: 'r1', path: null }]);
    await gitReviewDiscussionsApi.gitReviewDiscussions('r1', 'src/a.rs');
    expect(lastCall()[1]).toEqual({ reviewId: 'r1', path: 'src/a.rs' });

    const anchor = anchorFixture();
    await gitReviewDiscussionsApi.gitReviewAddDiscussion('r1', anchor, 'must_fix', 'Fix this', 'let a = 1;');
    expect(lastCall()).toEqual([
      'plugin:git-review|git_review_add_discussion',
      { reviewId: 'r1', anchor, kind: 'must_fix', body: 'Fix this', suggestion: 'let a = 1;' },
    ]);
    await gitReviewDiscussionsApi.gitReviewAddDiscussion('r1', anchor, 'nit', 'Spacing');
    expect(lastCall()[1]).toMatchObject({ suggestion: null });

    await gitReviewDiscussionsApi.gitReviewAddComment('d1', 'question', 'Why?');
    expect(lastCall()).toEqual(['plugin:git-review|git_review_add_comment', { discussionId: 'd1', kind: 'question', body: 'Why?', suggestion: null }]);

    await gitReviewDiscussionsApi.gitReviewEditComment('c1', { body: 'Better' });
    expect(lastCall()).toEqual(['plugin:git-review|git_review_edit_comment', { commentId: 'c1', kind: null, body: 'Better', suggestion: null }]);
    // What an edit does to the suggestion is said in words: an empty suggestion is a request, not an absence.
    for (const suggestion of [{ action: 'keep' }, { action: 'remove' }, { action: 'replace', text: '' }, { action: 'replace', text: 'x' }] as const) {
      await gitReviewDiscussionsApi.gitReviewEditComment('c1', { kind: 'nit', suggestion });
      expect(lastCall()[1]).toEqual({ commentId: 'c1', kind: 'nit', body: null, suggestion });
    }

    await gitReviewDiscussionsApi.gitReviewDeleteComment('c1');
    expect(lastCall()[1]).toEqual({ commentId: 'c1' });

    await gitReviewDiscussionsApi.gitReviewSetDiscussionState('d1', 'resolved');
    expect(lastCall()[1]).toEqual({ discussionId: 'd1', state: 'resolved' });

    await gitReviewDiscussionsApi.gitReviewAcceptDrafts(['c1', 'c2']);
    expect(lastCall()).toEqual(['plugin:git-review|git_review_accept_drafts', { commentIds: ['c1', 'c2'] }]);
    await gitReviewDiscussionsApi.gitReviewDismissDrafts(['c3']);
    expect(lastCall()).toEqual(['plugin:git-review|git_review_dismiss_drafts', { commentIds: ['c3'] }]);

    const options = { whitespace: 'ignoreAll', eol: 'exact' } as const;
    await gitReviewDiscussionsApi.gitReviewInterdiff('r1', 'src/a.rs', 2, options, true);
    expect(lastCall()).toEqual([
      'plugin:git-review|git_review_interdiff',
      { reviewId: 'r1', path: 'src/a.rs', fromSequence: 2, options, extended: true },
    ]);

    await gitReviewDiscussionsApi.gitReviewWatch('r1');
    expect(lastCall()).toEqual(['plugin:git-review|git_review_watch', { reviewId: 'r1' }]);
    await gitReviewDiscussionsApi.gitReviewUnwatch('r1');
    expect(lastCall()).toEqual(['plugin:git-review|git_review_unwatch', { reviewId: 'r1' }]);
  });
});
