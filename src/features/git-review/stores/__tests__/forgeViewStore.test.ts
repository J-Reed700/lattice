import { beforeEach, describe, expect, it } from 'vitest';

import { useForgePublishStore } from '../forgePublishStore';
import { FORGE_VIEW_STORAGE_KEY, useForgeViewStore } from '../forgeViewStore';

beforeEach(() => {
  localStorage.clear();
  useForgeViewStore.setState(useForgeViewStore.getInitialState(), true);
  useForgePublishStore.setState({ submitOpen: false });
});

describe('the Overview’s place', () => {
  it('starts pinned, and is folded, hidden and shown again by its owner', () => {
    expect(useForgeViewStore.getState().overview).toBe('pinned');
    useForgeViewStore.getState().setOverview('collapsed');
    expect(useForgeViewStore.getState().overview).toBe('collapsed');
    useForgeViewStore.getState().setOverview('hidden');
    expect(useForgeViewStore.getState().overview).toBe('hidden');
    useForgeViewStore.getState().setOverview('pinned');
    expect(useForgeViewStore.getState().overview).toBe('pinned');
  });

  it('survives a restart, under the review.forge key', () => {
    useForgeViewStore.getState().setOverview('hidden');
    expect(FORGE_VIEW_STORAGE_KEY).toBe('review.forge');
    expect(JSON.parse(localStorage.getItem(FORGE_VIEW_STORAGE_KEY) ?? '{}').state).toEqual({ overview: 'hidden' });
  });

  it('is read from storage as untrusted: a state this build does not know is the default', async () => {
    for (const stored of [{ overview: 'sideways' }, { overview: 3 }, null, 'text']) {
      localStorage.setItem(FORGE_VIEW_STORAGE_KEY, JSON.stringify({ state: stored, version: 1 }));
      await useForgeViewStore.persist.rehydrate();
      expect(useForgeViewStore.getState().overview).toBe('pinned');
    }
    localStorage.setItem(FORGE_VIEW_STORAGE_KEY, JSON.stringify({ state: { overview: 'collapsed' }, version: 1 }));
    await useForgeViewStore.persist.rehydrate();
    expect(useForgeViewStore.getState().overview).toBe('collapsed');
  });
});

describe('the Submit review dialog’s ask', () => {
  it('is closed at launch and opens and closes on request', () => {
    expect(useForgePublishStore.getState().submitOpen).toBe(false);
    useForgePublishStore.getState().setSubmitOpen(true);
    expect(useForgePublishStore.getState().submitOpen).toBe(true);
    useForgePublishStore.getState().setSubmitOpen(false);
    expect(useForgePublishStore.getState().submitOpen).toBe(false);
  });

  it('is never written to storage', () => {
    useForgePublishStore.getState().setSubmitOpen(true);
    expect(Object.keys(localStorage)).not.toContain('review.forge-publish');
    expect(JSON.stringify({ ...localStorage })).not.toContain('submitOpen');
  });
});
