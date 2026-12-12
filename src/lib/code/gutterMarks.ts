import { RangeSet, StateEffect, StateField, type EditorState, type Extension, type Text } from '@codemirror/state';
import { EditorView, GutterMarker, gutter } from '@codemirror/view';

import { icon, type IconNode } from './icons';

/** A mark in the gutter on the first line of something the file is annotated with. */
export interface GutterMark {
  id: string;
  /** The line it sits on, 1-based. Past the end of the document means the last line. */
  line: number;
  /** What it says: its hover and what a screen reader reads. */
  label: string;
  /** Drawn quieter, for an annotation that may no longer match its lines. */
  muted?: boolean;
  /** Whether what it marks is open under the line. */
  pressed?: boolean;
}

/** Sets the marks, replacing those there were. */
export const setGutterMarks = StateEffect.define<readonly GutterMark[]>();

const marksField = StateField.define<readonly GutterMark[]>({
  create: () => [],
  update(marks, transaction) {
    let next = marks;
    for (const effect of transaction.effects) {
      if (effect.is(setGutterMarks)) next = effect.value;
    }
    return next;
  },
});

/** The marks the editor shows now. */
export function gutterMarksOf(state: EditorState): readonly GutterMark[] {
  return state.field(marksField, false) ?? [];
}

/** Every mark on a line, drawn together. */
class MarksOnLine extends GutterMarker {
  constructor(
    private readonly marks: readonly GutterMark[],
    private readonly shape: IconNode,
  ) {
    super();
  }

  eq(other: GutterMarker): boolean {
    return other instanceof MarksOnLine
      && other.marks.length === this.marks.length
      && other.marks.every((mark, index) => {
        const mine = this.marks[index];
        return mine?.id === mark.id && mine.label === mark.label
          && mine.muted === mark.muted && mine.pressed === mark.pressed;
      });
  }

  toDOM(): HTMLElement {
    const group = document.createElement('span');
    group.className = 'cm-gutter-marks';
    for (const mark of this.marks) {
      const button = document.createElement('button');
      button.type = 'button';
      // Inside CodeMirror's gutters, which it hides from assistive technology: out of the Tab order too.
      button.tabIndex = -1;
      button.className = 'cm-gutter-mark';
      button.dataset.markId = mark.id;
      button.setAttribute('aria-label', mark.label);
      button.setAttribute('aria-pressed', String(Boolean(mark.pressed)));
      button.title = mark.label;
      if (mark.muted) button.dataset.muted = 'true';
      button.append(icon(this.shape, 12, 2));
      group.append(button);
    }
    return group;
  }
}

/** Holds the column's width while no line has a mark, so the text never shifts when one arrives. */
class Spacer extends GutterMarker {
  toDOM(): HTMLElement {
    const spacer = document.createElement('span');
    spacer.className = 'cm-gutter-mark';
    spacer.setAttribute('aria-hidden', 'true');
    return spacer;
  }
}

function markersOf(doc: Text, marks: readonly GutterMark[], shape: IconNode): RangeSet<GutterMarker> {
  const byLine = new Map<number, GutterMark[]>();
  for (const mark of marks) {
    const line = Math.min(Math.max(1, mark.line), doc.lines);
    byLine.set(line, [...(byLine.get(line) ?? []), mark]);
  }
  return RangeSet.of<GutterMarker>(
    [...byLine.entries()].map(([line, onLine]) => new MarksOnLine(onLine, shape).range(doc.line(line).from)),
    true,
  );
}

const theme = EditorView.baseTheme({
  // Wide enough for one mark; a line with several widens the column to hold them all, not to clip all but the first.
  '.cm-annotation-gutter': { minWidth: '22px', cursor: 'default' },
  '.cm-annotation-gutter .cm-gutterElement': { display: 'flex', alignItems: 'center', justifyContent: 'center' },
  '.cm-gutter-marks': { display: 'inline-flex', alignItems: 'center', gap: '1px' },
  '.cm-gutter-mark': {
    display: 'inline-flex',
    alignItems: 'center',
    justifyContent: 'center',
    width: '18px',
    height: '18px',
    padding: '0',
    border: 'none',
    borderRadius: '4px',
    background: 'transparent',
    color: 'hsl(var(--accent))',
    cursor: 'pointer',
  },
  '.cm-gutter-mark:hover': { backgroundColor: 'hsl(var(--accent) / 0.14)' },
  '.cm-gutter-mark[aria-pressed="true"]': { backgroundColor: 'hsl(var(--accent) / 0.2)' },
  '.cm-gutter-mark[data-muted="true"]': { color: 'hsl(var(--text-muted))' },
  '.cm-gutter-mark:focus-visible': { outline: '2px solid hsl(var(--ring))', outlineOffset: '-1px' },
});

export interface GutterMarksOptions {
  /** The mark a reader pressed, by its `id`. */
  onPress: (id: string) => void;
  /** What a mark looks like. */
  shape: IconNode;
}

/**
 * A narrow column of marks beside the line numbers: one button on the first
 * line of each annotation. The editor does not keep the annotations; the owner
 * sets them with `setGutterMarks`, and a press goes to `onPress`. Add it before
 * the line numbers to have the marks to their left.
 */
export function gutterMarks({ onPress, shape }: GutterMarksOptions): Extension {
  const spacer = new Spacer();
  return [
    marksField,
    theme,
    gutter({
      class: 'cm-annotation-gutter',
      markers: (view) => markersOf(view.state.doc, view.state.field(marksField), shape),
      initialSpacer: () => spacer,
      domEventHandlers: {
        click(_view, _line, event) {
          const pressed = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-mark-id]') : null;
          if (!pressed?.dataset.markId) return false;
          onPress(pressed.dataset.markId);
          return true;
        },
      },
    }),
  ];
}
