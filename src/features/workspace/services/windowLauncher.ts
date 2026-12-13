import { isTauri } from '@tauri-apps/api/core';

import {
  buildWorkspaceWindowLabel,
  getWorkspaceSurface,
  resolveSurfaceFromPathname,
  sanitizeWorkspaceRoute,
  type WorkspaceSurfaceId,
} from '../model/surfaces';

export interface WindowLaunchTarget {
  /** Internal route path, e.g. `/review` or `/chat`. */
  path: string;
  /** Optional desktop window title override. */
  title?: string;
}

export type OpenWindowResult =
  | { ok: true; mode: 'tauri'; label: string; route: string }
  | { ok: true; mode: 'web'; route: string }
  | { ok: false; mode: 'tauri' | 'web'; route: string; error: string };

const DEFAULT_WINDOW_BOUNDS = {
  width: 1160,
  height: 780,
  minWidth: 800,
  minHeight: 600,
} as const;

let windowSequence = 0;

function nextWindowToken(): string {
  windowSequence += 1;
  return `${Date.now().toString(36)}${windowSequence.toString(36)}`;
}

function resolveTarget(target: WorkspaceSurfaceId | WindowLaunchTarget): {
  route: string;
  slug: string;
  title: string;
} {
  if (typeof target === 'string') {
    const meta = getWorkspaceSurface(target);
    return {
      route: meta.path,
      slug: meta.id,
      title: meta.windowTitle,
    };
  }

  const route = sanitizeWorkspaceRoute(target.path);
  const surface = resolveSurfaceFromPathname(route);
  const surfaceMeta = surface ? getWorkspaceSurface(surface) : null;
  const fallbackSlug = route.split(/[?#]/, 1)[0]?.split('/').filter(Boolean)[0] ?? 'view';

  return {
    route,
    slug: surfaceMeta?.id ?? fallbackSlug,
    title: target.title ?? surfaceMeta?.windowTitle ?? 'Lattice',
  };
}

function stringifyError(error: unknown): string {
  if (typeof error === 'string' && error.trim().length > 0) return error;
  if (error instanceof Error && error.message.trim().length > 0) return error.message;
  if (error && typeof error === 'object' && 'message' in error) {
    const message = (error as { message?: unknown }).message;
    if (typeof message === 'string' && message.trim().length > 0) return message;
  }
  return 'Could not open a new Lattice window.';
}

/**
 * Opens a Lattice surface or internal route in a secondary window.
 *
 * - Inside the desktop Tauri v2 runtime, creates a real native `WebviewWindow`
 *   with a `workspace-*` label (covered by `capabilities/main.json`) and
 *   matching overlay titlebar chrome, then focuses it.
 * - Outside Tauri (browser dev / Playwright), falls back cleanly to
 *   `window.open` against the current origin.
 */
export async function openInNewWindow(
  target: WorkspaceSurfaceId | WindowLaunchTarget,
): Promise<OpenWindowResult> {
  const { route, slug, title } = resolveTarget(target);

  if (!isTauri()) {
    if (typeof window === 'undefined' || typeof window.open !== 'function') {
      return { ok: false, mode: 'web', route, error: 'Window opening is unavailable in this environment.' };
    }
    const resolvedUrl = new URL(route, window.location.origin);
    if (resolvedUrl.origin !== window.location.origin) {
      return { ok: false, mode: 'web', route, error: 'Refused to open a cross-origin URL.' };
    }
    const popup = window.open(resolvedUrl.toString(), '_blank');
    if (!popup) {
      return { ok: false, mode: 'web', route, error: 'The browser blocked opening a new window.' };
    }
    try {
      popup.opener = null;
    } catch {
      // Cross-context security restriction; ignore.
    }
    return { ok: true, mode: 'web', route };
  }

  const label = buildWorkspaceWindowLabel(slug, nextWindowToken());

  try {
    const [{ WebviewWindow }, { LogicalPosition }] = await Promise.all([
      import('@tauri-apps/api/webviewWindow'),
      import('@tauri-apps/api/dpi'),
    ]);
    const win = new WebviewWindow(label, {
      url: route,
      title,
      width: DEFAULT_WINDOW_BOUNDS.width,
      height: DEFAULT_WINDOW_BOUNDS.height,
      minWidth: DEFAULT_WINDOW_BOUNDS.minWidth,
      minHeight: DEFAULT_WINDOW_BOUNDS.minHeight,
      resizable: true,
      center: true,
      focus: true,
      visible: true,
      titleBarStyle: 'overlay',
      hiddenTitle: true,
      trafficLightPosition: new LogicalPosition(18, 22),
    });

    await new Promise<void>((resolve, reject) => {
      let settled = false;
      let unlistenCreated: (() => void) | undefined;
      let unlistenError: (() => void) | undefined;

      const cleanup = () => {
        unlistenCreated?.();
        unlistenError?.();
      };

      const finish = (error?: unknown) => {
        if (settled) return;
        settled = true;
        cleanup();
        if (error !== undefined) {
          reject(new Error(stringifyError(error)));
        } else {
          resolve();
        }
      };

      void win
        .once('tauri://created', () => finish())
        .then((stop) => {
          if (settled) {
            stop();
          } else {
            unlistenCreated = stop;
          }
        })
        .catch((error: unknown) => finish(error));

      void win
        .once('tauri://error', (event) => finish(event.payload))
        .then((stop) => {
          if (settled) {
            stop();
          } else {
            unlistenError = stop;
          }
        })
        .catch((error: unknown) => finish(error));
    });

    // Focus is best-effort once the window exists; creation itself already succeeded.
    try {
      await win.unminimize();
      await win.show();
      await win.setFocus();
    } catch {
      // Non-fatal: the window is open even if the OS declines focus stealing.
    }

    return { ok: true, mode: 'tauri', label, route };
  } catch (error) {
    return {
      ok: false,
      mode: 'tauri',
      route,
      error: stringifyError(error),
    };
  }
}
