import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { createTestApi } from '@/tests/apiClient';
import { deferred } from '@/tests/deferred';

import { fileFixture, listFixture, ok, reviewFixture, settingsFixture } from '../../__tests__/fixtures';
import { EMPTY_FILTER } from '../../model/filter';
import { discussionKeys, forgeKeys } from '../keys';
import {
  fileDiffQueryOptions,
  gitReviewKeys,
  prefetchFileDiff,
  useCreateReview,
  useDeletePreset,
  useDeleteReview,
  useFileDiff,
  usePrefetchFileDiff,
  useRefreshReview,
  useRememberPreset,
  useRenameReview,
  useReorderPresets,
  useReviewFiles,
  useSavePreset,
  useSetComparison,
  useSetRepositorySettings,
  useSetReviewState,
  useSetViewed,
  useStatsRefresh,
} from '../queries';

const OPTIONS: Wire.DiffOptionsDto = { whitespace: 'ignoreTrailing', eol: 'normalize' };
const SETTINGS = settingsFixture();
const review = reviewFixture;
const file = fileFixture;
const list = (...paths: string[]) => listFixture(paths);

let client: QueryClient;
let api: ApiClient;
const wrapper = ({ children }: { children: ReactNode }) => (
  <QueryClientProvider client={client}>
    <ApiProvider client={api}>{children}</ApiProvider>
  </QueryClientProvider>
);

const watchInvalidations = (queryClient: QueryClient) => vi.spyOn(queryClient, 'invalidateQueries');
let invalidated: ReturnType<typeof watchInvalidations>;
/** The keys `invalidateQueries` was asked about, in order. */
const invalidatedKeys = () => invalidated.mock.calls.map(([filters]) => filters?.queryKey);
const refetchTypes = () => invalidated.mock.calls.map(([filters]) => filters?.refetchType);

beforeEach(() => {
  client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  invalidated = watchInvalidations(client);
  api = createTestApi({});
});

/** Runs a mutation to its end. */
async function run<Variables>(result: { current: { mutateAsync: (variables: Variables) => Promise<unknown> } }, variables: Variables) {
  await act(async () => {
    await result.current.mutateAsync(variables);
  });
}

describe('the keys', () => {
  it('nest, so a write can name all the entries it makes stale', () => {
    const files = gitReviewKeys.files('r1', 's1', EMPTY_FILTER);
    expect(files.slice(0, gitReviewKeys.filesOfSnapshot('r1', 's1').length)).toEqual(gitReviewKeys.filesOfSnapshot('r1', 's1'));
    expect(gitReviewKeys.filesOfSnapshot('r1', 's1').slice(0, gitReviewKeys.filesOf('r1').length)).toEqual(gitReviewKeys.filesOf('r1'));
    expect(gitReviewKeys.filesOf('r1').slice(0, gitReviewKeys.filesAll.length)).toEqual(gitReviewKeys.filesAll);
    expect(gitReviewKeys.reviews('/code/lattice').slice(0, gitReviewKeys.reviewLists.length)).toEqual(gitReviewKeys.reviewLists);
    expect(gitReviewKeys.presets('/code/lattice').slice(0, gitReviewKeys.presetsAll.length)).toEqual(gitReviewKeys.presetsAll);
    expect(gitReviewKeys.repository('/code/lattice').slice(0, gitReviewKeys.repositories.length)).toEqual(gitReviewKeys.repositories);
    expect(gitReviewKeys.diff('r1', 's1', 'a.rs', OPTIONS, false).slice(0, gitReviewKeys.diffsOf('r1').length)).toEqual(gitReviewKeys.diffsOf('r1'));
  });

  it('tell filters apart, so editing a chip reads the list again', () => {
    expect(gitReviewKeys.files('r1', 's1', EMPTY_FILTER)).not.toEqual(gitReviewKeys.files('r1', 's1', { ...EMPTY_FILTER, hideViewed: true }));
  });
});

