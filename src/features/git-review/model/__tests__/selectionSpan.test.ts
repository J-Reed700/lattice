import { describe, expect, it } from 'vitest';

import { sameGeometry, selectionGeometry } from '../selectionSpan';

import type { EditorView } from '@codemirror/view';


/** An editor of ten lines, each 20 px tall, whose document starts 100 px down the screen. */
function editor(side: 'base' | 'head', left = 40) {
  const view = {
    documentTop: 100,
    state: { doc: { lines: 10, line: (n: number) => ({ from: n * 100 }) } },
    lineBlockAt: (pos: number) => {
      const line = pos / 100;
      return { top: (line - 1) * 20, bottom: line * 20 };
    },
    dom: {
      querySelector: () => ({ offsetWidth: 36 }),
      getBoundingClientRect: () => ({ left }),
    },
  } as unknown as EditorView;
  return { view, side };
}

/** A frame that starts 60 px down and 10 px in, and is 500 px tall. */
function frame(rows: Array<{ top: number; bottom: number }> = []) {
  return {
    clientHeight: 500,
    getBoundingClientRect: () => ({ top: 60, left: 10 }),
    querySelectorAll: () => rows.map((row) => ({ getBoundingClientRect: () => row })),
  } as unknown as HTMLElement;
}

describe('selectionGeometry', () => {
  it('measures lines of an editor from its line blocks, from the frame’s top edge', () => {
    const picked = { path: 'a', side: 'head' as const, startLine: 3, lineCount: 2 };
    // Lines 3 and 4 are 40..80 px into the document, which is 100 px down: 140..180 on screen, 80..120 from the frame.
    expect(selectionGeometry([editor('head')], picked, frame())).toEqual({ top: 80, bottom: 120, left: 40 - 10 + 36, frameHeight: 500 });
  });

  it('uses the editor of the side that was picked', () => {
    const picked = { path: 'a', side: 'base' as const, startLine: 1, lineCount: 1 };
    const geometry = selectionGeometry([editor('base', 20), editor('head', 300)], picked, frame());
    expect(geometry?.left).toBe(20 - 10 + 36);
  });

  it('keeps lines past the end of the file inside it', () => {
    const picked = { path: 'a', side: 'head' as const, startLine: 9, lineCount: 20 };
    expect(selectionGeometry([editor('head')], picked, frame())?.bottom).toBe(100 + 200 - 60);
  });

  it('reads the removed lines of a unified view from the rows that are painted as picked', () => {
    const picked = { path: 'a', side: 'base' as const, startLine: 2, lineCount: 2 };
    const rows = [
      { top: 200, bottom: 220 },
      { top: 220, bottom: 240 },
    ];
    expect(selectionGeometry([editor('head')], picked, frame(rows))).toEqual({ top: 140, bottom: 180, left: 66, frameHeight: 500 });
  });

  it('has nothing for removed lines that are not drawn', () => {
    expect(selectionGeometry([editor('head')], { path: 'a', side: 'base', startLine: 2, lineCount: 1 }, frame())).toBeNull();
  });
});

describe('sameGeometry', () => {
  const geometry = { top: 10.2, bottom: 40, left: 30, frameHeight: 500 };

  it('is true for the same place to the pixel, and for two that are nothing', () => {
    expect(sameGeometry(geometry, { ...geometry, top: 10.4 })).toBe(true);
    expect(sameGeometry(null, null)).toBe(true);
  });

  it('is false when anything moved, or only one is there', () => {
    expect(sameGeometry(geometry, { ...geometry, top: 12 })).toBe(false);
    expect(sameGeometry(geometry, { ...geometry, frameHeight: 400 })).toBe(false);
    expect(sameGeometry(geometry, null)).toBe(false);
  });
});
