import { useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, type Ref } from 'react';

import {
  getChunks,
  getOriginalDoc,
  goToNextChunk,
  goToPreviousChunk,
  MergeView,
  uncollapseUnchanged,
  unifiedMergeView,
} from '@codemirror/merge';
import { openSearchPanel } from '@codemirror/search';
import { Compartment, EditorState, StateEffect, StateField, Text, type Extension } from '@codemirror/state';
import { EditorView, highlightActiveLine, ViewPlugin, type ViewUpdate } from '@codemirror/view';

import type * as Wire from '@/lib/bindings';
import { findPanel } from '@/lib/code/findPanel';
import { codeHighlighting } from '@/lib/code/highlight';
import { resolveLanguage } from '@/lib/code/languages';
import { fillLanguageSlot, languageSlot } from '@/lib/code/languageSlot';
import { lineSelection, selectedLines, setLineSelection, type LineRange } from '@/lib/code/lineSelection';
import { viewerTheme } from '@/lib/code/viewerTheme';

import {
  pickedToSelection,
  sameRange,
  selectedRange,
  type LineCounts,
  type Picked,
  type Side,
} from '../model/anchors';
import { makeOverride, withFinalNewline } from '../model/changesToCm';

import type { DiffMode, LineSelection } from '../stores/reviewViewStore';

/** What a column does for the keys that read its diff (design §12.8). */
export interface DiffViewHandle {
  /** Moves to the next (1) or previous (-1) change, wrapping at the ends; `false` when the diff has none. */
  goToChange: (direction: 1 | -1) => boolean;
  /** Scrolls the column a page down (1) or up (-1). */
  scrollPage: (direction: 1 | -1) => void;
  /** Opens the find bar over the column's code. */
  openSearch: () => void;
}

/**
 * What a column forgets when it scrolls out of the virtualized strip and gets
 * back by remounting (design §12.2): how far down it was, and which runs of
 * unchanged lines the reader had opened, by position in each editor. It is only
 * good for the diff it was taken from, which `key` names.
 */
export interface DiffViewMemory {
  key: string;
  scrollTop: number;
  expanded: number[][];
}

export interface DiffViewProps {
  path: string;
  /** The backend's language name for the file, for when the path alone does not say. */
  language: string | null;
  mode: DiffMode;
  wrap: boolean;
  /** The text of each version; `null` for the one an added or deleted file does not have. */
  base: string | null;
  head: string | null;
  diff: Wire.TextDiffDto;
  /** Each version's lines by the backend's count, for keeping a pick inside the file. */
  counts: LineCounts;
  /** Opens every run of unchanged lines, as the whole file. */
  wholeFile: boolean;
  /** The reader's pick: painted into this column's editors when it is in this file. */
  selection: LineSelection | null;
  onSelect: (selection: LineSelection | null) => void;
  /** Names the diff the memory below is good for. */
  memoryKey: string;
  memory?: DiffViewMemory | null;
  onMemory?: (memory: DiffViewMemory) => void;
  ref?: Ref<DiffViewHandle>;
}

const SELECTED = 'cm-review-selected';
const COLLAPSE = { margin: 3, minSize: 4 };
/** A page is the column's height less this, so the last few lines stay in view. */
const PAGE_OVERLAP_PX = 48;

const wrapSlot = new Compartment();
const wrapping = (wrap: boolean): Extension => (wrap ? EditorView.lineWrapping : []);

// Removed lines of a unified view -----------------------------------------------

/** Sets the removed lines picked (by line of the old text) in a unified view, or clears them. */
const setRemovedLines = StateEffect.define<LineRange | null>();

const removedLines = StateField.define<LineRange | null>({
  create: () => null,
  update(range, transaction) {
    let next = range;
    for (const effect of transaction.effects) if (effect.is(setRemovedLines)) next = effect.value;
    return next;
  },
});

/**
 * The rows of a removed chunk's widget, each with the line of the old text it
 * shows. The package draws a block of more than 2,000 lines as its first 1,000,
 * a "more lines" button and its last 1,000 (until the button is pressed), so
 * rows before the button count up from the chunk's first line and the rows
 * after it count down from its last. A row that does not show the line it comes
 * to (the package builds that gap wrongly for a chunk that is not at the top of
 * the file) is left out, and so is never picked.
 */