describe('the file list', () => {
  it('is read through the filter, and again through another', async () => {
    const gitReviewFiles = vi.fn().mockResolvedValue(ok(list('a.rs')));
    api = createTestApi({ gitReviewFiles });
    const { result, rerender } = renderHook(({ filter }) => useReviewFiles('r1', 's1', filter), { wrapper, initialProps: { filter: EMPTY_FILTER } });
    await waitFor(() => expect(result.current.data?.files).toHaveLength(1));
    expect(gitReviewFiles).toHaveBeenLastCalledWith('r1', 's1', EMPTY_FILTER);

    const narrowed = { ...EMPTY_FILTER, hideViewed: true };
    rerender({ filter: narrowed });
    await waitFor(() => expect(gitReviewFiles).toHaveBeenLastCalledWith('r1', 's1', narrowed));
    expect(gitReviewFiles).toHaveBeenCalledTimes(2);
  });

  it('keeps the old list on screen until the new one lands', async () => {
    const next = deferred<{ ok: true; data: Wire.FileChangeListDto }>();
    const gitReviewFiles = vi.fn().mockResolvedValueOnce(ok(list('a.rs', 'b.rs'))).mockReturnValueOnce(next.promise);
    api = createTestApi({ gitReviewFiles });
    const { result, rerender } = renderHook(({ filter }) => useReviewFiles('r1', 's1', filter), { wrapper, initialProps: { filter: EMPTY_FILTER } });
    await waitFor(() => expect(result.current.data?.files).toHaveLength(2));
    rerender({ filter: { ...EMPTY_FILTER, hideViewed: true } });
    expect(result.current.data?.files).toHaveLength(2);
    expect(result.current.isPlaceholderData).toBe(true);
    await act(async () => next.resolve(ok(list('a.rs'))));
    await waitFor(() => expect(result.current.data?.files).toHaveLength(1));
  });

  it('is not read before the round is known', () => {
    const gitReviewFiles = vi.fn();
    api = createTestApi({ gitReviewFiles });
    renderHook(() => useReviewFiles('r1', null, EMPTY_FILTER), { wrapper });
    expect(gitReviewFiles).not.toHaveBeenCalled();
  });
});

