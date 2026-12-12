import { renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { PINCH_QUIET_MS, PINCH_STEP_DELTA } from '../../model/zoom';
import { usePinchZoom } from '../usePinchZoom';

let element: HTMLDivElement;

beforeEach(() => {
  element = document.createElement('div');
  element.innerHTML = '<section data-path="src/a.rs"><span id="inside">code</span></section><p id="bare">nothing</p>';
  document.body.append(element);
});

afterEach(() => {
  element.remove();
});

/** A pinch's wheel event at `at` ms: Control is held, and a spread has `deltaY` below zero. */
function pinch(target: Element, deltaY: number, at: number, init: WheelEventInit = {}): WheelEvent {
  const event = new WheelEvent('wheel', { ctrlKey: true, deltaY, bubbles: true, cancelable: true, ...init });
  Object.defineProperty(event, 'timeStamp', { value: at });
  target.dispatchEvent(event);
  return event;
}

/** What WebKit sends for a pinch: a gesture whose scale starts at 1 and grows as the fingers spread. */
function gesture(target: Element, type: 'gesturestart' | 'gesturechange', scale = 1): Event {
  const event = Object.assign(new Event(type, { bubbles: true, cancelable: true }), { scale });
  target.dispatchEvent(event);
  return event;
}

describe('usePinchZoom', () => {
  it('reports one step in for a pinch that spreads, with the file the fingers were over', () => {
    const onStep = vi.fn();
    renderHook(() => usePinchZoom(element, onStep));
    const inside = element.querySelector('#inside')!;
    pinch(inside, -20, 0);
    pinch(inside, -20, 16);
    expect(onStep).not.toHaveBeenCalled();
    pinch(inside, -20, 32);
    expect(onStep).toHaveBeenCalledTimes(1);
    expect(onStep).toHaveBeenCalledWith(1, 'src/a.rs');
  });

  it('reports a step out for a pinch that closes, and no file when none is under the fingers', () => {
    const onStep = vi.fn();
    renderHook(() => usePinchZoom(element, onStep));
    pinch(element.querySelector('#bare')!, PINCH_STEP_DELTA, 0);
    expect(onStep).toHaveBeenCalledWith(-1, null);
  });

  it('steps once however long the pinch runs, and again for the next one', () => {
    const onStep = vi.fn();
    renderHook(() => usePinchZoom(element, onStep));
    const target = element.querySelector('#inside')!;
    for (let at = 0; at < 10; at += 1) pinch(target, -PINCH_STEP_DELTA, at * 16);
    expect(onStep).toHaveBeenCalledTimes(1);
    pinch(target, -PINCH_STEP_DELTA, 10 * 16 + PINCH_QUIET_MS + 50);
    expect(onStep).toHaveBeenCalledTimes(2);
  });

  it('keeps the page from zooming itself, for every pinch event, and leaves a plain wheel alone', () => {
    renderHook(() => usePinchZoom(element, vi.fn()));
    const target = element.querySelector('#inside')!;
    expect(pinch(target, -2, 0).defaultPrevented).toBe(true);
    expect(pinch(target, -2, 500, { ctrlKey: false }).defaultPrevented).toBe(false);
  });

  it('does nothing while it is off, and lets go of the element when it is done with', () => {
    const onStep = vi.fn();
    const { rerender, unmount } = renderHook(({ enabled }) => usePinchZoom(element, onStep, enabled), { initialProps: { enabled: false } });
    const target = element.querySelector('#inside')!;
    expect(pinch(target, -PINCH_STEP_DELTA, 0).defaultPrevented).toBe(false);
    expect(onStep).not.toHaveBeenCalled();
    rerender({ enabled: true });
    pinch(target, -PINCH_STEP_DELTA, 1000);
    expect(onStep).toHaveBeenCalledTimes(1);
    unmount();
    pinch(target, -PINCH_STEP_DELTA, 3000);
    expect(onStep).toHaveBeenCalledTimes(1);
  });

  it('waits for an element', () => {
    const onStep = vi.fn();
    const { rerender } = renderHook(({ target }: { target: HTMLElement | null }) => usePinchZoom(target, onStep), {
      initialProps: { target: null as HTMLElement | null },
    });
    rerender({ target: element });
    pinch(element.querySelector('#inside')!, -PINCH_STEP_DELTA, 0);
    expect(onStep).toHaveBeenCalledTimes(1);
  });

  it('reads WebKit’s gestures the same way: one step for a pinch, with the file under the fingers', () => {
    const onStep = vi.fn();
    renderHook(() => usePinchZoom(element, onStep));
    const inside = element.querySelector('#inside')!;
    expect(gesture(inside, 'gesturestart').defaultPrevented).toBe(true);
    gesture(inside, 'gesturechange', 1.1);
    expect(onStep).not.toHaveBeenCalled();
    gesture(inside, 'gesturechange', 1.4);
    gesture(inside, 'gesturechange', 1.9);
    expect(onStep).toHaveBeenCalledExactlyOnceWith(1, 'src/a.rs');
    // The next pinch starts from a scale of 1 again, and closing is a step out.
    gesture(inside, 'gesturestart');
    gesture(inside, 'gesturechange', 0.6);
    expect(onStep).toHaveBeenLastCalledWith(-1, 'src/a.rs');
  });

  it('leaves a pinch over a dialog to the dialog, wheel and gesture alike', () => {
    const onStep = vi.fn();
    element.insertAdjacentHTML('beforeend', '<form role="dialog"><textarea id="field"></textarea></form>');
    renderHook(() => usePinchZoom(element, onStep));
    const field = element.querySelector('#field')!;
    expect(pinch(field, -PINCH_STEP_DELTA, 0).defaultPrevented).toBe(false);
    gesture(field, 'gesturestart');
    expect(gesture(field, 'gesturechange', 2).defaultPrevented).toBe(false);
    expect(onStep).not.toHaveBeenCalled();
  });
});
