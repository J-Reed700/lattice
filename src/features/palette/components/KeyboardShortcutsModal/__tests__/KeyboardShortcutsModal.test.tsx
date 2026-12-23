import { act, render, screen, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { useShortcutSheetStore, type SheetGroup } from '@/shared/commands/shortcutSheetStore';

import { KeyboardShortcutsModal } from '../KeyboardShortcutsModal';

const section = (title: string) => screen.getByRole('heading', { name: title }).closest('section') as HTMLElement;
/** A row's description, then the caps it shows, in order. */
const rowOf = (scope: HTMLElement, description: string) => (within(scope).getByText(description).parentElement as HTMLElement).textContent;

const REVIEW: SheetGroup = {
  id: 'review',
  title: 'Review',
  shortcuts: [
    { keys: ['l'], alternatives: [['→']], description: 'Next column' },
    { keys: ['g', 'g'], description: 'First column' },
  ],
};

beforeEach(() => useShortcutSheetStore.setState({ groups: new Map() }));

describe('KeyboardShortcutsModal', () => {
  it('lists Go to Review among the other surfaces', () => {
    render(<KeyboardShortcutsModal isOpen onClose={vi.fn()} />);
    expect(rowOf(section('Go to'), 'Review')).toMatch(/(⌘|Ctrl)8$/);
    expect(rowOf(section('Go to'), 'Studio')).toMatch(/(⌘|Ctrl)7$/);
  });

  it('lists Edit mode under Everywhere with Mod+Shift+E', () => {
    render(<KeyboardShortcutsModal isOpen onClose={vi.fn()} />);
    expect(rowOf(section('Everywhere'), 'Edit mode')).toMatch(/(⌘⇧|CtrlShift)E$/);
    expect(rowOf(section('Everywhere'), 'Keyboard shortcuts')).toBe('Keyboard shortcuts?');
  });

  it('describes both highlighted code and picked lines for Explorer T', () => {
    render(<KeyboardShortcutsModal isOpen onClose={vi.fn()} />);
    expect(rowOf(section('Explorer'), 'Ask a tangent about highlighted code or picked lines')).toBe(
      'Ask a tangent about highlighted code or picked linesT',
    );
  });

  it('lists the group a surface added while it is mounted, and drops it when the surface goes', () => {
    render(<KeyboardShortcutsModal isOpen onClose={vi.fn()} />);
    expect(screen.queryByRole('heading', { name: 'Review' })).not.toBeInTheDocument();

    let remove!: () => void;
    act(() => {
      remove = useShortcutSheetStore.getState().register(REVIEW);
    });
    expect(within(section('Review')).getByText('Next column')).toBeInTheDocument();

    act(remove);
    expect(screen.queryByRole('heading', { name: 'Review' })).not.toBeInTheDocument();
  });

  it('shows another way to press a key after "or", and a chord as two presses', () => {
    act(() => {
      useShortcutSheetStore.getState().register(REVIEW);
    });
    render(<KeyboardShortcutsModal isOpen onClose={vi.fn()} />);
    const review = section('Review');
    expect(rowOf(review, 'Next column')).toBe('Next columnlor→');
    expect(rowOf(review, 'First column')).toBe('First columngg');
    expect(within(review).getAllByText('g')).toHaveLength(2);
  });
});