function removedRows(view: EditorView, widget: Element): Array<{ row: Element; line: number }> {
  const at = view.posAtDOM(widget);
  const chunk = getChunks(view.state)?.chunks.find((candidate) => candidate.fromB === at && candidate.fromA < candidate.toA);
  if (!chunk) return [];
  const original = getOriginalDoc(view.state);
  const first = original.lineAt(chunk.fromA).number;
  const last = original.lineAt(chunk.endA).number;
  const parts = Array.from(widget.querySelectorAll('.cm-deletedLine, .cm-collapsedLines'));
  const rows = parts.filter((part) => part.classList.contains('cm-deletedLine'));
  const gap = parts.findIndex((part) => part.classList.contains('cm-collapsedLines'));
  const before = gap < 0 ? rows.length : gap;
  return rows.flatMap((row, index) => {
    const line = index < before ? first + index : last - (rows.length - 1 - index);
    return line >= first && line <= last && original.line(line).text === row.textContent ? [{ row, line }] : [];
  });
}

/**
 * Picking removed lines in a unified view, where they are widgets between the
 * head's lines and have no line numbers: a click on one picks its line,
 * shift-click extends from the one picked, and a click on the one picked clears
 * it. Like the line-number gutter it only reports; the owner paints the pick
 * back with `setRemovedLines`. A drag across text is a copy, not a pick.
 */
function removedPicking(pick: (range: LineRange | null) => void): Extension {
  const plugin = ViewPlugin.fromClass(
    class {
      private readonly controller = new AbortController();

      constructor(private readonly view: EditorView) {
        view.contentDOM.addEventListener('click', (event) => this.click(event), { signal: this.controller.signal });
        this.schedulePaint();
      }

      update(update: ViewUpdate) {
        // Widgets are built as they scroll into view or a folded run opens, and the pick changes by effect.
        if (update.docChanged || update.viewportChanged || update.transactions.some((tr) => tr.effects.length > 0)) {
          this.schedulePaint();
        }
      }

      destroy() {
        this.controller.abort();
      }

      /** After the update, when the widgets it makes are in the page. */
      private schedulePaint() {
        this.view.requestMeasure({ key: this, read: () => null, write: () => this.paint() });
      }

      private paint() {
        const range = this.view.state.field(removedLines);
        for (const widget of this.view.contentDOM.querySelectorAll('.cm-deletedChunk')) {
          for (const { row, line } of removedRows(this.view, widget)) {
            row.classList.toggle(SELECTED, Boolean(range && line >= range.startLine && line <= range.endLine));
          }
        }
      }

      private click(event: MouseEvent) {
        const target = event.target instanceof Element ? event.target.closest('.cm-deletedLine') : null;
        const widget = target?.closest('.cm-deletedChunk');
        const text = this.view.contentDOM.ownerDocument.getSelection();
        if (!target || !widget || event.button !== 0 || (text && !text.isCollapsed)) return;
        const line = removedRows(this.view, widget).find(({ row }) => row === target)?.line;
        if (line === undefined) return;
        const current = this.view.state.field(removedLines);
        if (!event.shiftKey && current?.startLine === line && current.endLine === line) {
          pick(null);
          return;
        }
        const anchor = event.shiftKey && current ? current.startLine : line;
        pick({ startLine: Math.min(anchor, line), endLine: Math.max(anchor, line) });
      }
    },
  );
  return [removedLines, plugin];
}

// Building the editors ----------------------------------------------------------

/** A column's editors, in screen order, each with the version it shows. */
interface Built {
  editors: Array<{ view: EditorView; side: Side }>;
  /** The editor that `j`, `k`, paging and find act on: the head's. */
  primary: EditorView;
  /** Whether it is one unified editor, where the removed lines are widgets. */
  unified: boolean;
  /** The positions of unchanged runs the reader opened, in each editor. */
  expanded: Array<Set<number>>;
  /** The last place the primary editor was scrolled to, kept because its element may be gone by teardown. */
  scrollTop: () => number;
  /** Scrolls the primary editor, and counts it as the last place at once: its scroll event comes a frame later. */
  scrollTo: (px: number) => void;
  destroy: () => void;
}

interface BuildInput {
  host: HTMLElement;
  path: string;
  language: string | null;
  mode: DiffMode;
  wrap: boolean;
  base: string | null;
  head: string | null;
  diff: Wire.TextDiffDto;
  wholeFile: boolean;
  pick: (side: Side, range: LineRange | null) => void;
  pickRemoved: (range: LineRange | null) => void;
  /** Whether the editors are still wanted, for a grammar that arrives late. */
  wanted: () => boolean;
}

