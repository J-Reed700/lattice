/**
 * A file's text going into the editor and coming back (design §12.13). The
 * editor splits lines at `\n` only, and its owner keeps the file's own line
 * ending, byte order mark and last line break: the backend puts the disk's
 * line ending and mark back when it saves, so this only has to give a text
 * back as it was given.
 */

import { withFinalNewline } from './changesToCm';

/** A file's text as the editor holds it. */
export interface EditorText {
  /** What goes in the editor. */
  doc: string;
  /**
   * The file's last line has no line break, and the editor shows one there
   * because a merge view draws a last line without one as a changed line
   * (`withFinalNewline`). It comes off again when the text goes back.
   */
  bare: boolean;
}

/** Line endings as the editor splits lines: whatever a read said, the editor's text has `\n`. */
export const lineFeeds = (text: string): string => text.replace(/\r\n/g, '\n');

/** The text without a leading byte order mark, which the reader does not see. */
const withoutMark = (text: string): string => (text.startsWith('﻿') ? text.slice(1) : text);

/**
 * Whether two versions of a file read the same: the same lines, whatever line
 * ending or byte order mark either was read with. The round's text and a read
 * for editing come from different places, so this is how they are compared.
 */
export const sameText = (a: string, b: string): boolean => lineFeeds(withoutMark(a)) === lineFeeds(withoutMark(b));

/** What the editor is given for a file's text. `merged` is whether a merge view shows both versions. */
export function toEditorText(text: string, merged: boolean): EditorText {
  const lines = lineFeeds(withoutMark(text));
  const bare = merged && lines !== '' && !lines.endsWith('\n');
  return { doc: bare ? withFinalNewline(lines) : lines, bare };
}

/** The file's text for what the editor holds: the line break drawn for display goes again when the file had none. */
export function fromEditorText(doc: string, bare: boolean): string {
  return bare && doc.endsWith('\n') ? doc.slice(0, -1) : doc;
}
