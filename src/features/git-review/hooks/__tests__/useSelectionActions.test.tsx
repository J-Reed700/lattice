import { renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { useToastStore } from '@/stores/toastStore';

import { useDiscussionViewStore } from '../../stores/discussionViewStore';
import { useReviewViewStore, type LineSelection } from '../../stores/reviewViewStore';
import { useSelectionActions } from '../useSelectionActions';

const navigate = vi.hoisted(() => vi.fn());
vi.mock('@/hooks/useAppNavigate', () => ({ useAppNavigate: () => navigate }));

const picked: LineSelection = { path: 'src/a.rs', side: 'head', startLine: 7, lineCount: 2 };
const titles = () => useToastStore.getState().toasts.map((toast) => toast.title);
let writeText: ReturnType<typeof vi.fn>;

beforeEach(() => {
  navigate.mockReset();
  useToastStore.setState({ toasts: [] });
  useReviewViewStore.setState(useReviewViewStore.getInitialState(), true);
  useDiscussionViewStore.setState(useDiscussionViewStore.getInitialState(), true);
  writeText = vi.fn().mockResolvedValue(undefined);
  Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
});

describe('useSelectionActions', () => {
  it('opens the question box on the lines and keeps them picked', () => {
    const { result } = renderHook(() => useSelectionActions(null));
    result.current.ask(picked);
    expect(useDiscussionViewStore.getState().asking).toEqual(picked);
    expect(useReviewViewStore.getState().selection).toEqual(picked);
  });

  it('copies the lines’ reference, and says what it copied', async () => {
    const { result } = renderHook(() => useSelectionActions(null));
    result.current.copyLink(picked, null);
    expect(writeText).toHaveBeenCalledWith('src/a.rs#L7-L8');
    await waitFor(() => expect(titles()).toEqual(['Link copied']));
    expect(useToastStore.getState().toasts[0]?.message).toBe('src/a.rs#L7-L8');
  });

  it('adds the page of the change request the review is linked to', () => {
    const { result } = renderHook(() => useSelectionActions('https://host.example/p/1'));
    result.current.copyLink(picked, null);
    expect(writeText).toHaveBeenCalledWith('src/a.rs#L7-L8 · https://host.example/p/1');
  });

  it('says when the clipboard refuses', async () => {
    writeText.mockRejectedValue(new Error('denied'));
    const { result } = renderHook(() => useSelectionActions(null));
    result.current.copyLink(picked, null);
    await waitFor(() => expect(titles()).toEqual(["Couldn't copy the link"]));
  });

  it('opens the file in Explorer at the first of the lines', () => {
    const { result } = renderHook(() => useSelectionActions(null));
    result.current.explore('/code/lattice', picked);
    expect(navigate).toHaveBeenCalledWith('/explorer?root=%2Fcode%2Flattice&path=src%2Fa.rs&line=7');
  });
});