/** Keeps the two panes of a split view level: only the vertical scroll is shared. */
function keepLevel(a: HTMLElement, b: HTMLElement): () => void {
  const controller = new AbortController();
  const follow = (from: HTMLElement, to: HTMLElement) => () => {
    if (Math.abs(to.scrollTop - from.scrollTop) >= 1) to.scrollTop = from.scrollTop;
  };
  a.addEventListener('scroll', follow(a, b), { passive: true, signal: controller.signal });
  b.addEventListener('scroll', follow(b, a), { passive: true, signal: controller.signal });
  return () => controller.abort();
}

function build(input: BuildInput): Built {
  const { host, path, mode, wrap, base, head, diff, wholeFile } = input;
  const codeLanguage = resolveLanguage(path, input.language);
  const expanded: Array<Set<number>> = [];

  const extensions = (side: Side, label: string): Extension[] => {
    const opened = new Set<number>();
    expanded.push(opened);
    return [
      viewerTheme,
      codeHighlighting,
      languageSlot(codeLanguage),
      findPanel(),
      lineSelection({ onSelect: (range) => input.pick(side, range), className: SELECTED }),
      highlightActiveLine(),
      wrapSlot.of(wrapping(wrap)),
      // Lines are the backend's: split at `\n` only, so its offsets are the editor's.
      EditorState.lineSeparator.of('\n'),
      EditorState.readOnly.of(true),
      EditorView.editable.of(false),
      // Focusable, so find and the column keys reach it after a click.
      EditorView.contentAttributes.of({ 'aria-label': label, tabindex: '0' }),
      EditorView.updateListener.of((update) => {
        for (const transaction of update.transactions) {
          for (const effect of transaction.effects) if (effect.is(uncollapseUnchanged)) opened.add(effect.value);
        }
      }),
    ];
  };

  const finish = (editors: Built['editors'], primary: EditorView, unified: boolean, stop: () => void): Built => {
    let top = 0;
    const tracking = new AbortController();
    primary.scrollDOM.addEventListener(
      'scroll',
      () => {
        top = primary.scrollDOM.scrollTop;
      },
      { passive: true, signal: tracking.signal },
    );
    for (const { view } of editors) fillLanguageSlot(view, codeLanguage, input.wanted);
    return {
      editors,
      primary,
      unified,
      expanded,
      scrollTop: () => top,
      scrollTo: (px) => {
        top = px;
        primary.scrollDOM.scrollTop = px;
      },
      destroy: () => {
        tracking.abort();
        stop();
      },
    };
  };

  if (base !== null && head !== null && mode === 'split') {
    const merge = new MergeView({
      parent: host,
      a: { doc: base, extensions: extensions('base', `Old version of ${path}`) },
      b: { doc: head, extensions: extensions('head', `New version of ${path}`) },
      highlightChanges: true,
      gutter: true,
      ...(wholeFile ? {} : { collapseUnchanged: COLLAPSE }),
      diffConfig: { override: makeOverride(diff, base, head) },
    });
    const level = keepLevel(merge.a.scrollDOM, merge.b.scrollDOM);
    return finish(
      [
        { view: merge.a, side: 'base' },
        { view: merge.b, side: 'head' },
      ],
      merge.b,
      false,
      () => {
        level();
        merge.destroy();
      },
    );
  }

  if (base !== null && head !== null) {
    const view = new EditorView({
      parent: host,
      state: EditorState.create({
        doc: head,
        extensions: [
          extensions('head', `Contents of ${path}`),
          removedPicking(input.pickRemoved),
          unifiedMergeView({
            original: Text.of(base.split('\n')),
            highlightChanges: true,
            gutter: true,
            mergeControls: false,
            ...(wholeFile ? {} : { collapseUnchanged: COLLAPSE }),
            diffConfig: { override: makeOverride(diff, base, head) },
          }),
        ],
      }),
    });
    return finish([{ view, side: 'head' }], view, true, () => view.destroy());
  }

  // An added or deleted file: its one version, every line of it a change.
  const side: Side = head === null ? 'base' : 'head';
  const view = new EditorView({
    parent: host,
    state: EditorState.create({
      doc: head ?? base ?? '',
      extensions: [
        extensions(side, `Contents of ${path}`),
        EditorView.editorAttributes.of({ class: `cm-review-whole cm-review-whole-${side === 'head' ? 'added' : 'removed'}` }),
      ],
    }),
  });
  return finish([{ view, side }], view, false, () => view.destroy());
}

