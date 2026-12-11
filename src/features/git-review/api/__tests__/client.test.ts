import { beforeEach, describe, expect, it } from 'vitest';

import { COMMAND_PLUGINS } from '@/shared/ipc/routes.generated';
import { mockIPC } from '@/tests/setup';

import { gitReviewApi } from '../client';

const lastCall = () => mockIPC.mock.calls.at(-1) as [string, Record<string, unknown>];

beforeEach(() => {
  mockIPC.mockReset();
  mockIPC.mockResolvedValue(null);
});

describe('gitReviewApi', () => {
  it('sends every method to a registered command through the plugin that owns it', async () => {
    for (const [name, call] of Object.entries(gitReviewApi) as [string, (...args: unknown[]) => Promise<unknown>][]) {
      mockIPC.mockClear();
      await call('arg-1', 'arg-2', 'arg-3');
      const [route] = lastCall();
      const [, plugin, command] = /^plugin:([^|]+)\|(.+)$/.exec(route) ?? [];
      expect(command, `${name} → ${route}`).toMatch(/^git_review_/);
      expect(COMMAND_PLUGINS[command as keyof typeof COMMAND_PLUGINS], `${name} → ${route}`).toBe(plugin);
    }
  });

  it('names its arguments as the commands receive them', async () => {
    await gitReviewApi.gitReviewOpenRepository('/code/lattice');
    expect(lastCall()).toEqual(['plugin:git-review|git_review_open_repository', { path: '/code/lattice' }]);

    await gitReviewApi.gitReviewGet('r1');
    expect(lastCall()[1]).toEqual({ reviewId: 'r1' });

    await gitReviewApi.gitReviewSetState('r1', 'done');
    expect(lastCall()[1]).toEqual({ reviewId: 'r1', state: 'done' });

    await gitReviewApi.gitReviewDelete('r1', true);
    expect(lastCall()[1]).toEqual({ reviewId: 'r1', withConversations: true });

    await gitReviewApi.gitReviewSetViewed('r1', 'src/a.rs', true);
    expect(lastCall()[1]).toEqual({ reviewId: 'r1', path: 'src/a.rs', viewed: true });
  });

  it('leaves what a call does not give as null, for the commands that take it', async () => {
    await gitReviewApi.gitReviewListRefs('/code/lattice');
    expect(lastCall()[1]).toEqual({ root: '/code/lattice', query: null, limit: null });
    await gitReviewApi.gitReviewListRefs('/code/lattice', 'feat', 50);
    expect(lastCall()[1]).toEqual({ root: '/code/lattice', query: 'feat', limit: 50 });

    await gitReviewApi.gitReviewListCommits('/code/lattice', 'main');
    expect(lastCall()[1]).toEqual({ root: '/code/lattice', head: 'main', exclude: null, path: null, limit: null });
    await gitReviewApi.gitReviewListCommits('/code/lattice', 'feat', { exclude: 'main', path: 'src', limit: 20 });
    expect(lastCall()[1]).toEqual({ root: '/code/lattice', head: 'feat', exclude: 'main', path: 'src', limit: 20 });

    await gitReviewApi.gitReviewList();
    expect(lastCall()[1]).toEqual({ root: null });
    await gitReviewApi.gitReviewCreate('/code/lattice', { mode: 'staged' });
    expect(lastCall()[1]).toEqual({ root: '/code/lattice', comparison: { mode: 'staged' }, title: null });
  });

  it('asks for a file diff by round, path, options and whether to read past the limit', async () => {
    const options = { whitespace: 'ignoreTrailing', eol: 'normalize' } as const;
    await gitReviewApi.gitReviewFileDiff('r1', 's1', 'src/a.rs', options, false);
    expect(lastCall()).toEqual([
      'plugin:git-review|git_review_file_diff',
      { reviewId: 'r1', snapshotId: 's1', path: 'src/a.rs', options, extended: false },
    ]);
  });

  it('reads the files through a filter, and the presets of a repository', async () => {
    const filter = { statuses: null, include: [], exclude: [], pathText: null, languages: null, hideGenerated: true, hideWhitespaceOnly: false, hideViewed: false, withDiscussionsOnly: false, withUnresolvedOnly: false };
    await gitReviewApi.gitReviewFiles('r1', 's1', filter);
    expect(lastCall()[1]).toEqual({ reviewId: 'r1', snapshotId: 's1', filter });
    await gitReviewApi.gitReviewPresets('/code/lattice');
    expect(lastCall()[1]).toEqual({ root: '/code/lattice' });
    await gitReviewApi.gitReviewPresets(null);
    expect(lastCall()[1]).toEqual({ root: null });
  });

  it('saves a preset flat, reorders by the repository and ids, and saves settings whole', async () => {
    const filter = { statuses: null, include: [], exclude: [], pathText: null, languages: null, hideGenerated: true, hideWhitespaceOnly: false, hideViewed: false, withDiscussionsOnly: false, withUnresolvedOnly: false };
    await gitReviewApi.gitReviewSavePreset({ id: null, root: '/code/lattice', name: 'Quiet', filter });
    expect(lastCall()[1]).toEqual({ id: null, root: '/code/lattice', name: 'Quiet', filter });
    await gitReviewApi.gitReviewDeletePreset('p1');
    expect(lastCall()[1]).toEqual({ id: 'p1' });
    await gitReviewApi.gitReviewReorderPresets('/code/lattice', ['p2', 'p1']);
    expect(lastCall()[1]).toEqual({ root: '/code/lattice', ids: ['p2', 'p1'] });
    const settings = { root: '/code/lattice', defaultBase: 'develop', generatedGlobs: ['a'], lastPresetId: 'p1' };
    await gitReviewApi.gitReviewSetRepositorySettings(settings);
    expect(lastCall()[1]).toEqual({ settings });
  });

  it('returns a failed command as an error result', async () => {
    mockIPC.mockRejectedValueOnce(new Error("This folder isn't inside a git repository."));
    await expect(gitReviewApi.gitReviewOpenRepository('/tmp')).resolves.toMatchObject({
      ok: false,
      error: "This folder isn't inside a git repository.",
    });
  });
});
