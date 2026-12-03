/**
 * Class strings shared by Settings panes.
 */

import { settingsFieldClass } from '@/components/ui/SettingsSection';
import { cn } from '@/lib/utils';

/** A number or otherwise short field parked in a row's control column. */
export const NUMBER_FIELD_CLASS = cn(settingsFieldClass, 'w-28 text-right tabular-nums');

/** The 28px square button that appears at the end of a removable list row. */
export const ROW_ACTION_CLASS =
  'inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-text-muted transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.06)] hover:text-danger-fg focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-45';

/**
 * Ensure unchecked Switch tracks remain clearly legible against both light
 * architectural porcelain and dark obsidian-slate page grounds.
 */
export const SWITCH_CLASS = 'data-[state=unchecked]:bg-border-default';
