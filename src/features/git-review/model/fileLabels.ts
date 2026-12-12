import type * as Wire from '@/lib/bindings';

import { statusLabel } from './filter';
import { plural } from './format';

/** A file's marks in words, for the name of its button in the file list and on the map: colour and counts are never the only signal. */
export function describeFile(file: Wire.FileChangeDto, tangents = 0, unsaved = false): string {
  const marks = [statusLabel(file.status)];
  if (file.viewed === 'yes') marks.push('viewed');
  if (file.viewed === 'changedSince') marks.push('changed since viewed');
  if (file.openDiscussions > 0) marks.push(plural(file.openDiscussions, 'open discussion', 'open discussions'));
  if (tangents > 0) marks.push(plural(tangents, 'tangent', 'tangents'));
  if (unsaved) marks.push('unsaved edits');
  return `${file.path}, ${marks.join(', ').toLowerCase()}`;
}

/** The directory and the name of a path: `src/a/b.rs` is `src/a` and `b.rs`; a file at the top has no directory. */
export function splitPath(path: string): { directory: string; name: string } {
  const slash = path.lastIndexOf('/');
  return { directory: slash > 0 ? path.slice(0, slash) : '', name: path.slice(slash + 1) };
}
