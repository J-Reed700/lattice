import { describe, expect, it } from 'vitest';

import {
  availableActions,
  codeAnchorFor,
  explorerPath,
  lineReference,
  placeFloating,
  selectionLink,
  SELECTION_ACTIONS,
} from '../selectionActions';

import type { RoundRevisions } from '../tangents';

const WORKTREE: RoundRevisions = { headKind: 'worktree', headCommit: 'h'.repeat(40), baseCommit: 'b'.repeat(40) };
const COMMITS: RoundRevisions = { headKind: 'commit', headCommit: 'h'.repeat(40), baseCommit: 'b'.repeat(40) };
const ROOT = '/code/lattice';

describe('availableActions', () => {
  it('allows every action on lines of a file’s new version in a repository on disk', () => {
    const actions = availableActions({ side: 'head', status: 'modified', root: ROOT, round: WORKTREE });
    for (const action of SELECTION_ACTIONS) expect(actions[action]).toEqual({ enabled: true, reason: '' });
  });

  it('leaves out a suggestion and Explorer for lines of the old version, and says why', () => {
    const actions = availableActions({ side: 'base', status: 'modified', root: ROOT, round: WORKTREE });
    expect(actions.suggest.enabled).toBe(false);
    expect(actions.suggest.reason).toMatch(/new version/);
    expect(actions.explore.enabled).toBe(false);
    expect(actions.comment.enabled).toBe(true);
    expect(actions.copyLink.enabled).toBe(true);
    // The old version is a commit that can be asked about.
    expect(actions.ask.enabled).toBe(true);
  });

  it('cannot ask about the old version of a round that has no base commit', () => {
    const actions = availableActions({ side: 'base', status: 'deleted', root: ROOT, round: { ...WORKTREE, baseCommit: null } });
    expect(actions.ask.enabled).toBe(false);
  });

  it('has no comment on the old version of a copy, whose lines are its source’s, but the rest of the actions', () => {
    const actions = availableActions({ side: 'base', status: 'copied', root: ROOT, round: WORKTREE });
    expect(actions.comment.enabled).toBe(false);
    expect(actions.comment.reason).toMatch(/copied from/);
    expect(actions.copyLink.enabled).toBe(true);
    expect(actions.ask.enabled).toBe(true);
    expect(availableActions({ side: 'head', status: 'copied', root: ROOT, round: WORKTREE }).comment.enabled).toBe(true);
  });

  it('has no suggestion and no Explorer for a file the change deleted', () => {
    const actions = availableActions({ side: 'head', status: 'deleted', root: ROOT, round: WORKTREE });
    expect(actions.suggest.enabled).toBe(false);
    expect(actions.explore.enabled).toBe(false);
  });

  it('cannot ask or explore without the repository on disk', () => {
    const actions = availableActions({ side: 'head', status: 'modified', root: null, round: COMMITS });
    expect(actions.ask.enabled).toBe(false);
    expect(actions.explore.enabled).toBe(false);
    expect(actions.comment.enabled).toBe(true);
  });
});

describe('codeAnchorFor', () => {
  const text = 'one\ntwo\nthree\nfour\n';

  it('anchors lines of the head to the files on disk when the head is not a commit', () => {
    const anchor = codeAnchorFor({
      root: ROOT,
      reviewId: 'r1',
      round: WORKTREE,
      selection: { path: 'src/a.rs', side: 'head', startLine: 2, lineCount: 2 },
      oldPath: null,
      text,
    });
    expect(anchor).toEqual({
      root: ROOT,
      path: 'src/a.rs',
      startLine: 2,
      lineCount: 2,
      revision: null,
      excerpt: 'two\nthree',
      surface: 'review',
      reviewId: 'r1',
    });
  });

  it('anchors them to the head’s commit when it is one, and the old version to the base’s', () => {
    const head = codeAnchorFor({ root: ROOT, reviewId: 'r1', round: COMMITS, selection: { path: 'a', side: 'head', startLine: 1, lineCount: 1 }, oldPath: null, text });
    const base = codeAnchorFor({ root: ROOT, reviewId: 'r1', round: COMMITS, selection: { path: 'a', side: 'base', startLine: 1, lineCount: 1 }, oldPath: null, text });
    expect(head.revision).toBe('h'.repeat(40));
    expect(base.revision).toBe('b'.repeat(40));
  });

  it('names a renamed file’s old lines by the name the file had in that version', () => {
    const asked = (side: 'base' | 'head') =>
      codeAnchorFor({ root: ROOT, reviewId: 'r1', round: COMMITS, selection: { path: 'src/new.rs', side, startLine: 1, lineCount: 1 }, oldPath: 'src/old.rs', text });
    expect(asked('base').path).toBe('src/old.rs');
    expect(asked('head').path).toBe('src/new.rs');
  });

  it('keeps a long excerpt whole: lines a tangent cannot hold are refused where they are asked, not cut short', () => {
    const long = `${'x'.repeat(10_000)}\n`;
    const anchor = codeAnchorFor({ root: ROOT, reviewId: 'r1', round: WORKTREE, selection: { path: 'a', side: 'head', startLine: 1, lineCount: 1 }, oldPath: null, text: long });
    expect(anchor.excerpt).toHaveLength(10_000);
  });
});

