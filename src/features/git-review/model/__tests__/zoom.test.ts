import { describe, expect, it } from 'vitest';

import {
  clampCodePx,
  CODE_PX_DEFAULT,
  CODE_PX_MAX,
  CODE_PX_MIN,
  describeCodePx,
  focusColumnPx,
  IDLE_PINCH,
  isZoomLevel,
  opensUnchangedLines,
  PINCH_QUIET_MS,
  PINCH_STEP_DELTA,
  readGesture,
  readPinch,
  stepCodePx,
  stepZoom,
  wheelPixels,
  ZOOM_LEVELS,
  type PinchState,
} from '../zoom';

describe('the zoom levels', () => {
  it('run from the map, through the strip, to focus', () => {
    expect(ZOOM_LEVELS).toEqual(['map', 'strip', 'focus']);
  });

  it('step one level at a time and stay at the ends', () => {
    expect(stepZoom('map', 1)).toBe('strip');
    expect(stepZoom('strip', 1)).toBe('focus');
    expect(stepZoom('focus', 1)).toBe('focus');
    expect(stepZoom('focus', -1)).toBe('strip');
    expect(stepZoom('strip', -1)).toBe('map');
    expect(stepZoom('map', -1)).toBe('map');
  });

  it('are told from other values', () => {
    expect(isZoomLevel('focus')).toBe(true);
    expect(isZoomLevel('overview')).toBe(false);
    expect(isZoomLevel(null)).toBe(false);
  });

  it('open the unchanged lines in focus only', () => {
    expect(opensUnchangedLines('focus')).toBe(true);
    expect(opensUnchangedLines('strip')).toBe(false);
    expect(opensUnchangedLines('map')).toBe(false);
  });

  it('give a focus column the strip’s width, or the usual one before the strip is measured', () => {
    expect(focusColumnPx(1180, 760)).toBe(1180);
    expect(focusColumnPx(0, 760)).toBe(760);
  });
});

describe('a pinch', () => {
  const feed = (events: Array<[pixels: number, at: number]>, from: PinchState = IDLE_PINCH) => {
    let state = from;
    const steps: Array<0 | 1 | -1> = [];
    for (const [pixels, at] of events) {
      const read = readPinch(state, pixels, at);
      state = read.state;
      steps.push(read.step);
    }
    return { state, steps };
  };

  it('is one step in when the fingers spread far enough, however many events it takes', () => {
    const { steps } = feed([
      [-10, 0],
      [-15, 16],
      [-15, 32],
      [-12, 48],
    ]);
    expect(steps).toEqual([0, 0, 0, 1]);
  });

  it('is one step out when the fingers close', () => {
    expect(feed([[PINCH_STEP_DELTA, 0]]).steps).toEqual([-1]);
  });

  it('steps once, and swallows the rest of the same pinch', () => {
    const { steps } = feed([
      [-PINCH_STEP_DELTA, 0],
      [-30, 16],
      [-30, 32],
      [-30, 48],
    ]);
    expect(steps).toEqual([1, 0, 0, 0]);
  });

  it('holds the lock for as long as the pinch runs, and lets go once it has been quiet', () => {
    const first = feed([
      [-PINCH_STEP_DELTA, 0],
      [-5, 100],
      [-5, 200],
    ]);
    // Still inside the quiet window of the event before it.
    expect(readPinch(first.state, -PINCH_STEP_DELTA, 200 + PINCH_QUIET_MS - 1).step).toBe(0);
    // A new pinch, after the stream has stopped.
    expect(readPinch(first.state, -PINCH_STEP_DELTA, 200 + PINCH_QUIET_MS + 1).step).toBe(1);
  });

  it('forgets a pinch that stopped short, rather than adding it to the next', () => {
    const short = feed([[-30, 0]]);
    expect(readPinch(short.state, -30, PINCH_QUIET_MS + 50).step).toBe(0);
    expect(readPinch(short.state, -30, 50).step).toBe(1);
  });

  it('reads a wheel that counts lines or pages as pixels', () => {
    expect(wheelPixels(3, 0)).toBe(3);
    expect(wheelPixels(3, 1)).toBe(48);
    expect(wheelPixels(1, 2)).toBe(400);
  });
});

describe('readGesture', () => {
  it('is a step in once the fingers have spread far enough, and a step out once they have closed as far', () => {
    expect(readGesture(false, 1.1)).toEqual({ stepped: false, step: 0 });
    expect(readGesture(false, 1.3)).toEqual({ stepped: true, step: 1 });
    expect(readGesture(false, 0.9)).toEqual({ stepped: false, step: 0 });
    expect(readGesture(false, 0.7)).toEqual({ stepped: true, step: -1 });
  });

  it('steps once for the whole gesture, and takes no scale that is not a number above zero', () => {
    expect(readGesture(true, 3)).toEqual({ stepped: true, step: 0 });
    expect(readGesture(false, Number.NaN).step).toBe(0);
    expect(readGesture(false, 0).step).toBe(0);
  });
});

describe('the code size', () => {
  it('moves in half pixels and stays between its bounds', () => {
    expect(stepCodePx(CODE_PX_DEFAULT, 1)).toBe(13);
    expect(stepCodePx(CODE_PX_DEFAULT, -1)).toBe(12);
    expect(stepCodePx(CODE_PX_MAX, 1)).toBe(CODE_PX_MAX);
    expect(stepCodePx(CODE_PX_MIN, -1)).toBe(CODE_PX_MIN);
  });

  it('rounds what it is given to a half pixel inside the bounds', () => {
    expect(clampCodePx(12.7)).toBe(12.5);
    expect(clampCodePx(1)).toBe(CODE_PX_MIN);
    expect(clampCodePx(99)).toBe(CODE_PX_MAX);
  });

  it('is written as the reader would say it', () => {
    expect(describeCodePx(12.5)).toBe('12.5 px');
    expect(describeCodePx(14)).toBe('14 px');
  });
});