describe("a file's diff", () => {
  const diff = { path: 'a.rs', base: null, head: null, diff: { changes: [], added: 0, removed: 0, whitespaceOnly: false } } as Wire.FileDiffDto;

  it('is read once for a round, never stale, and again for the extended read', async () => {
    const gitReviewFileDiff = vi.fn().mockResolvedValue(ok(diff));
    api = createTestApi({ gitReviewFileDiff });
    const args = { reviewId: 'r1', snapshotId: 's1', path: 'a.rs', options: OPTIONS };
    const first = renderHook(() => useFileDiff(args), { wrapper });
    await waitFor(() => expect(first.result.current.data).toEqual(diff));
    expect(gitReviewFileDiff).toHaveBeenLastCalledWith('r1', 's1', 'a.rs', OPTIONS, false);
    expect(fileDiffQueryOptions(args, api).staleTime).toBe(Infinity);

    const again = renderHook(() => useFileDiff(args), { wrapper });
    expect(again.result.current.data).toEqual(diff);
    expect(gitReviewFileDiff).toHaveBeenCalledTimes(1);

    renderHook(() => useFileDiff({ ...args, extended: true }), { wrapper });
    await waitFor(() => expect(gitReviewFileDiff).toHaveBeenLastCalledWith('r1', 's1', 'a.rs', OPTIONS, true));
    expect(gitReviewFileDiff).toHaveBeenCalledTimes(2);
  });

  it('reads again for other whitespace options', async () => {
    const gitReviewFileDiff = vi.fn().mockResolvedValue(ok(diff));
    api = createTestApi({ gitReviewFileDiff });
    const args = { reviewId: 'r1', snapshotId: 's1', path: 'a.rs' };
    renderHook(() => useFileDiff({ ...args, options: OPTIONS }), { wrapper });
    renderHook(() => useFileDiff({ ...args, options: { whitespace: 'ignoreAll', eol: 'normalize' } }), { wrapper });
    await waitFor(() => expect(gitReviewFileDiff).toHaveBeenCalledTimes(2));
  });

  it('waits while it is not enabled', () => {
    const gitReviewFileDiff = vi.fn();
    api = createTestApi({ gitReviewFileDiff });
    renderHook(() => useFileDiff({ reviewId: 'r1', snapshotId: 's1', path: 'a.rs', options: OPTIONS, enabled: false }), { wrapper });
    expect(gitReviewFileDiff).not.toHaveBeenCalled();
  });

  it('is fetched ahead into the cache for the column that will show it', async () => {
    const gitReviewFileDiff = vi.fn().mockResolvedValue(ok(diff));
    api = createTestApi({ gitReviewFileDiff });
    await prefetchFileDiff(client, { reviewId: 'r1', snapshotId: 's1', path: 'a.rs', options: OPTIONS }, api);
    expect(client.getQueryData(gitReviewKeys.diff('r1', 's1', 'a.rs', OPTIONS, false))).toEqual(diff);
    const shown = renderHook(() => useFileDiff({ reviewId: 'r1', snapshotId: 's1', path: 'a.rs', options: OPTIONS }), { wrapper });
    expect(shown.result.current.data).toEqual(diff);
    expect(gitReviewFileDiff).toHaveBeenCalledTimes(1);
  });

  it('is fetched ahead through the page\'s own API when a view asks for it', async () => {
    const gitReviewFileDiff = vi.fn().mockResolvedValue(ok(diff));
    api = createTestApi({ gitReviewFileDiff });
    const { result } = renderHook(() => usePrefetchFileDiff(), { wrapper });
    await result.current({ reviewId: 'r1', snapshotId: 's1', path: 'a.rs', options: OPTIONS });
    expect(gitReviewFileDiff).toHaveBeenCalledWith('r1', 's1', 'a.rs', OPTIONS, false);
    expect(client.getQueryData(gitReviewKeys.diff('r1', 's1', 'a.rs', OPTIONS, false))).toEqual(diff);
  });
});

