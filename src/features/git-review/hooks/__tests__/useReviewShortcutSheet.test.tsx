import { renderHook } from '@testing-library/react';
import { beforeEach, describe, expect, it } from 'vitest';

import { useShortcutSheetStore } from '@/features/palette/stores/shortcutSheetStore';

import { isBound, REVIEW_KEYMAP } from '../../model/keymap';
import { useReviewShortcutSheet } from '../useReviewShortcutSheet';

const review = () => useShortcutSheetStore.getState().groups.get('review');

beforeEach(() => useShortcutSheetStore.setState({ groups: new Map() }));

describe('Review on the shortcuts sheet', () => {
  it('lists the keys Review binds and no more, from the keymap its own listener reads', () => {
    renderHook(() => useReviewShortcutSheet());
    const described = review()?.shortcuts.map((shortcut) => shortcut.description) ?? [];
    for (const entry of REVIEW_KEYMAP) {
      if (isBound(entry)) expect(described, entry.label).toContain(entry.label);
      else expect(described, `${entry.label} is not bound yet`).not.toContain(entry.label);
    }
  });

  it('shows another way to press a key as an alternative, a chord as two presses, and names the command key', () => {
    renderHook(() => useReviewShortcutSheet());
    const row = (description: string) => review()?.shortcuts.find((shortcut) => shortcut.description === description);
    expect(row('Next column')).toMatchObject({ keys: ['l'], alternatives: [['→']] });
    expect(row('First column')?.keys).toEqual(['g', 'g']);
    expect(row('Toolbar: full, compact, hidden')?.keys).toEqual([expect.stringMatching(/^(⌘|Ctrl)$/), '\\']);
  });

  it('is there while the review is open, and gone with it', () => {
    const { unmount } = renderHook(() => useReviewShortcutSheet());
    expect(review()).toBeDefined();
    unmount();
    expect(review()).toBeUndefined();
  });
});
