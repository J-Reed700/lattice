import { useEffect, useEffectEvent, useRef } from 'react';

import { IDLE_PINCH, readPinch, wheelPixels, type PinchState } from '../model/zoom';

/**
 * A trackpad pinch over `element`, as one step in or out (design §12.12). A
 * pinch reaches the page as wheel events with `ctrlKey` set, which a browser
 * would zoom the whole page by; this takes them (a listener that can cancel,
 * which React's `onWheel` is not) and reports a single step, with the file the
 * fingers were over: the nearest element that carries `data-path`. A held
 * Control with a mouse wheel does the same, as everywhere else.
 */
export function usePinchZoom(
  element: HTMLElement | null,
  onStep: (direction: 1 | -1, path: string | null) => void,
  enabled = true,
): void {
  const state = useRef<PinchState>(IDLE_PINCH);
  const step = useEffectEvent(onStep);

  useEffect(() => {
    if (!element || !enabled) return;
    const onWheel = (event: WheelEvent) => {
      if (!event.ctrlKey) return;
      // The page itself must not zoom, whether or not this gesture completes a step.
      event.preventDefault();
      const read = readPinch(state.current, wheelPixels(event.deltaY, event.deltaMode), event.timeStamp);
      state.current = read.state;
      if (read.step === 0) return;
      const over = event.target instanceof Element ? event.target.closest('[data-path]') : null;
      step(read.step, over?.getAttribute('data-path') ?? null);
    };
    element.addEventListener('wheel', onWheel, { passive: false });
    return () => {
      element.removeEventListener('wheel', onWheel);
      state.current = IDLE_PINCH;
    };
  }, [element, enabled]);
}
