/**
 * The cache key of a file read from a folder on disk, as Explorer reads it
 * (`root` and `path` as Explorer names them). A file saved in Edit mode drops
 * it, so every screen that shows the file reads what was written. It sits here,
 * below both, so the screen that reads a file and the editor that changes it
 * agree on the key without importing each other.
 */
export const folderFileKey = (root: string, path: string | null) => ['explorer', 'file', root, path] as const;