describe('what each write makes stale (design §12.7)', () => {
  /** What a deleted review had of its own: marked stale, and never read again. */
  const DELETED_OWN = [
    gitReviewKeys.review('r1'),
    gitReviewKeys.filesOf('r1'),
    gitReviewKeys.diffsOf('r1'),
    discussionKeys.of('r1'),
    forgeKeys.changeRequest('r1'),
    forgeKeys.timeline('r1'),
  ];

  it('creating a review: the review lists and its own detail', async () => {
    const gitReviewCreate = vi.fn().mockResolvedValue(ok(review()));
    api = createTestApi({ gitReviewCreate });
    const { result } = renderHook(() => useCreateReview(), { wrapper });
    await run(result, { root: '/code/lattice', comparison: { mode: 'uncommitted', untracked: true } });
    expect(gitReviewCreate).toHaveBeenCalledWith('/code/lattice', { mode: 'uncommitted', untracked: true }, undefined);
    expect(invalidatedKeys()).toEqual([gitReviewKeys.reviewLists, gitReviewKeys.review('r1')]);
  });

  it('renaming a review: the review lists and its detail', async () => {
    const gitReviewRename = vi.fn().mockResolvedValue(ok(null));
    api = createTestApi({ gitReviewRename });
    const { result } = renderHook(() => useRenameReview(), { wrapper });
    await run(result, { reviewId: 'r1', title: 'Agent run' });
    expect(gitReviewRename).toHaveBeenCalledWith('r1', 'Agent run');
    expect(invalidatedKeys()).toEqual([gitReviewKeys.reviewLists, gitReviewKeys.review('r1')]);
  });

  it('marking a review done: the review lists and its detail', async () => {
    const gitReviewSetState = vi.fn().mockResolvedValue(ok(null));
    api = createTestApi({ gitReviewSetState });
    const { result } = renderHook(() => useSetReviewState(), { wrapper });
    await run(result, { reviewId: 'r1', state: 'done' });
    expect(gitReviewSetState).toHaveBeenCalledWith('r1', 'done');
    expect(invalidatedKeys()).toEqual([gitReviewKeys.reviewLists, gitReviewKeys.review('r1')]);
  });

  it('deleting a review: the lists, and everything of its own without reading it again', async () => {
    const gitReviewDelete = vi.fn().mockResolvedValue(ok(null));
    api = createTestApi({ gitReviewDelete });
    const { result } = renderHook(() => useDeleteReview(), { wrapper });
    await run(result, { reviewId: 'r1', withConversations: false });
    expect(gitReviewDelete).toHaveBeenCalledWith('r1', false);
    expect(invalidatedKeys()).toEqual([gitReviewKeys.reviewLists, ...DELETED_OWN]);
    expect(refetchTypes()).toEqual(['active', ...DELETED_OWN.map(() => 'none')]);
  });

  it('deleting a review drops the files and diffs nothing is showing, and leaves another review\'s', async () => {
    client.setQueryData(gitReviewKeys.files('r1', 's1', EMPTY_FILTER), list('a.rs'));
    client.setQueryData(gitReviewKeys.diff('r1', 's1', 'a.rs', OPTIONS, false), { path: 'a.rs' });
    client.setQueryData(gitReviewKeys.files('r2', 's1', EMPTY_FILTER), list('a.rs'));
    api = createTestApi({ gitReviewDelete: vi.fn().mockResolvedValue(ok(null)) });
    const { result } = renderHook(() => useDeleteReview(), { wrapper });
    await run(result, { reviewId: 'r1', withConversations: false });
    expect(client.getQueryData(gitReviewKeys.files('r1', 's1', EMPTY_FILTER))).toBeUndefined();
    expect(client.getQueryData(gitReviewKeys.diff('r1', 's1', 'a.rs', OPTIONS, false))).toBeUndefined();
    expect(client.getQueryData(gitReviewKeys.files('r2', 's1', EMPTY_FILTER))).toBeDefined();
  });

  it('deleting a review with its conversations: the conversation lists and the tangents on code too', async () => {
    api = createTestApi({ gitReviewDelete: vi.fn().mockResolvedValue(ok(null)) });
    const { result } = renderHook(() => useDeleteReview(), { wrapper });
    await run(result, { reviewId: 'r1', withConversations: true });
    expect(invalidatedKeys()).toEqual([
      gitReviewKeys.reviewLists,
      conversationKeys.lists,
      conversationKeys.codeTangents,
      ...DELETED_OWN,
    ]);
    expect(refetchTypes()).toEqual(['active', 'active', 'active', ...DELETED_OWN.map(() => 'none')]);
  });

  it('refreshing: the review detail, its files and the review lists, the new round shown at once', async () => {
    const refreshed = review({ latestSequence: 2, snapshot: { ...review().snapshot, id: 's2', sequence: 2 } });
    const gitReviewRefresh = vi.fn().mockResolvedValue(ok({ review: refreshed, moved: 0, outdated: 0, fileGone: 0 }));
    api = createTestApi({ gitReviewRefresh });
    const { result } = renderHook(() => useRefreshReview(), { wrapper });
    await run(result, { reviewId: 'r1' });
    expect(gitReviewRefresh).toHaveBeenCalledWith('r1');
    expect(invalidatedKeys()).toEqual([gitReviewKeys.review('r1'), gitReviewKeys.filesOf('r1'), gitReviewKeys.reviewLists]);
    expect(client.getQueryData(gitReviewKeys.review('r1'))).toEqual(refreshed);
  });

  it('comparing something else: the same keys as a refresh', async () => {
    const gitReviewSetComparison = vi.fn().mockResolvedValue(ok({ review: review(), moved: 0, outdated: 0, fileGone: 0 }));
    api = createTestApi({ gitReviewSetComparison });
    const { result } = renderHook(() => useSetComparison(), { wrapper });
    await run(result, { reviewId: 'r1', comparison: { mode: 'staged' } });
    expect(gitReviewSetComparison).toHaveBeenCalledWith('r1', { mode: 'staged' });
    expect(invalidatedKeys()).toEqual([gitReviewKeys.review('r1'), gitReviewKeys.filesOf('r1'), gitReviewKeys.reviewLists]);
  });

  it('marking a file viewed: the files of every round of the review', async () => {
    const gitReviewSetViewed = vi.fn().mockResolvedValue(ok(null));
    api = createTestApi({ gitReviewSetViewed });
    const { result } = renderHook(() => useSetViewed(), { wrapper });
    await run(result, { reviewId: 'r1', snapshotId: 's1', path: 'a.rs', viewed: true });
    expect(gitReviewSetViewed).toHaveBeenCalledWith('r1', 'a.rs', true);
    expect(invalidatedKeys()).toEqual([gitReviewKeys.filesOf('r1')]);
  });

  it('saving a preset: the preset lists of every repository', async () => {
    const preset: Wire.PresetDto = { id: 'p1', root: null, name: 'Quiet', filter: EMPTY_FILTER, position: 0 };
    const gitReviewSavePreset = vi.fn().mockResolvedValue(ok(preset));
    api = createTestApi({ gitReviewSavePreset });
    const { result } = renderHook(() => useSavePreset(), { wrapper });
    await run(result, { id: null, root: null, name: 'Quiet', filter: EMPTY_FILTER });
    expect(gitReviewSavePreset).toHaveBeenCalledWith({ id: null, root: null, name: 'Quiet', filter: EMPTY_FILTER });
    expect(invalidatedKeys()).toEqual([gitReviewKeys.presetsAll]);
  });

  it('deleting a preset: the preset lists, and the settings that may have remembered it', async () => {
    const gitReviewDeletePreset = vi.fn().mockResolvedValue(ok(null));
    api = createTestApi({ gitReviewDeletePreset });
    const { result } = renderHook(() => useDeletePreset(), { wrapper });
    await run(result, { id: 'p1' });
    expect(gitReviewDeletePreset).toHaveBeenCalledWith('p1');
    expect(invalidatedKeys()).toEqual([gitReviewKeys.presetsAll, gitReviewKeys.repositorySettingsAll]);
  });

  it('reordering presets: the preset lists, the new order shown at once', async () => {
    const presets: Wire.PresetDto[] = [
      { id: 'p1', root: null, name: 'One', filter: EMPTY_FILTER, position: 0 },
      { id: 'p2', root: null, name: 'Two', filter: EMPTY_FILTER, position: 1 },
    ];
    client.setQueryData(gitReviewKeys.presets('/code/lattice'), presets);
    const reordering = deferred<{ ok: true; data: null }>();
    const gitReviewReorderPresets = vi.fn().mockReturnValue(reordering.promise);
    api = createTestApi({ gitReviewReorderPresets });
    const { result } = renderHook(() => useReorderPresets(), { wrapper });
    let done!: Promise<unknown>;
    act(() => {
      done = result.current.mutateAsync({ root: '/code/lattice', ids: ['p2', 'p1'] });
    });
    await waitFor(() => expect(client.getQueryData<Wire.PresetDto[]>(gitReviewKeys.presets('/code/lattice'))?.map((preset) => preset.id)).toEqual(['p2', 'p1']));
    expect(gitReviewReorderPresets).toHaveBeenCalledWith('/code/lattice', ['p2', 'p1']);
    await act(async () => {
      reordering.resolve(ok(null));
      await done;
    });
    expect(invalidatedKeys()).toEqual([gitReviewKeys.presetsAll]);
  });

  it('reordering presets that the backend refuses puts the old order back', async () => {
    const presets: Wire.PresetDto[] = [
      { id: 'p1', root: null, name: 'One', filter: EMPTY_FILTER, position: 0 },
      { id: 'p2', root: null, name: 'Two', filter: EMPTY_FILTER, position: 1 },
    ];
    client.setQueryData(gitReviewKeys.presets('/code/lattice'), presets);
    api = createTestApi({ gitReviewReorderPresets: vi.fn().mockResolvedValue({ ok: false, error: 'The new order must list every preset once.' }) });
    const { result } = renderHook(() => useReorderPresets(), { wrapper });
    await act(async () => {
      await expect(result.current.mutateAsync({ root: '/code/lattice', ids: ['p2', 'p1'] })).rejects.toThrow('The new order must list every preset once.');
    });
    expect(client.getQueryData<Wire.PresetDto[]>(gitReviewKeys.presets('/code/lattice'))?.map((preset) => preset.id)).toEqual(['p1', 'p2']);
  });

  it("saving a repository's settings: the settings, the repository reads and every file list", async () => {
    const gitReviewSetRepositorySettings = vi.fn().mockResolvedValue(ok(SETTINGS));
    api = createTestApi({ gitReviewSetRepositorySettings });
    const { result } = renderHook(() => useSetRepositorySettings(), { wrapper });
    await run(result, SETTINGS);
    expect(invalidatedKeys()).toEqual([gitReviewKeys.repositorySettings('/code/lattice'), gitReviewKeys.repositories, gitReviewKeys.filesAll]);
  });

  it('remembering the last preset: the settings only, with the rest of them kept', async () => {
    const withBase = { ...SETTINGS, defaultBase: 'develop' };
    const gitReviewSetRepositorySettings = vi.fn().mockResolvedValue(ok({ ...withBase, lastPresetId: 'p1' }));
    api = createTestApi({ gitReviewSetRepositorySettings });
    const { result } = renderHook(() => useRememberPreset(), { wrapper });
    await run(result, { settings: withBase, presetId: 'p1' });
    expect(gitReviewSetRepositorySettings).toHaveBeenCalledWith({ ...withBase, lastPresetId: 'p1' });
    expect(invalidatedKeys()).toEqual([gitReviewKeys.repositorySettings('/code/lattice')]);
  });

  it('a write that fails marks nothing stale and says why', async () => {
    api = createTestApi({ gitReviewRename: vi.fn().mockResolvedValue({ ok: false, error: 'That name is taken.' }) });
    const { result } = renderHook(() => useRenameReview(), { wrapper });
    await act(async () => {
      await expect(result.current.mutateAsync({ reviewId: 'r1', title: 'x' })).rejects.toThrow('That name is taken.');
    });
    expect(invalidatedKeys()).toEqual([]);
  });
});

