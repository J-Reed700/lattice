import { useEffect, useEffectEvent, useRef } from 'react';

import { IDLE_PINCH, readGesture, readPinch, wheelPixels, type PinchState } from '../model/zoom';

/** WebKit's gesture events carry the gesture's scale; the DOM typings do not know them. */
type GestureEventLike = Event & { scale?: number };

const inDialog = (target: EventTarget | null): boolean => target instanceof Element && target.closest('[role="dialog"]') !== null;

/**
 * A trackpad pinch over `element`, as one step in or out (design §12.12). A
 * pinch reaches the page as wheel events with `ctrlKey` set, which a browser
 * would zoom the whole page by; this takes them (a listener that can cancel,
 * which React's `onWheel` is not) and reports a single step, with the file the
 * fingers were over: the nearest element that carries `data-path`. A held
 * Control with a mouse wheel does the same, as everywhere else. WebKit sends a
 * pinch as gesture events instead, which are read the same way. A pinch over a
 * dialog (the question box, a menu) is the dialog's: it is left alone.
 */
export function usePinchZoom(
  element: HTMLElement | null,
  onStep: (direction: 1 | -1, path: string | null) => void,
  enabled = true,
): void {
  const state = useRef<PinchState>(IDLE_PINCH);
  const gestureStepped = useRef(false);
  const step = useEffectEvent(onStep);

  useEffect(() => {
    if (!element || !enabled) return;
    const stepOver = (direction: 1 | -1, target: EventTarget | null) => {
      const over = target instanceof Element ? target.closest('[data-path]') : null;
      step(direction, over?.getAttribute('data-path') ?? null);
    };
    const onWheel = (event: WheelEvent) => {
      if (!event.ctrlKey || inDialog(event.target)) return;
      // The page itself must not zoom, whether or not this gesture completes a step.
      event.preventDefault();
      const read = readPinch(state.current, wheelPixels(event.deltaY, event.deltaMode), event.timeStamp);
      state.current = read.state;
      if (read.step === 0) return;
      stepOver(read.step, event.target);
    };
    const onGestureStart = (event: Event) => {
      if (inDialog(event.target)) return;
      event.preventDefault();
      gestureStepped.current = false;
    };
    const onGestureChange = (event: Event) => {
      if (inDialog(event.target)) return;
      event.preventDefault();
      const read = readGesture(gestureStepped.current, (event as GestureEventLike).scale ?? 1);
      gestureStepped.current = read.stepped;
      if (read.step !== 0) stepOver(read.step, event.target);
    };
    element.addEventListener('wheel', onWheel, { passive: false });
    element.addEventListener('gesturestart', onGestureStart);
    element.addEventListener('gesturechange', onGestureChange);
    return () => {
      element.removeEventListener('wheel', onWheel);
      element.removeEventListener('gesturestart', onGestureStart);
      element.removeEventListener('gesturechange', onGestureChange);
      state.current = IDLE_PINCH;
      gestureStepped.current = false;
    };
  }, [element, enabled]);
}
