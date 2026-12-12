import { render, renderHook, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { codeTangentState, resetCodeTangents, tangentFixture } from '../../__tests__/codeTangentsMock';
import { ROOT } from '../../__tests__/fixtures';
import { useDiscussionViewStore } from '../../stores/discussionViewStore';
import { useColumnTangents, type ColumnTangentsInput } from '../useColumnTangents';

vi.mock('@/features/code-tangents', async () => (await import('../../__tests__/codeTangentsMock')).codeTangentsModule());

const BASE = 'b'.repeat(40);
const INPUT: ColumnTangentsInput = {
  root: ROOT,
  path: 'src/a.rs',
  oldPath: null,
  round: { headKind: 'worktree', headCommit: BASE, baseCommit: BASE },
  baseText: 'one\ntwo\n',
  headText: 'one\ntwo\nthree\n',
  enabled: true,
};
const initial = useDiscussionViewStore.getInitialState();
const store = () => useDiscussionViewStore.getState();

beforeEach(() => {
  resetCodeTangents();
  useDiscussionViewStore.setState(initial, true);
});

describe('useColumnTangents', () => {
  it('makes a block under the last line of each tangent that belongs in the round, with a marker on its lines', () => {
    codeTangentState.byPath.set('src/a.rs', [
      tangentFixture('t1', { startLine: 2, lineCount: 2, excerpt: 'two\nthree' }, { replies: 2 }),
      tangentFixture('t2', { revision: 'c'.repeat(40) }),
    ]);
    const { result } = renderHook(() => useColumnTangents(INPUT));
    expect(result.current).toHaveLength(1);
    expect(result.current[0]).toMatchObject({
      key: 't1',
      side: 'head',
      startLine: 2,
      endLine: 3,
      note: { tone: 'tangent', count: 2, folded: true, preview: 'Question t1 · 2 replies' },
    });
  });

  it('places a tangent about the base’s commit on the base side', () => {
    codeTangentState.byPath.set('src/a.rs', [tangentFixture('t1', { revision: BASE, startLine: 1, lineCount: 1, excerpt: 'one' })]);
    const { result } = renderHook(() => useColumnTangents(INPUT));
    expect(result.current[0]).toMatchObject({ side: 'base', startLine: 1, endLine: 1 });
  });

  it('shows a tangent folded until the reader opens it, as a line', () => {
    codeTangentState.byPath.set('src/a.rs', [tangentFixture('t1', { startLine: 2, lineCount: 1, excerpt: 'two' })]);
    const { result } = renderHook(() => useColumnTangents(INPUT));
    render(<>{result.current[0]?.content}</>);
    expect(screen.getByRole('article', { name: 'Tangent on line 2 (head), folded' })).toHaveTextContent('Question t1');
    expect(screen.queryByLabelText(/Card of/)).toBeNull();
  });

  it('opens it as the tangent’s own card from the fold state it shares with the discussions, and folds it again from the card', async () => {
    codeTangentState.byPath.set('src/a.rs', [tangentFixture('t1', { startLine: 2, lineCount: 1, excerpt: 'two' })]);
    const user = userEvent.setup();
    const { result, rerender } = renderHook(() => useColumnTangents(INPUT));
    render(<>{result.current[0]?.content}</>);
    await user.click(screen.getByRole('button', { name: 'Show the tangent on line 2 (head)' }));
    expect(store().folds).toEqual({ t1: true });
    rerender();
    expect(result.current[0]?.note?.folded).toBe(false);
    const { unmount } = render(<>{result.current[0]?.content}</>);
    expect(screen.getAllByLabelText('Card of Question t1').length).toBeGreaterThan(0);
    await user.click(screen.getAllByRole('button', { name: 'Put away' })[0]!);
    expect(store().folds).toEqual({ t1: false });
    unmount();
  });

  it('gives the card the focus of a tangent that was just asked, once', () => {
    codeTangentState.byPath.set('src/a.rs', [tangentFixture('t1', { startLine: 2, lineCount: 1, excerpt: 'two' })]);
    store().setFold('t1', true);
    store().setFocusedTangent('t1');
    const { result, rerender } = renderHook(() => useColumnTangents(INPUT));
    render(<>{result.current[0]?.content}</>);
    expect(screen.getByLabelText('Card of Question t1')).toHaveAttribute('data-autofocus', 'yes');
    // The card took it: it is not asked for again if the column mounts it a second time.
    expect(store().focusedTangent).toBeNull();
    rerender();
    const { container } = render(<>{result.current[0]?.content}</>);
    expect(container.querySelector('[data-autofocus]')).toBeNull();
  });

  it('has none when it is off, for a column that shows something other than the round’s own diff', () => {
    codeTangentState.byPath.set('src/a.rs', [tangentFixture('t1', { startLine: 2, lineCount: 1, excerpt: 'two' })]);
    expect(renderHook(() => useColumnTangents({ ...INPUT, enabled: false })).result.current).toEqual([]);
  });

  it('has none without a folder to read them from', () => {
    codeTangentState.byPath.set('src/a.rs', [tangentFixture('t1')]);
    expect(renderHook(() => useColumnTangents({ ...INPUT, root: null })).result.current).toEqual([]);
  });
});