describe('marking viewed shows at once', () => {
  const key = gitReviewKeys.files('r1', 's1', EMPTY_FILTER);
  const viewedOf = (path: string) => client.getQueryData<Wire.FileChangeListDto>(key)?.files.find((candidate) => candidate.path === path)?.viewed;

  it('ticks the file in every cached list of the round, before the backend has answered', async () => {
    client.setQueryData(key, list('a.rs', 'b.rs'));
    const answer = deferred<{ ok: true; data: null }>();
    api = createTestApi({ gitReviewSetViewed: vi.fn().mockReturnValue(answer.promise) });
    const { result } = renderHook(() => useSetViewed(), { wrapper });
    let done!: Promise<unknown>;
    act(() => {
      done = result.current.mutateAsync({ reviewId: 'r1', snapshotId: 's1', path: 'a.rs', viewed: true });
    });
    await waitFor(() => expect(viewedOf('a.rs')).toBe('yes'));
    expect(viewedOf('b.rs')).toBe('no');
    await act(async () => {
      answer.resolve(ok(null));
      await done;
    });
  });

  it('clears a tick the same way', async () => {
    client.setQueryData(key, { ...list('a.rs'), files: [file('a.rs', { viewed: 'yes' })] });
    const answer = deferred<{ ok: true; data: null }>();
    api = createTestApi({ gitReviewSetViewed: vi.fn().mockReturnValue(answer.promise) });
    const { result } = renderHook(() => useSetViewed(), { wrapper });
    let done!: Promise<unknown>;
    act(() => {
      done = result.current.mutateAsync({ reviewId: 'r1', snapshotId: 's1', path: 'a.rs', viewed: false });
    });
    await waitFor(() => expect(viewedOf('a.rs')).toBe('no'));
    await act(async () => {
      answer.resolve(ok(null));
      await done;
    });
  });

  it('puts the tick back when the backend refuses', async () => {
    client.setQueryData(key, list('a.rs'));
    api = createTestApi({ gitReviewSetViewed: vi.fn().mockResolvedValue({ ok: false, error: 'The review is gone.' }) });
    const { result } = renderHook(() => useSetViewed(), { wrapper });
    await act(async () => {
      await expect(result.current.mutateAsync({ reviewId: 'r1', snapshotId: 's1', path: 'a.rs', viewed: true })).rejects.toThrow('The review is gone.');
    });
    expect(viewedOf('a.rs')).toBe('no');
  });

  it('reads the lists again only once the last of several marks has been written', async () => {
    client.setQueryData(key, list('a.rs', 'b.rs'));
    const first = deferred<{ ok: true; data: null }>();
    const second = deferred<{ ok: true; data: null }>();
    const gitReviewSetViewed = vi.fn().mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    api = createTestApi({ gitReviewSetViewed });
    const { result } = renderHook(() => useSetViewed(), { wrapper });
    let done!: Promise<unknown>[];
    act(() => {
      done = [
        result.current.mutateAsync({ reviewId: 'r1', snapshotId: 's1', path: 'a.rs', viewed: true }),
        result.current.mutateAsync({ reviewId: 'r1', snapshotId: 's1', path: 'b.rs', viewed: true }),
      ];
    });
    await waitFor(() => expect(viewedOf('b.rs')).toBe('yes'));
    await act(async () => {
      first.resolve(ok(null));
      await done[0];
    });
    // The second mark has not been written: reading now would answer without it and undo its tick.
    expect(invalidatedKeys()).toEqual([]);
    expect(viewedOf('b.rs')).toBe('yes');
    await act(async () => {
      second.resolve(ok(null));
      await done[1];
    });
    expect(invalidatedKeys()).toEqual([gitReviewKeys.filesOf('r1')]);
  });

  it('leaves the lists of other rounds alone', async () => {
    const other = gitReviewKeys.files('r1', 's2', EMPTY_FILTER);
    client.setQueryData(other, list('a.rs'));
    api = createTestApi({ gitReviewSetViewed: vi.fn().mockResolvedValue(ok(null)) });
    const { result } = renderHook(() => useSetViewed(), { wrapper });
    await run(result, { reviewId: 'r1', snapshotId: 's1', path: 'a.rs', viewed: true });
    expect(client.getQueryData<Wire.FileChangeListDto>(other)?.files[0].viewed).toBe('no');
  });
});

