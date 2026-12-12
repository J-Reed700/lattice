import { beforeEach, describe, expect, it } from 'vitest';

import { COMMAND_PLUGINS } from '@/shared/ipc/routes.generated';
import { mockIPC } from '@/tests/setup';

import { EMPTY_FILTER } from '../../model/filter';
import { gitReviewPassApi } from '../passClient';

const lastCall = () => mockIPC.mock.calls[mockIPC.mock.calls.length - 1] as [string, Record<string, unknown>];

beforeEach(() => {
  mockIPC.mockReset();
  mockIPC.mockResolvedValue(null);
});

describe('gitReviewPassApi', () => {
  it('sends every method to a registered command through the plugin that owns it', async () => {
    for (const [name, call] of Object.entries(gitReviewPassApi) as [string, (...args: unknown[]) => Promise<unknown>][]) {
      mockIPC.mockClear();
      await call('arg-1', 'arg-2', 'arg-3');
      const [route] = lastCall();
      const [, plugin, command] = /^plugin:([^|]+)\|(.+)$/.exec(route) ?? [];
      expect(command, `${name} → ${route}`).toMatch(/^git_review_/);
      expect(COMMAND_PLUGINS[command as keyof typeof COMMAND_PLUGINS], `${name} → ${route}`).toBe(plugin);
    }
  });

  it('names its arguments as the commands receive them, with the second look left to the backend unless said', async () => {
    await gitReviewPassApi.gitReviewStartAiPass('r1', EMPTY_FILTER, 'c1');
    expect(lastCall()).toEqual([
      'plugin:git-review|git_review_start_ai_pass',
      { reviewId: 'r1', filter: EMPTY_FILTER, conversationId: 'c1', verify: null },
    ]);
    await gitReviewPassApi.gitReviewStartAiPass('r1', EMPTY_FILTER, 'c1', false);
    expect(lastCall()[1]).toMatchObject({ verify: false });

    await gitReviewPassApi.gitReviewCancelAiPass('j1');
    expect(lastCall()).toEqual(['plugin:git-review|git_review_cancel_ai_pass', { jobId: 'j1' }]);
  });
});
