import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { openInNewWindow } from '../services/windowLauncher';

const mocks = vi.hoisted(() => ({
  isTauri: vi.fn<() => boolean>(() => false),
  createdWindows: [] as Array<{
    label: string;
    options: Record<string, unknown>;
    handlers: Map<string, (event: { payload: unknown }) => void>;
    unlistenSpies: Map<string, ReturnType<typeof vi.fn<() => void>>>;
    unminimize: ReturnType<typeof vi.fn<() => Promise<void>>>;
    show: ReturnType<typeof vi.fn<() => Promise<void>>>;
    setFocus: ReturnType<typeof vi.fn<() => Promise<void>>>;
  }>,
  nextCreateOutcome: 'created' as 'created' | 'error',
  nextErrorPayload: 'Permission denied',
}));

vi.mock('@tauri-apps/api/core', () => ({
  isTauri: () => mocks.isTauri(),
}));

vi.mock('@tauri-apps/api/dpi', () => ({
  LogicalPosition: class MockLogicalPosition {
    x: number;
    y: number;
    constructor(x: number, y: number) {
      this.x = x;
      this.y = y;
    }
  },
}));

vi.mock('@tauri-apps/api/webviewWindow', () => ({
  WebviewWindow: class MockWebviewWindow {
    label: string;
    private record: (typeof mocks.createdWindows)[number];

    constructor(label: string, options: Record<string, unknown> = {}) {
      this.label = label;
      const handlers = new Map<string, (event: { payload: unknown }) => void>();
      const unlistenSpies = new Map<string, ReturnType<typeof vi.fn<() => void>>>();
      this.record = {
        label,
        options,
        handlers,
        unlistenSpies,
        unminimize: vi.fn<() => Promise<void>>().mockResolvedValue(undefined),
        show: vi.fn<() => Promise<void>>().mockResolvedValue(undefined),
        setFocus: vi.fn<() => Promise<void>>().mockResolvedValue(undefined),
      };
      mocks.createdWindows.push(this.record);

      queueMicrotask(() => {
        if (mocks.nextCreateOutcome === 'created') {
          this.record.handlers.get('tauri://created')?.({ payload: null });
        } else {
          this.record.handlers.get('tauri://error')?.({ payload: mocks.nextErrorPayload });
        }
      });
    }

    async once(event: string, cb: (event: { payload: unknown }) => void) {
      this.record.handlers.set(event, cb);
      const stop = vi.fn<() => void>();
      this.record.unlistenSpies.set(event, stop);
      return stop;
    }

    unminimize() {
      return this.record.unminimize();
    }

    show() {
      return this.record.show();
    }

    setFocus() {
      return this.record.setFocus();
    }
  },
}));

describe('openInNewWindow', () => {
  const originalOpen = window.open;

  beforeEach(() => {
    mocks.isTauri.mockReturnValue(false);
    mocks.createdWindows.length = 0;
    mocks.nextCreateOutcome = 'created';
    mocks.nextErrorPayload = 'Permission denied';
  });

  afterEach(() => {
    window.open = originalOpen;
    vi.restoreAllMocks();
  });

  it('falls back to window.open in browser mode and clears opener', async () => {
    const fakePopup = { opener: window } as unknown as Window;
    const openSpy = vi.fn().mockReturnValue(fakePopup);
    window.open = openSpy;

    const result = await openInNewWindow('review');

    expect(result).toEqual({ ok: true, mode: 'web', route: '/review' });
    expect(openSpy).toHaveBeenCalledWith(`${window.location.origin}/review`, '_blank');
    expect(fakePopup.opener).toBeNull();
  });

  it('reports popup-blocked failure in browser mode', async () => {
    window.open = vi.fn().mockReturnValue(null);

    const result = await openInNewWindow({ path: '/explorer?root=docs' });

    expect(result).toEqual({
      ok: false,
      mode: 'web',
      route: '/explorer?root=docs',
      error: 'The browser blocked opening a new window.',
    });
  });

  it('sanitizes external and backslash protocol-relative routes before opening in browser mode', async () => {
    const fakePopup = { opener: null } as unknown as Window;
    const openSpy = vi.fn().mockReturnValue(fakePopup);
    window.open = openSpy;

    const result = await openInNewWindow({ path: '//evil.example/steal' });
    expect(result).toEqual({ ok: true, mode: 'web', route: '/journals' });
    expect(openSpy).toHaveBeenCalledWith(`${window.location.origin}/journals`, '_blank');

    const backslashResult = await openInNewWindow({ path: '/\\evil.example/steal' });
    expect(backslashResult).toEqual({ ok: true, mode: 'web', route: '/journals' });
    expect(openSpy).toHaveBeenLastCalledWith(`${window.location.origin}/journals`, '_blank');
  });

  it('creates and focuses a secondary Tauri WebviewWindow with a workspace-* label', async () => {
    mocks.isTauri.mockReturnValue(true);

    const first = await openInNewWindow('studio');
    const second = await openInNewWindow('studio');

    expect(first.ok).toBe(true);
    expect(second.ok).toBe(true);
    if (!first.ok || first.mode !== 'tauri' || !second.ok || second.mode !== 'tauri') {
      throw new Error('Expected tauri success results');
    }

    expect(first.label).toMatch(/^workspace-studio-[a-z0-9]+$/);
    expect(second.label).toMatch(/^workspace-studio-[a-z0-9]+$/);
    expect(first.label).not.toBe(second.label);

    const created = mocks.createdWindows[0]!;
    expect(created.options).toMatchObject({
      url: '/studio',
      title: 'Lattice — Studio',
      width: 1160,
      height: 780,
      minWidth: 800,
      minHeight: 600,
      resizable: true,
      titleBarStyle: 'overlay',
      hiddenTitle: true,
    });
    expect(created.unminimize).toHaveBeenCalledTimes(1);
    expect(created.show).toHaveBeenCalledTimes(1);
    expect(created.setFocus).toHaveBeenCalledTimes(1);
  });

  it('returns an explicit error when Tauri window creation emits tauri://error', async () => {
    mocks.isTauri.mockReturnValue(true);
    mocks.nextCreateOutcome = 'error';
    mocks.nextErrorPayload = 'ACL denied create_webview_window';

    const result = await openInNewWindow('chat');

    expect(result).toEqual({
      ok: false,
      mode: 'tauri',
      route: '/chat',
      error: 'ACL denied create_webview_window',
    });
  });
});
