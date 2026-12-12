import { formatRelativeTime } from '@/utils/formatters';

/** "1 file", "23 files". */
export const plural = (count: number, one: string, many: string): string =>
  `${count.toLocaleString()} ${count === 1 ? one : many}`;

/**
 * Added and removed lines as the columns' headers write them: `+412 −97`.
 * Counts the backend has not finished are a lower bound, and say so.
 */
export const lineStats = (added: number, removed: number, complete = true): string =>
  `+${added.toLocaleString()} −${removed.toLocaleString()}${complete ? '' : ' so far'}`;

/** "5m ago", "3d ago": when something last changed, from Unix milliseconds. */
export const whenAgo = (at: number): string => formatRelativeTime(new Date(at), '', { compact: true });
