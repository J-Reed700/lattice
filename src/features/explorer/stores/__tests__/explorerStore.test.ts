import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { folderFocusFor, openInFolder, revealInFolder } from '@/features/chat/model/folderThreadHost';

import { currentExplorerFocus, useExplorerStore as store } from '../explorerStore';

beforeEach(() => {
  localStorage.clear();
  store.setState({ root: null, expanded: new Set(), openPath: null, back: [], forward: [], selection: null, highlight: null, aliases: {}, wrap: true });
});
afterEach(() => { vi.restoreAllMocks(); localStorage.clear(); });

const root = { root: '/work/café', name: 'café' };
const range = { startLine: 3, endLine: 7 };

describe('Explorer session invariants', () => {
  it('limits history to the most recent 50 files', () => {
    for (let i = 0; i < 120; i++) store.getState().openFile(`src/${i}.ts`);
    expect(store.getState().back).toEqual(Array.from({ length: 50 }, (_, i) => `src/${i + 69}.ts`));
    for (let i = 0; i < 60; i++) store.getState().goBack();
    expect(store.getState().openPath).toBe('src/69.ts');
    expect(store.getState().back).toEqual([]);
    for (let i = 0; i < 60; i++) store.getState().goForward();
    expect(store.getState().openPath).toBe('src/119.ts');
    expect(store.getState().forward).toEqual([]);
  });

  it('matches a bounded navigation model over 1,000 repeatable mixed actions', () => {
    // Fixed seed makes a failing sequence reproducible on every platform.
    let seed = 0x71a77ce;
    const random = () => { seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0; return seed; };
    const model: { path: string | null; back: string[]; forward: string[] } = { path: null, back: [], forward: [] };
    for (let step = 0; step < 1000; step++) {
      const action = random() % 4;
      if (action < 2) {
        const path = `src/${random() % 17}.ts`;
        if (model.path !== path) {
          if (model.path) model.back = [...model.back, model.path].slice(-50);
          model.path = path; model.forward = [];
        }
        store.getState().openFile(path);
      } else if (action === 2) {
        const next = model.back.pop();
        if (next) { if (model.path) model.forward.push(model.path); model.path = next; }
        store.getState().goBack();
      } else {
        const next = model.forward.pop();
        if (next) { if (model.path) model.back.push(model.path); model.path = next; }
        store.getState().goForward();
      }
      expect({ path: store.getState().openPath, back: store.getState().back, forward: store.getState().forward }, `navigation step ${step}`).toEqual(model);
    }
  });

  it('repeated citations re-highlight without adding history or losing a selection', () => {
    store.getState().reveal('src/deep/file.ts', range);
    const firstNonce = store.getState().highlight!.nonce;
    store.getState().setSelection(range);
    store.getState().reveal('src/deep/file.ts', range);
    expect(store.getState().highlight!.nonce).toBeGreaterThan(firstNonce);
    expect(store.getState().back).toEqual([]);
    expect(currentExplorerFocus()).toEqual({ openPath: 'src/deep/file.ts', selection: range });
    expect([...store.getState().expanded]).toEqual(['src', 'src/deep']);
  });

  it('shows a linked file with its folders expanded, once in the history, without touching other folders', () => {
    store.getState().setExpanded('docs', true);
    store.getState().openFile('README.md');
    store.getState().setSelection(range);
    store.getState().showFile('src/deep/file.ts');
    expect(store.getState().openPath).toBe('src/deep/file.ts');
    expect([...store.getState().expanded].sort()).toEqual(['docs', 'src', 'src/deep']);
    expect(store.getState().back).toEqual(['README.md']);
    expect(store.getState().selection).toBeNull();
    // Showing the open file again changes nothing, the history included.
    const before = store.getState();
    store.getState().showFile('src/deep/file.ts');
    expect(store.getState()).toBe(before);
    // A folder above it closed since is opened again; the history stays.
    store.getState().setExpanded('src/deep', false);
    store.getState().showFile('src/deep/file.ts');
    expect(store.getState().expanded.has('src/deep')).toBe(true);
    expect(store.getState().back).toEqual(['README.md']);
  });

  it('retargets chained aliases while preserving citation lines and history', () => {
    store.getState().openFile('README.md');
    store.getState().reveal('file.ts', range);
    store.getState().retarget('file.ts', 'src/file.ts');
    store.getState().retarget('src/file.ts', 'lib/file.ts');
    expect(store.getState().aliases).toEqual({ 'file.ts': 'lib/file.ts', 'src/file.ts': 'lib/file.ts' });
    expect(store.getState().highlight).toMatchObject({ path: 'lib/file.ts', range });
    expect(store.getState().back).toEqual(['README.md']);
    store.getState().openFile('README.md');
    store.getState().openFile('file.ts');
    expect(store.getState().openPath).toBe('lib/file.ts');
    const current = store.getState();
    store.getState().retarget('stale.ts', 'other.ts');
    store.getState().retarget('lib/file.ts', 'lib/file.ts');
    expect(store.getState()).toBe(current);
  });

  it('isolates file state between roots', () => {
    store.getState().setRoot(root);
    store.getState().reveal('file.ts', range);
    store.getState().retarget('file.ts', 'src/file.ts');
    const unchanged = store.getState();
    store.getState().setRoot(root);
    expect(store.getState()).toBe(unchanged);
    store.getState().setRoot({ root: '/work/other', name: 'other' });
    expect(currentExplorerFocus()).toBeNull();
    expect(store.getState()).toMatchObject({ openPath: null, selection: null, highlight: null, back: [], forward: [], aliases: {} });
    expect(store.getState().expanded.size).toBe(0);
    store.getState().setRoot(null);
    expect(localStorage.getItem('explorer.root')).toBeNull();
  });

  it('never changes a previously published expanded set', () => {
    const initial = store.getState().expanded;
    store.getState().toggleExpanded('src');
    const opened = store.getState().expanded;
    store.getState().setExpanded('src', true);
    expect(store.getState().expanded).toBe(opened);
    store.getState().setExpanded('src', false);
    store.getState().toggleExpanded('src');
    store.getState().toggleExpanded('src');
    expect(initial.size).toBe(0);
    expect([...opened]).toEqual(['src']);
    expect(store.getState().expanded.size).toBe(0);
  });

  it('keeps the line-wrap preference across folders and persists it', () => {
    expect(store.getState().wrap).toBe(true);
    store.getState().toggleWrap();
    expect(store.getState().wrap).toBe(false);
    expect(localStorage.getItem('explorer.wrap')).toBe('false');

    store.getState().setRoot(root);
    store.getState().setRoot({ root: '/work/other', name: 'other' });
    expect(store.getState().wrap).toBe(false);

    store.getState().toggleWrap();
    expect(store.getState().wrap).toBe(true);
    expect(localStorage.getItem('explorer.wrap')).toBe('true');
  });

  it('keeps the open folder usable when storage writes fail', () => {
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new DOMException('Quota exceeded', 'QuotaExceededError'); });
    store.getState().setRoot(root);
    expect(store.getState().root).toEqual(root);
  });
});

describe('Explorer as Chat\'s folder-thread host', () => {
  it('gives a turn the focus only for the folder the Explorer shows', () => {
    store.getState().setRoot(root);
    store.getState().reveal('src/file.ts', range);
    store.getState().setSelection(range);
    expect(folderFocusFor(root.root)).toEqual({ openPath: 'src/file.ts', selection: range });
    expect(folderFocusFor('/work/other')).toBeNull();
  });

  it('opens an answer\'s line references in the Explorer', () => {
    store.getState().setRoot(root);
    revealInFolder('src/cited.ts', range);
    expect(store.getState().highlight).toMatchObject({ path: 'src/cited.ts', range });
    openInFolder('README.md');
    expect(store.getState().openPath).toBe('README.md');
  });
});
