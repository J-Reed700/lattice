/** A version of a file on disk the editor can start from. */
export interface FileVersion {
  root: string;
  path: string;
  /** As the disk has it, minus a byte-order mark: line endings are the file's own. */
  text: string;
  /** The SHA-256 of the file's bytes: the name of this version, which a save carries back. */
  fingerprint: string;
}

/** Why a file cannot be edited: binary, too large, not UTF-8 text, unreadable. */
export type NotEditable = { reason: string };

/** What a save came to: written, or not written because the person chose not to, or it failed (and a toast said why). */
export type SaveResult = { kind: 'saved'; fingerprint: string } | { kind: 'cancelled' };

/** Whether `version` is a file that can be edited. */
export function isEditable(version: FileVersion | NotEditable | undefined): version is FileVersion {
  return version !== undefined && !('reason' in version);
}
