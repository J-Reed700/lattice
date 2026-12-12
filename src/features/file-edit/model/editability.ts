import type * as Wire from '@/lib/bindings';

/**
 * Why a file read from a folder cannot be edited, in words for a tooltip;
 * `null` when it can. Only a file read whole, as plain UTF-8 text, can be saved
 * back as it was: the backend gives such a file, and only such a file, a
 * fingerprint.
 */
export function whyNotEditable(
  file: Pick<Wire.ExplorerFileDto, 'binary' | 'tooLarge' | 'text' | 'fingerprint'>,
): string | null {
  if (file.binary) return "Binary files can't be edited.";
  if (file.tooLarge) return 'This file is too large to edit.';
  if (file.text === null) return "This file's text couldn't be read.";
  if (!file.fingerprint) return "This file isn't plain UTF-8 text, so Lattice won't edit it.";
  return null;
}