describe('the totals the diffs teach', () => {
  const IGNORING_ALL: Wire.DiffOptionsDto = { whitespace: 'ignoreAll', eol: 'normalize' };
  const landed = (snapshotId: string, options: Wire.DiffOptionsDto) =>
    act(() => {
      client.setQueryData(gitReviewKeys.diff('r1', snapshotId, 'a.rs', options, false), {});
    });

  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it('are read again once diffs of the round stop arriving, whichever options they were read with', () => {
    renderHook(() => useStatsRefresh('r1', 's1', false), { wrapper });
    landed('s1', IGNORING_ALL);
    expect(invalidatedKeys()).toEqual([]);
    act(() => vi.advanceTimersByTime(1000));
    expect(invalidatedKeys()).toEqual([gitReviewKeys.review('r1'), gitReviewKeys.filesOfSnapshot('r1', 's1')]);
  });

  it('are not read again for a diff of another round', () => {
    renderHook(() => useStatsRefresh('r1', 's1', false), { wrapper });
    landed('s2', OPTIONS);
    act(() => vi.advanceTimersByTime(5000));
    expect(invalidatedKeys()).toEqual([]);
  });

  it('are not read again once they are complete', () => {
    renderHook(() => useStatsRefresh('r1', 's1', true), { wrapper });
    landed('s1', OPTIONS);
    act(() => vi.advanceTimersByTime(5000));
    expect(invalidatedKeys()).toEqual([]);
  });
});
