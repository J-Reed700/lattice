/** How long the browser keeps a saved text's address, so the download has started before it goes. */
const REVOKE_AFTER_MS = 1000;

/**
 * Saves `text` as a file the reader names in the app's download, the way the
 * learning canvas saves its exports: the webview offers it as a download of a
 * blob, and the app writes nothing itself.
 */
export function saveTextFile(name: string, text: string, type = 'text/markdown'): void {
  const url = URL.createObjectURL(new Blob([text], { type: `${type};charset=utf-8` }));
  const anchor = document.createElement('a');
  anchor.href = url;
  anchor.download = name;
  document.body.append(anchor);
  anchor.click();
  anchor.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), REVOKE_AFTER_MS);
}
