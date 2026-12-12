import { useMemo } from 'react';

import { isMacOS } from '@/config/shortcuts';
import { useRegisterShortcutGroup } from '@/features/palette/hooks/useRegisterShortcutGroup';
import type { SheetGroup } from '@/features/palette/stores/shortcutSheetStore';

import { boundReviewKeys, keycaps } from '../model/keymap';

/**
 * Lists the keys Review binds on the shortcuts sheet while a review is open,
 * which is where they work. They are read from the keymap the page's own key
 * listener reads, so a key that is shown is a key that does something.
 */
export function useReviewShortcutSheet(): void {
  const group = useMemo<SheetGroup>(() => {
    const mac = isMacOS();
    return {
      id: 'review',
      title: 'Review',
      shortcuts: boundReviewKeys().map(({ keys, label }) => ({
        keys: keycaps(keys[0], mac),
        alternatives: keys.slice(1).map((alternative) => keycaps(alternative, mac)),
        description: label,
      })),
    };
  }, []);
  useRegisterShortcutGroup(group);
}
