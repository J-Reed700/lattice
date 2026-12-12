/**
 * Applying a suggestion to the file on disk (design §12.13): the comment's
 * lines replaced by the text it proposes, if the file still reads on those
 * lines as the comment recorded. Pure; the hook reads the file and saves.
 */

import { replaceLines } from '@/features/file-edit';

/** What is said when the lines a suggestion is on are no longer where it says: the file moved after the round was read. */
export const SUGGESTION_MOVED = 'These lines changed since the suggestion; refresh to re-anchor it.';

/** The lines a suggestion is about. */
export interface SuggestionLines {
  /** 1-based. */
  startLine: number;
  lineCount: number;
  /** The lines as the comment was written on them: what the file has to still read there. */
  quoted: readonly string[];
}

/**
 * The file's text with the suggestion applied in place of its lines, or `null` when the file no longer reads on
 * those lines as the comment recorded. An empty suggestion asks for the lines to go, which is what an empty
 * replacement does. The file's own line endings stay: the shared `replaceLines` keeps them.
 */
export function applySuggestion(text: string, { startLine, lineCount, quoted }: SuggestionLines, suggestion: string): string | null {
  // A block ends in a break, so a single empty line (`['']`) is a block of one line and not of none.
  return replaceLines(text, startLine, lineCount, `${quoted.join('\n')}\n`, suggestion);
}