describe('links', () => {
  it('writes a line and a run of lines the way a reference reads', () => {
    expect(lineReference('src/a.rs', 11, 1)).toBe('src/a.rs#L11');
    expect(lineReference('src/a.rs', 11, 4)).toBe('src/a.rs#L11-L14');
  });

  it('marks lines of the old version, and carries the change request’s page when there is one', () => {
    const head = { path: 'src/a.rs', side: 'head' as const, startLine: 3, lineCount: 2 };
    expect(selectionLink(head, null, null)).toBe('src/a.rs#L3-L4');
    expect(selectionLink({ ...head, side: 'base' }, null, null)).toBe('src/a.rs#L3-L4 (old version)');
    expect(selectionLink(head, null, 'https://host.example/p/12')).toBe('src/a.rs#L3-L4 · https://host.example/p/12');
  });

  it('names a renamed file’s old lines by the name it had then', () => {
    const renamed = { path: 'src/new.rs', side: 'base' as const, startLine: 3, lineCount: 1 };
    expect(selectionLink(renamed, 'src/old.rs', null)).toBe('src/old.rs#L3 (old version)');
    expect(selectionLink({ ...renamed, side: 'head' }, 'src/old.rs', null)).toBe('src/new.rs#L3');
  });

  it('opens Explorer at the folder, the file and the line, each only with what it needs', () => {
    expect(explorerPath('/code/x y', 'src/a b.rs', 12)).toBe('/explorer?root=%2Fcode%2Fx+y&path=src%2Fa+b.rs&line=12');
    expect(explorerPath('/code/x', 'src/a.rs', null)).toBe('/explorer?root=%2Fcode%2Fx&path=src%2Fa.rs');
    expect(explorerPath('/code/x', null, 12)).toBe('/explorer?root=%2Fcode%2Fx');
  });
});

describe('placeFloating', () => {
  const frame = 600;

  it('goes above the lines when there is room, its bottom edge a gap above them', () => {
    expect(placeFloating({ top: 200, bottom: 260 }, frame, 40)).toEqual({ kind: 'above', offset: 600 - 200 + 8 });
  });

  it('goes below them when there is no room above', () => {
    expect(placeFloating({ top: 20, bottom: 80 }, frame, 40)).toEqual({ kind: 'below', offset: 88 });
  });

  it('docks when the lines fill the frame', () => {
    expect(placeFloating({ top: 10, bottom: 590 }, frame, 40)).toEqual({ kind: 'dock' });
  });

  it('is hidden while the lines are out of view', () => {
    expect(placeFloating({ top: -300, bottom: -20 }, frame, 40)).toEqual({ kind: 'hidden' });
    expect(placeFloating({ top: 700, bottom: 760 }, frame, 40)).toEqual({ kind: 'hidden' });
  });

  it('still shows a long selection that starts above the frame, against its end', () => {
    expect(placeFloating({ top: -500, bottom: 300 }, frame, 40)).toEqual({ kind: 'below', offset: 308 });
  });

  it('docks in a frame that has no layout, so the bar is not lost', () => {
    expect(placeFloating({ top: 0, bottom: 0 }, 0, 40)).toEqual({ kind: 'dock' });
  });
});