/** Shows the reader's pick in the editors it belongs in, and clears it from the others. */
function paintSelection(built: Built, path: string, selection: LineSelection | null): void {
  for (const { view, side } of built.editors) {
    const range = selectedRange(selection, path, side);
    if (!sameRange(range, selectedLines(view.state))) view.dispatch({ effects: setLineSelection.of(range) });
  }
  if (built.unified) {
    const removed = selectedRange(selection, path, 'base');
    if (!sameRange(removed, built.primary.state.field(removedLines))) {
      built.primary.dispatch({ effects: setRemovedLines.of(removed) });
    }
  }
}

/**
 * One file's change, in CodeMirror (design §12.3): the merge view, unified or
 * split, drawing the backend's diff; or the one version of an added or
 * deleted file. Read-only, with the language's colors, line numbers that pick
 * lines, find, and runs of unchanged lines folded away.
 *
 * The editors are built again only for another diff, mode or file, and a
 * column that scrolls out of the strip and back keeps its place through
 * `memory`. Wrap goes in through a compartment, and the pick is the owner's: an
 * editor reports it, and shows what the owner gives back.
 */
export function DiffView({
  path,
  language,
  mode,
  wrap,
  base,
  head,
  diff,
  counts,
  wholeFile,
  selection,
  onSelect,
  memoryKey,
  memory,
  onMemory,
  ref,
}: DiffViewProps) {
  const hostRef = useRef<HTMLDivElement>(null);
  const builtRef = useRef<Built | null>(null);
  // A merge view draws a last line without a line break as a changed line, not as the one before it that
  // gains a terminator; the backend counts the two alike, and so do the lines on screen.
  const shown = useMemo(
    () => (base !== null && head !== null ? { base: withFinalNewline(base), head: withFinalNewline(head) } : { base, head }),
    [base, head],
  );
  // What the editors' handlers and teardown read, kept current without rebuilding them.
  const latest = useRef({ onSelect, counts, selection, wrap, memoryKey, memory, onMemory });
  useLayoutEffect(() => {
    latest.current = { onSelect, counts, selection, wrap, memoryKey, memory, onMemory };
  });

  useLayoutEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    let wanted = true;
    const choose = (picked: Picked | null) =>
      latest.current.onSelect(picked && pickedToSelection(path, picked, latest.current.counts));
    const sided = shown.base === null || shown.head === null;
    const built = build({
      host,
      path,
      language,
      mode,
      wrap: latest.current.wrap,
      base: shown.base,
      head: shown.head,
      diff,
      wholeFile,
      pick: (side, range) => {
        if (!range) choose(null);
        else choose(mode === 'unified' && !sided ? { kind: 'unified', head: range, removed: null } : { kind: 'editor', side, range });
      },
      pickRemoved: (range) => choose(range ? { kind: 'unified', head: null, removed: range } : null),
      wanted: () => wanted,
    });
    builtRef.current = built;

    const { memory: kept, memoryKey: key } = latest.current;
    if (kept?.key === key) {
      built.editors.forEach(({ view }, index) => {
        const opened = kept.expanded[index] ?? [];
        if (opened.length > 0) view.dispatch({ effects: opened.map((position) => uncollapseUnchanged.of(position)) });
      });
      built.scrollTo(kept.scrollTop);
    }
    paintSelection(built, path, latest.current.selection);

    return () => {
      wanted = false;
      latest.current.onMemory?.({ key, scrollTop: built.scrollTop(), expanded: built.expanded.map((opened) => [...opened]) });
      built.destroy();
      builtRef.current = null;
    };
  }, [path, language, mode, shown.base, shown.head, diff, wholeFile]);

  useEffect(() => {
    for (const { view } of builtRef.current?.editors ?? []) view.dispatch({ effects: wrapSlot.reconfigure(wrapping(wrap)) });
  }, [wrap]);

  useEffect(() => {
    if (builtRef.current) paintSelection(builtRef.current, path, selection);
  }, [path, selection]);

  useImperativeHandle(ref, () => ({
    goToChange: (direction) => {
      const view = builtRef.current?.primary;
      return view ? (direction === 1 ? goToNextChunk : goToPreviousChunk)(view) : false;
    },
    scrollPage: (direction) => {
      const scroller = builtRef.current?.primary.scrollDOM;
      if (scroller) scroller.scrollTop += direction * Math.max(0, scroller.clientHeight - PAGE_OVERLAP_PX);
    },
    openSearch: () => {
      const view = builtRef.current?.primary;
      if (view) openSearchPanel(view);
    },
  }));

  return <div ref={hostRef} className={`review-diff review-diff--${mode} h-full min-h-0`} />;
}
