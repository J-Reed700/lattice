import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import { createTestApi } from '@/tests/apiClient';

import { failed, ok, presetFixture, ROOT, settingsFixture } from '../../__tests__/fixtures';
import { EMPTY_FILTER } from '../../model/filter';
import { useRepositoryFilter } from '../useRepositoryFilter';

const QUIET = presetFixture({ id: 'p1', name: 'Quiet' });

function render(api: Partial<ApiClient>, root: string | null | undefined) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  const backend = createTestApi(api);
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>
      <ApiProvider client={backend}>{children}</ApiProvider>
    </QueryClientProvider>
  );
  return renderHook(() => useRepositoryFilter(root), { wrapper });
}

describe('the filter a repository\'s reviews start with', () => {
  it('is the preset last applied there', async () => {
    const { result } = render(
      {
        gitReviewRepositorySettings: vi.fn().mockResolvedValue(ok(settingsFixture({ lastPresetId: 'p1' }))),
        gitReviewPresets: vi.fn().mockResolvedValue(ok([presetFixture({ id: 'p0', name: 'Other' }), QUIET])),
      },
      ROOT,
    );
    expect(result.current.starting).toBeUndefined();
    await waitFor(() => expect(result.current.starting).toEqual(QUIET.filter));
  });

  it('is no filter when none was applied, or the preset is gone', async () => {
    const none = render(
      {
        gitReviewRepositorySettings: vi.fn().mockResolvedValue(ok(settingsFixture())),
        gitReviewPresets: vi.fn().mockResolvedValue(ok([QUIET])),
      },
      ROOT,
    );
    await waitFor(() => expect(none.result.current.starting).toEqual(EMPTY_FILTER));

    const gone = render(
      {
        gitReviewRepositorySettings: vi.fn().mockResolvedValue(ok(settingsFixture({ lastPresetId: 'deleted' }))),
        gitReviewPresets: vi.fn().mockResolvedValue(ok([QUIET])),
      },
      ROOT,
    );
    await waitFor(() => expect(gone.result.current.starting).toEqual(EMPTY_FILTER));
  });

  it('is no filter, and not a wait, when the settings cannot be read', async () => {
    const { result } = render(
      {
        gitReviewRepositorySettings: vi.fn().mockResolvedValue(failed('The settings are unreadable.')),
        gitReviewPresets: vi.fn().mockResolvedValue(ok([QUIET])),
      },
      ROOT,
    );
    await waitFor(() => expect(result.current.starting).toEqual(EMPTY_FILTER));
  });

  it('is not known until the review that names the repository has been read', () => {
    const gitReviewRepositorySettings = vi.fn();
    const gitReviewPresets = vi.fn();
    const { result } = render({ gitReviewRepositorySettings, gitReviewPresets }, undefined);
    expect(result.current.starting).toBeUndefined();
    expect(gitReviewRepositorySettings).not.toHaveBeenCalled();
    expect(gitReviewPresets).not.toHaveBeenCalled();
  });

  it('is no filter for a review with no repository', () => {
    const { result } = render({}, null);
    expect(result.current.starting).toEqual(EMPTY_FILTER);
  });
});

describe('remembering the preset applied', () => {
  it('saves it with the settings as they were', async () => {
    const settings = settingsFixture({ defaultBase: 'develop', generatedGlobs: ['a'] });
    const gitReviewSetRepositorySettings = vi.fn().mockResolvedValue(ok({ ...settings, lastPresetId: 'p1' }));
    const { result } = render(
      {
        gitReviewRepositorySettings: vi.fn().mockResolvedValue(ok(settings)),
        gitReviewPresets: vi.fn().mockResolvedValue(ok([QUIET])),
        gitReviewSetRepositorySettings,
      },
      ROOT,
    );
    await waitFor(() => expect(result.current.starting).toEqual(EMPTY_FILTER));
    act(() => result.current.remember(QUIET));
    await waitFor(() => expect(gitReviewSetRepositorySettings).toHaveBeenCalledWith({ ...settings, lastPresetId: 'p1' }));
  });

  it('waits for the settings it would overwrite', async () => {
    const gitReviewSetRepositorySettings = vi.fn();
    const { result } = render(
      {
        gitReviewRepositorySettings: vi.fn().mockReturnValue(new Promise(() => undefined)),
        gitReviewPresets: vi.fn().mockResolvedValue(ok([QUIET])),
        gitReviewSetRepositorySettings,
      },
      ROOT,
    );
    act(() => result.current.remember(QUIET));
    expect(gitReviewSetRepositorySettings).not.toHaveBeenCalled();
  });
});
