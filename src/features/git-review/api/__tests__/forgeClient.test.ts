import { beforeEach, describe, expect, it } from 'vitest';

import { COMMAND_PLUGINS } from '@/shared/ipc/routes.generated';
import { mockIPC } from '@/tests/setup';

import { projectFixture, refFixture } from '../../components/forge/__tests__/forgeFixtures';
import { gitReviewForgeApi } from '../forgeClient';
import { gitReviewForgePublishApi } from '../forgePublishClient';

const lastCall = () => mockIPC.mock.calls[mockIPC.mock.calls.length - 1] as [string, Record<string, unknown>];

beforeEach(() => {
  mockIPC.mockReset();
  mockIPC.mockResolvedValue(null);
});

describe.each([
  ['gitReviewForgeApi', gitReviewForgeApi],
  ['gitReviewForgePublishApi', gitReviewForgePublishApi],
])('%s', (_name, api) => {
  it('sends every method to a registered command through the plugin that owns it', async () => {
    for (const [name, call] of Object.entries(api) as [string, (...args: unknown[]) => Promise<unknown>][]) {
      mockIPC.mockClear();
      await call({ host: 'h', kind: 'gitlab' }, 'arg-2', 'arg-3');
      const [route] = lastCall();
      const [, plugin, command] = /^plugin:([^|]+)\|(.+)$/.exec(route) ?? [];
      expect(command, `${name} → ${route}`).toMatch(/^git_review_/);
      expect(COMMAND_PLUGINS[command as keyof typeof COMMAND_PLUGINS], `${name} → ${route}`).toBe(plugin);
    }
  });
});

describe('gitReviewForgeApi', () => {
  it('names its arguments as the commands receive them', async () => {
    await gitReviewForgeApi.gitReviewForgeHosts();
    expect(lastCall()[0]).toBe('plugin:git-review|git_review_forge_hosts');

    await gitReviewForgeApi.gitReviewSaveForgeHost({ host: 'git.example.com', kind: 'gitlab', token: 'secret' });
    expect(lastCall()).toEqual([
      'plugin:git-review|git_review_save_forge_host',
      { host: 'git.example.com', kind: 'gitlab', apiBase: null, aliases: [], token: 'secret', readOnly: null },
    ]);
    await gitReviewForgeApi.gitReviewSaveForgeHost({
      host: 'git.example.com',
      kind: 'gitlab',
      apiBase: 'https://git.example.com/api/v4',
      aliases: ['git-work'],
    });
    expect(lastCall()[1]).toEqual({
      host: 'git.example.com',
      kind: 'gitlab',
      apiBase: 'https://git.example.com/api/v4',
      aliases: ['git-work'],
      token: null,
      readOnly: null,
    });
    await gitReviewForgeApi.gitReviewSaveForgeHost({ host: 'git.example.com', kind: 'gitlab', readOnly: true });
    expect(lastCall()[1]).toMatchObject({ token: null, readOnly: true });

    await gitReviewForgeApi.gitReviewRemoveForgeHost('git.example.com');
    expect(lastCall()).toEqual(['plugin:git-review|git_review_remove_forge_host', { host: 'git.example.com' }]);
    await gitReviewForgeApi.gitReviewTestForgeHost('git.example.com');
    expect(lastCall()).toEqual(['plugin:git-review|git_review_test_forge_host', { host: 'git.example.com' }]);
    await gitReviewForgeApi.gitReviewForgeProjects('/code/app');
    expect(lastCall()).toEqual(['plugin:git-review|git_review_forge_projects', { root: '/code/app' }]);

    const project = projectFixture();
    const query = { reviewRequested: true, mine: false, open: true, text: null };
    await gitReviewForgeApi.gitReviewListChangeRequests(project, query);
    expect(lastCall()).toEqual(['plugin:git-review|git_review_list_change_requests', { project, query }]);

    await gitReviewForgeApi.gitReviewChangeRequest('r1');
    expect(lastCall()).toEqual(['plugin:git-review|git_review_change_request', { reviewId: 'r1' }]);
    await gitReviewForgeApi.gitReviewTimeline('r1');
    expect(lastCall()).toEqual(['plugin:git-review|git_review_timeline', { reviewId: 'r1' }]);
    await gitReviewForgeApi.gitReviewSyncForge('r1');
    expect(lastCall()).toEqual(['plugin:git-review|git_review_sync_forge', { reviewId: 'r1' }]);
    await gitReviewForgeApi.gitReviewLoadRemoteImage('r1', 'https://img.test/a.png');
    expect(lastCall()).toEqual(['plugin:git-review|git_review_load_remote_image', { reviewId: 'r1', url: 'https://img.test/a.png' }]);
  });

  it('opens a change request by its link or by its reference, never both', async () => {
    await gitReviewForgeApi.gitReviewOpenChangeRequest({ url: 'https://git.example.com/team/app/-/merge_requests/12' });
    expect(lastCall()).toEqual([
      'plugin:git-review|git_review_open_change_request',
      { url: 'https://git.example.com/team/app/-/merge_requests/12', changeRequest: null, root: null },
    ]);
    const ref = refFixture();
    await gitReviewForgeApi.gitReviewOpenChangeRequest({ ref }, '/code/app');
    expect(lastCall()[1]).toEqual({ url: null, changeRequest: ref, root: '/code/app' });
  });
});

describe('gitReviewForgePublishApi', () => {
  it('names its arguments as the commands receive them', async () => {
    await gitReviewForgePublishApi.gitReviewSetPublishMode(['c1', 'c2'], 'pending');
    expect(lastCall()).toEqual(['plugin:git-review|git_review_set_publish_mode', { commentIds: ['c1', 'c2'], mode: 'pending' }]);
    await gitReviewForgePublishApi.gitReviewCommentNow('c1');
    expect(lastCall()).toEqual(['plugin:git-review|git_review_comment_now', { commentId: 'c1', asFile: false }]);
    await gitReviewForgePublishApi.gitReviewCommentNow('c1', true);
    expect(lastCall()[1]).toEqual({ commentId: 'c1', asFile: true });
    await gitReviewForgePublishApi.gitReviewSubmitForgeReview('r1', 'Looks good', 'approve');
    expect(lastCall()).toEqual([
      'plugin:git-review|git_review_submit_forge_review',
      { reviewId: 'r1', body: 'Looks good', verdict: 'approve', fileCommentIds: [] },
    ]);
    await gitReviewForgePublishApi.gitReviewSubmitForgeReview('r1', '', 'comment', ['c4']);
    expect(lastCall()[1]).toEqual({ reviewId: 'r1', body: '', verdict: 'comment', fileCommentIds: ['c4'] });
    await gitReviewForgePublishApi.gitReviewSetForgeResolved('d1', true);
    expect(lastCall()).toEqual(['plugin:git-review|git_review_set_forge_resolved', { discussionId: 'd1', resolved: true }]);
    await gitReviewForgePublishApi.gitReviewPostTimelineComment('r1', 'Thanks');
    expect(lastCall()).toEqual(['plugin:git-review|git_review_post_timeline_comment', { reviewId: 'r1', body: 'Thanks' }]);
  });
});
