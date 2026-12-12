import { act, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type * as Wire from '@/lib/bindings';
import { useToastStore } from '@/stores/toastStore';

import { fileEdit, fileOnDisk, resetFileEdit, typedInto } from '../../__tests__/fileEditMock';
import { reviewFixture, ROOT } from '../../__tests__/fixtures';
import { registerColumnFlush, useEditViewStore } from '../../stores/editViewStore';
import { useEditMode, type UseEditModeInput } from '../useEditMode';

vi.mock('@/features/file-edit', async () => (await import('../../__tests__/fileEditMock')).fileEditModule());

const initialEdit = useEditViewStore.getInitialState();
const toasts = () => useToastStore.getState().toasts.map(({ title, message }) => ({ title, message }));
const editing = () => useEditViewStore.getState().editing;

const stale = (): Wire.GitReviewDto =>
  reviewFixture({ staleness: { stale: true, headMoved: false, filesChanged: true, newCommits: null } });
const ofCommits = (): Wire.GitReviewDto => {
  const review = reviewFixture();
  return { ...review, snapshot: { ...review.snapshot, headKind: 'commit' } };
};

function mount(over: Partial<UseEditModeInput> = {}) {
  const props: UseEditModeInput = {
    review: reviewFixture(),
    refresh: vi.fn().mockResolvedValue(undefined),
    recheck: vi.fn().mockResolvedValue(reviewFixture()),
    ...over,
  };
  const view = renderHook((current: UseEditModeInput) => useEditMode(current), { initialProps: props });
  return { props, ...view };
}

/** The page with Edit already on: it starts a session of Edit, as pressing the toggle does, once the page is open. */
function mountEditing(over: Partial<UseEditModeInput> = {}) {
  const view = mount(over);
  act(() => useEditViewStore.getState().begin());
  return view;
}

/** Lets what a press started run to its end. */
const settle = () =>
  act(async () => {
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
  });

const press = async (result: { current: { toggle: () => void } }) => {
  act(() => result.current.toggle());
  await settle();
};

beforeEach(() => {
  resetFileEdit();
  useEditViewStore.setState(initialEdit, true);
  useToastStore.setState({ toasts: [] });
});

afterEach(() => {
  useToastStore.setState({ toasts: [] });
});

describe('turning Edit on', () => {
  it('starts it at once when the round is up to date', async () => {
    const { result, props } = mount();
    expect(result.current.blocked).toBeNull();
    await press(result);
    expect(editing()).toBe(true);
    expect(result.current.editing).toBe(true);
    expect(props.refresh).not.toHaveBeenCalled();
  });

  it('reads the round again first when it is out of date, so the head edited is what is on disk', async () => {
    let finish: () => void = () => undefined;
    const refresh = vi.fn(() => new Promise<void>((resolve) => (finish = resolve)));
    const { result } = mount({ review: stale(), refresh });
    act(() => result.current.toggle());
    expect(refresh).toHaveBeenCalledOnce();
    expect(result.current.entering).toBe(true);
    expect(editing()).toBe(false);
    await act(async () => finish());
    await settle();
    expect(result.current.entering).toBe(false);
    expect(editing()).toBe(true);
  });

  it('stays out of Edit, and says why, when the round could not be read again', async () => {
    const refresh = vi.fn().mockRejectedValue(new Error('The repository is locked'));
    const { result } = mount({ review: stale(), refresh });
    await press(result);
    expect(editing()).toBe(false);
    expect(result.current.entering).toBe(false);
    expect(toasts()).toEqual([{ title: "Couldn't refresh the review", message: 'The repository is locked' }]);
  });

  it('does not start again when pressed while it is being turned on', async () => {
    let finish: () => void = () => undefined;
    const refresh = vi.fn(() => new Promise<void>((resolve) => (finish = resolve)));
    const { result } = mount({ review: stale(), refresh });
    act(() => result.current.toggle());
    act(() => result.current.toggle());
    expect(refresh).toHaveBeenCalledOnce();
    await act(async () => finish());
    await settle();
    expect(result.current.entering).toBe(false);
    expect(editing()).toBe(true);
  });

  it('is not turned on for another review opened while the round was read again, nor after the page closed', async () => {
    let finish: () => void = () => undefined;
    const refresh = vi.fn(() => new Promise<void>((resolve) => (finish = resolve)));
    const { result, rerender, props, unmount } = mount({ review: stale(), refresh });
    act(() => result.current.toggle());
    rerender({ ...props, review: { ...stale(), id: 'another' } });
    await act(async () => finish());
    await settle();
    expect(editing()).toBe(false);

    act(() => result.current.toggle());
    unmount();
    await act(async () => finish());
    await settle();
    expect(editing()).toBe(false);
  });

  it('is refused in a review of commits, in words', async () => {
    const { result } = mount({ review: ofCommits() });
    expect(result.current.blocked).toBe('This review compares commits, which are history');
    await press(result);
    expect(editing()).toBe(false);
    expect(toasts()).toEqual([{ title: "Edit isn't available here", message: 'This review compares commits, which are history' }]);
  });

  it('is refused while the review is still opening', () => {
    const { result } = mount({ review: undefined });
    expect(result.current.blocked).toBe('The review is still opening');
  });
});

describe('turning Edit off', () => {
  it('ends it at once when there is nothing unsaved and nothing was saved', async () => {
    const { result, props } = mountEditing();
    await press(result);
    expect(editing()).toBe(false);
    expect(fileEdit.guards).toEqual([]);
    expect(props.refresh).not.toHaveBeenCalled();
    expect(props.recheck).not.toHaveBeenCalled();
  });

  it('asks about unsaved work first, naming the files, and stays in Edit when the reader cancels', async () => {
    fileOnDisk(ROOT, 'a.rs', 'one\n');
    act(() => typedInto(ROOT, 'a.rs', 'two\n'));
    fileEdit.guardAnswer = false;
    const { result, props } = mountEditing();
    expect(result.current.dirty).toBe(true);
    await press(result);
    expect(fileEdit.guards).toEqual([{ root: ROOT, paths: ['a.rs'] }]);
    expect(editing()).toBe(true);
    expect(props.refresh).not.toHaveBeenCalled();
  });

  it('counts what the columns still hold back, which it asks them for before it reads what is unsaved', async () => {
    fileOnDisk(ROOT, 'a.rs', 'one\n');
    fileEdit.guardAnswer = false;
    const { result } = mountEditing();
    expect(result.current.dirty).toBe(false);
    // A column with typing that the buffer has not heard yet: it hands it over when asked.
    const unregister = registerColumnFlush(() => typedInto(ROOT, 'a.rs', 'two\n'));
    await press(result);
    unregister();
    expect(fileEdit.guards).toEqual([{ root: ROOT, paths: ['a.rs'] }]);
    expect(editing()).toBe(true);
  });

  it('ends once the work is saved or let go, and reads the review again to see whether the dialog saved anything', async () => {
    fileOnDisk(ROOT, 'a.rs', 'one\n');
    act(() => typedInto(ROOT, 'a.rs', 'two\n'));
    const recheck = vi.fn().mockResolvedValue(stale());
    const { result, props } = mountEditing({ recheck });
    await press(result);
    expect(editing()).toBe(false);
    expect(recheck).toHaveBeenCalledOnce();
    // The files changed on disk, so the round is read again.
    expect(props.refresh).toHaveBeenCalledOnce();
  });

  it('leaves the round alone when the dialog discarded the work and the repository has not moved', async () => {
    fileOnDisk(ROOT, 'a.rs', 'one\n');
    act(() => typedInto(ROOT, 'a.rs', 'two\n'));
    const { result, props } = mountEditing();
    await press(result);
    expect(editing()).toBe(false);
    expect(props.recheck).toHaveBeenCalledOnce();
    expect(props.refresh).not.toHaveBeenCalled();
  });

  it('reads the round again when something was saved in the session, so the diff and the comments catch up', async () => {
    const { result, props } = mountEditing();
    act(() => useEditViewStore.getState().noteSaved('a.rs'));
    await press(result);
    expect(editing()).toBe(false);
    expect(props.refresh).toHaveBeenCalledOnce();
    expect(props.recheck).not.toHaveBeenCalled();
  });

  it('says so when that refresh fails, and is out of Edit all the same', async () => {
    const refresh = vi.fn().mockRejectedValue(new Error('No luck'));
    const { result } = mountEditing({ refresh });
    act(() => useEditViewStore.getState().noteSaved('a.rs'));
    await press(result);
    expect(editing()).toBe(false);
    expect(toasts()).toEqual([{ title: "Couldn't refresh the review", message: 'No luck' }]);
  });
});

describe('Edit and the review around it', () => {
  it('ends when the comparison stops being of the files on disk, and says so', () => {
    const { rerender, props } = mountEditing();
    expect(editing()).toBe(true);
    rerender({ ...props, review: ofCommits() });
    expect(editing()).toBe(false);
    expect(toasts()).toEqual([{ title: 'Edit mode ended', message: 'This review compares commits, which are history' }]);
  });

  it('does not carry over from another session of the page', () => {
    useEditViewStore.getState().begin();
    useEditViewStore.getState().noteSaved('a.rs');
    mount();
    expect(useEditViewStore.getState()).toMatchObject({ editing: false, saved: [] });
  });

  it('gives the palette its toggle while the page is open', async () => {
    const { unmount } = mount();
    const toggler = useEditViewStore.getState().toggler;
    expect(toggler).not.toBeNull();
    act(() => toggler?.());
    await settle();
    expect(editing()).toBe(true);
    unmount();
    expect(useEditViewStore.getState().toggler).toBeNull();
  });

  it('reads the round again once, the first time a file is found to differ from it', async () => {
    const { props } = mountEditing();
    act(() => useEditViewStore.getState().noteMoved('a.rs', true));
    await settle();
    expect(props.refresh).toHaveBeenCalledOnce();
    act(() => useEditViewStore.getState().noteMoved('b.rs', true));
    await settle();
    expect(props.refresh).toHaveBeenCalledOnce();
  });

  it('does so again in the next session of Edit', async () => {
    const { props, result } = mountEditing();
    act(() => useEditViewStore.getState().noteMoved('a.rs', true));
    await settle();
    await press(result);
    expect(editing()).toBe(false);
    await press(result);
    expect(editing()).toBe(true);
    act(() => useEditViewStore.getState().noteMoved('a.rs', true));
    await settle();
    expect(props.refresh).toHaveBeenCalledTimes(2);
  });
});
