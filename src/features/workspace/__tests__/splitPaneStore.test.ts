import { beforeEach, describe, expect, it, vi } from 'vitest';

import {
  buildWorkspaceWindowLabel,
  clampSplitRatio,
  DEFAULT_SPLIT_RATIO,
  defaultSecondarySurface,
  MAX_SPLIT_RATIO,
  MIN_SPLIT_RATIO,
  resolveSurfaceFromPathname,
  sanitizeWorkspaceRoute,
  WORKSPACE_SURFACES,
} from '../model/surfaces';
import { SPLIT_RATIO_STORAGE_KEY, useSplitPaneStore } from '../stores/splitPaneStore';

describe('workspace surface model', () => {
  it('supports all 10 workspace surfaces', () => {
    const ids = WORKSPACE_SURFACES.map((surface) => surface.id);
    expect(ids).toEqual(
      expect.arrayContaining([
        'chat',
        'journals',
        'references',
        'explorer',
        'review',
        'search',
        'studio',
        'compare',
        'files',
        'home',
      ]),
    );
    expect(ids).toHaveLength(10);
  });

  it('resolves pathnames including /daily and query strings, and returns null for non-splittable routes', () => {
    expect(resolveSurfaceFromPathname('/')).toBe('journals');
    expect(resolveSurfaceFromPathname('/daily')).toBe('journals');
    expect(resolveSurfaceFromPathname('/review?review=r1')).toBe('review');
    expect(resolveSurfaceFromPathname('/files')).toBe('files');
    expect(resolveSurfaceFromPathname('/settings')).toBeNull();
    expect(resolveSurfaceFromPathname('/ingest')).toBeNull();
  });

  it('picks a complementary default secondary surface', () => {
    expect(defaultSecondarySurface('/journals')).toBe('chat');
    expect(defaultSecondarySurface('/explorer')).toBe('chat');
    expect(defaultSecondarySurface('/chat')).toBe('journals');
    expect(defaultSecondarySurface('/chat?id=123')).toBe('journals');
  });

  it('clamps split ratios sensibly and rejects non-finite inputs', () => {
    expect(clampSplitRatio(0.1)).toBe(MIN_SPLIT_RATIO);
    expect(clampSplitRatio(0.95)).toBe(MAX_SPLIT_RATIO);
    expect(clampSplitRatio(0.6)).toBe(0.6);
    expect(clampSplitRatio(Number.NaN)).toBe(DEFAULT_SPLIT_RATIO);
    expect(clampSplitRatio(Number.POSITIVE_INFINITY)).toBe(DEFAULT_SPLIT_RATIO);
  });

  it('sanitizes workspace routes and blocks external or malformed paths', () => {
    expect(sanitizeWorkspaceRoute('/review?id=42')).toBe('/review?id=42');
    expect(sanitizeWorkspaceRoute('  /explorer  ')).toBe('/explorer');
    expect(sanitizeWorkspaceRoute('//evil.example/phish')).toBe('/journals');
    expect(sanitizeWorkspaceRoute('/\\evil.example/steal')).toBe('/journals');
    expect(sanitizeWorkspaceRoute('https://evil.example')).toBe('/journals');
    expect(sanitizeWorkspaceRoute('javascript:alert(1)')).toBe('/journals');
    expect(sanitizeWorkspaceRoute('/chat\nLocation: evil')).toBe('/journals');
  });

  it('builds safe workspace-* Tauri window labels', () => {
    expect(buildWorkspaceWindowLabel('review', 'abc123')).toBe('workspace-review-abc123');
    expect(buildWorkspaceWindowLabel('Chat / Main', 'T!@#99')).toBe('workspace-chat-main-t99');
    expect(buildWorkspaceWindowLabel('...', '---')).toBe('workspace-view-1');
  });
});

describe('useSplitPaneStore', () => {
  beforeEach(() => {
    localStorage.clear();
    useSplitPaneStore.setState({
      secondarySurface: null,
      splitRatio: DEFAULT_SPLIT_RATIO,
    });
  });

  it('opens, switches, toggles, and closes the secondary pane', () => {
    const store = useSplitPaneStore.getState();
    expect(store.secondarySurface).toBeNull();

    store.openSplit('explorer');
    expect(useSplitPaneStore.getState().secondarySurface).toBe('explorer');

    store.setSecondarySurface('review');
    expect(useSplitPaneStore.getState().secondarySurface).toBe('review');

    store.closeSplit();
    expect(useSplitPaneStore.getState().secondarySurface).toBeNull();

    store.toggleSplit('/journals');
    expect(useSplitPaneStore.getState().secondarySurface).toBe('chat');

    store.toggleSplit('/journals');
    expect(useSplitPaneStore.getState().secondarySurface).toBeNull();

    store.toggleSplit('/chat');
    expect(useSplitPaneStore.getState().secondarySurface).toBe('journals');
  });

  it('clamps, persists, and resets split ratio', () => {
    const store = useSplitPaneStore.getState();

    store.setSplitRatio(0.62);
    expect(useSplitPaneStore.getState().splitRatio).toBe(0.62);
    expect(localStorage.getItem(SPLIT_RATIO_STORAGE_KEY)).toBe('0.62');

    store.setSplitRatio(0.05);
    expect(useSplitPaneStore.getState().splitRatio).toBe(MIN_SPLIT_RATIO);
    expect(localStorage.getItem(SPLIT_RATIO_STORAGE_KEY)).toBe(String(MIN_SPLIT_RATIO));

    store.setSplitRatio(0.95);
    expect(useSplitPaneStore.getState().splitRatio).toBe(MAX_SPLIT_RATIO);

    store.resetSplitRatio();
    expect(useSplitPaneStore.getState().splitRatio).toBe(DEFAULT_SPLIT_RATIO);
    expect(localStorage.getItem(SPLIT_RATIO_STORAGE_KEY)).toBe(String(DEFAULT_SPLIT_RATIO));
  });

  it('hydrates and clamps persisted ratio on module load', async () => {
    localStorage.setItem(SPLIT_RATIO_STORAGE_KEY, '0.68');
    vi.resetModules();
    const fresh = await import('../stores/splitPaneStore');
    expect(fresh.useSplitPaneStore.getState().splitRatio).toBe(0.68);
  });
});
