import { useEffect } from 'react';

import { useShortcutSheetStore, type SheetGroup } from '../stores/shortcutSheetStore';

/**
 * List a group on the shortcuts sheet for as long as the calling surface is
 * mounted. Pass a stable group (a constant, or memoised); `null` lists nothing.
 */
export function useRegisterShortcutGroup(group: SheetGroup | null): void {
  const register = useShortcutSheetStore((state) => state.register);
  useEffect(() => (group ? register(group) : undefined), [group, register]);
}
