import '@testing-library/jest-dom';
import { cleanup } from '@testing-library/react';
import { afterEach, vi } from 'vitest';

import * as apiMock from '../lib/__mocks__/api';
import { useDraftStore } from '../shared/drafts/drafts';

// Node can expose its own experimental storage globals. Tests must use the
// jsdom window's origin-scoped storage, just like the renderer does.
const testWindow = (globalThis as typeof globalThis & { jsdom: { window: Window } }).jsdom.window;
Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: testWindow.localStorage });
Object.defineProperty(globalThis, 'sessionStorage', { configurable: true, value: testWindow.sessionStorage });

// jsdom has no range layout. CodeMirror measures ranges on animation frames,
// including when mounted indirectly by Explorer; every editor test needs these.
if (!Range.prototype.getClientRects) {
  Object.defineProperty(Range.prototype, 'getClientRects', { configurable: true, value: () => [] });
}
if (!Range.prototype.getBoundingClientRect) {
  Object.defineProperty(Range.prototype, 'getBoundingClientRect', { configurable: true, value: () => new DOMRect(0, 0, 0, 16) });
}

vi.mock('../lib/api', () => apiMock);
vi.mock('@/lib/api', () => apiMock);

afterEach(() => {
  cleanup();
  // Unsent text outlives components by design; it must not outlive a test.
  useDraftStore.setState({ drafts: {} });
  localStorage.removeItem('lattice.drafts');
});

globalThis.matchMedia = globalThis.matchMedia || function () {
  return {
    matches: false,
    addListener: vi.fn(),
    removeListener: vi.fn(),
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    dispatchEvent: vi.fn(),
  };
};

const mockIPC = vi.fn();

vi.mock('@tauri-apps/api/core', () => ({
  invoke: mockIPC,
  isTauri: () => false,
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
  emit: vi.fn(() => Promise.resolve()),
}));


vi.mock('@tauri-apps/plugin-dialog', () => ({
  open: vi.fn(() => Promise.resolve(null)),
  save: vi.fn(() => Promise.resolve(null)),
}));

export { mockIPC };
