/**
 * Guards run before an explicit in-app window reload (`requestWindowReload`).
 *
 * macOS WKWebView ignores `beforeunload` cancellation and reloads immediately,
 * so in-app reload actions (error fallbacks, startup retry) ask registered
 * reload guards before calling `window.location.reload()`. Each guard returns
 * `true` to allow the reload or `false` to abort it (for example when the user
 * chooses to stay and keep unsaved file edits).
 */
export type ReloadGuard = () => boolean | Promise<boolean>;

const guards = new Set<ReloadGuard>();
let reloading = false;

export function registerReloadGuard(guard: ReloadGuard): () => void {
  guards.add(guard);
  return () => {
    guards.delete(guard);
  };
}

/**
 * Runs every registered reload guard in order. Aborts if any guard returns
 * `false`; otherwise reloads the window. A throwing guard is treated as
 * allowing the reload so a broken feature cannot trap the user on an error
 * screen.
 */
export async function requestWindowReload(
  reload: () => void = () => window.location.reload(),
): Promise<void> {
  if (reloading) return;
  reloading = true;
  try {
    for (const guard of [...guards]) {
      let allowed = true;
      try {
        allowed = await guard();
      } catch {
        allowed = true;
      }
      if (!allowed) return;
    }
    reload();
  } finally {
    reloading = false;
  }
}
