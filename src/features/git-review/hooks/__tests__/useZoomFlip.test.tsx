import { renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { FLIP_MS, useZoomFlip } from '../useZoomFlip';

import type { ZoomLevel } from '../../model/zoom';

let tile: HTMLElement;
let animate: ReturnType<typeof vi.fn>;
let cancel: ReturnType<typeof vi.fn>;

/** An element that says where it is, since jsdom has no layout. */
const rect = (left: number, top: number, width: number, height: number): DOMRect =>
  ({ left, top, width, height, right: left + width, bottom: top + height, x: left, y: top, toJSON: () => ({}) }) as DOMRect;

function place(element: HTMLElement, box: DOMRect) {
  element.getBoundingClientRect = () => box;
}

beforeEach(() => {
  tile = document.createElement('li');
  tile.dataset.flip = 'src/a.rs';
  document.body.append(tile);
  cancel = vi.fn();
  animate = vi.fn(() => ({ cancel }));
  tile.animate = animate as unknown as typeof tile.animate;
  vi.stubGlobal('matchMedia', (query: string) => ({ matches: false, media: query }));
});

afterEach(() => {
  tile.remove();
  vi.unstubAllGlobals();
});

function flip(initial: ZoomLevel = 'map') {
  return renderHook(({ zoom }) => useZoomFlip(zoom), { initialProps: { zoom: initial } });
}

describe('useZoomFlip', () => {
  it('plays the file from where it was to where it is, with a transform, once the level has changed', () => {
    place(tile, rect(100, 50, 200, 100));
    const { result, rerender } = flip('map');
    result.current.capture('src/a.rs');
    // The new level lays the file out as a column, 400 px from the left and four times as wide.
    place(tile, rect(400, 0, 800, 100));
    rerender({ zoom: 'strip' });
    expect(animate).toHaveBeenCalledTimes(1);
    const [keyframes, options] = animate.mock.calls[0] as [Array<Record<string, string | number>>, { duration: number }];
    expect(options.duration).toBe(FLIP_MS);
    expect(keyframes[0]).toMatchObject({ transform: 'translate(-300px, 50px) scale(0.25, 1)', transformOrigin: 'top left' });
    expect(keyframes[1]).toMatchObject({ transform: 'none' });
  });

  it('plays nothing without a capture, and a capture is used once', () => {
    place(tile, rect(0, 0, 100, 100));
    const { result, rerender } = flip('map');
    rerender({ zoom: 'strip' });
    expect(animate).not.toHaveBeenCalled();
    place(tile, rect(10, 10, 100, 100));
    result.current.capture('src/a.rs');
    place(tile, rect(300, 10, 100, 100));
    rerender({ zoom: 'focus' });
    rerender({ zoom: 'strip' });
    expect(animate).toHaveBeenCalledTimes(1);
  });

  it('plays nothing for a file that was not on screen to capture, or is not on screen after', () => {
    const { result, rerender } = flip('map');
    result.current.capture('missing.rs');
    rerender({ zoom: 'strip' });
    expect(animate).not.toHaveBeenCalled();
    place(tile, rect(0, 0, 100, 100));
    result.current.capture('src/a.rs');
    tile.remove();
    rerender({ zoom: 'focus' });
    expect(animate).not.toHaveBeenCalled();
  });

  it('plays nothing when the file did not move or change size, or has no size to move from', () => {
    place(tile, rect(0, 0, 100, 100));
    const { result, rerender } = flip('strip');
    result.current.capture('src/a.rs');
    rerender({ zoom: 'focus' });
    expect(animate).not.toHaveBeenCalled();
    place(tile, rect(0, 0, 0, 0));
    result.current.capture('src/a.rs');
    place(tile, rect(50, 0, 100, 100));
    rerender({ zoom: 'strip' });
    expect(animate).not.toHaveBeenCalled();
  });

  it('plays nothing for a reader who asked for less motion', () => {
    vi.stubGlobal('matchMedia', (query: string) => ({ matches: query.includes('reduce'), media: query }));
    place(tile, rect(100, 0, 200, 100));
    const { result, rerender } = flip('map');
    result.current.capture('src/a.rs');
    place(tile, rect(0, 0, 800, 100));
    rerender({ zoom: 'strip' });
    expect(animate).not.toHaveBeenCalled();
  });

  it('plays nothing where the environment cannot animate', () => {
    (tile as { animate?: unknown }).animate = undefined;
    place(tile, rect(100, 0, 200, 100));
    const { result, rerender } = flip('map');
    result.current.capture('src/a.rs');
    place(tile, rect(0, 0, 800, 100));
    expect(() => rerender({ zoom: 'strip' })).not.toThrow();
  });

  it('stops what it was playing when the level changes again', () => {
    place(tile, rect(100, 0, 200, 100));
    const { result, rerender } = flip('map');
    result.current.capture('src/a.rs');
    place(tile, rect(0, 0, 800, 100));
    rerender({ zoom: 'strip' });
    rerender({ zoom: 'focus' });
    expect(cancel).toHaveBeenCalledTimes(1);
  });

  it('has no capture to make for no file', () => {
    place(tile, rect(100, 0, 200, 100));
    const { result, rerender } = flip('map');
    result.current.capture(null);
    place(tile, rect(0, 0, 800, 100));
    rerender({ zoom: 'strip' });
    expect(animate).not.toHaveBeenCalled();
  });
});
