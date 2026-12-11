import { render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { REVIEW_KEYMAP, isBound } from '@/features/git-review/model/keymap';

import { KeyboardShortcutsModal } from '../KeyboardShortcutsModal';

const section = (title: string) => screen.getByRole('heading', { name: title }).closest('section') as HTMLElement;
/** A row's description, then the caps it shows, in order. */
const rowOf = (scope: HTMLElement, description: string) => (within(scope).getByText(description).parentElement as HTMLElement).textContent;

describe('KeyboardShortcutsModal', () => {
  it('lists Go to Review among the other surfaces', () => {
    render(<KeyboardShortcutsModal isOpen onClose={vi.fn()} />);
    expect(rowOf(section('Go to'), 'Review')).toMatch(/(⌘|Ctrl)8$/);
    expect(rowOf(section('Go to'), 'Studio')).toMatch(/(⌘|Ctrl)7$/);
  });

  it('lists the keys Review binds and no more, from the keymap its own listener reads', () => {
    render(<KeyboardShortcutsModal isOpen onClose={vi.fn()} />);
    const review = section('Review');
    for (const entry of REVIEW_KEYMAP) {
      const row = within(review).queryByText(entry.label);
      if (isBound(entry)) expect(row, entry.label).toBeInTheDocument();
      else expect(row, `${entry.label} is not bound yet`).not.toBeInTheDocument();
    }
  });

  it('shows another way to press a key after "or", and a chord as two presses', () => {
    render(<KeyboardShortcutsModal isOpen onClose={vi.fn()} />);
    const review = section('Review');
    expect(rowOf(review, 'Next column')).toBe('Next columnlor→');
    expect(rowOf(review, 'First column')).toBe('First columngg');
    expect(within(review).getAllByText('g')).toHaveLength(2);
  });

  it('names the command key for the platform', () => {
    render(<KeyboardShortcutsModal isOpen onClose={vi.fn()} />);
    expect(rowOf(section('Review'), 'Toolbar: full, compact, hidden')).toMatch(/^Toolbar: full, compact, hidden(⌘|Ctrl)\\$/);
  });
});
