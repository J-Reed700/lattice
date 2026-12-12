/**
 * The text as CodeMirror holds it: every line break is `\n`, and so is a lone
 * `\r`, which it also takes for one. The backend puts the file's own line
 * ending back on a save, so everything the editor and a draft hold is in this
 * form, and a draft is the file's text exactly when the two are equal.
 */
export function toEditorText(text: string): string {
  return text.replace(/\r\n?/g, '\n');
}

/** The last part of a `/`-separated path. */
export function fileNameOf(path: string): string {
  return path.split('/').pop() || path;
}
