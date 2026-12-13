import type { ReactNode } from 'react';

import { MergeView, uncollapseUnchanged, unifiedMergeView } from '@codemirror/merge';
import { Compartment, EditorState, Text, type Extension } from '@codemirror/state';
import { EditorView, highlightActiveLine } from '@codemirror/view';

import { readOnlyExtension } from '@/features/file-edit';
import type * as Wire from '@/lib/bindings';
import { findPanel } from '@/lib/code/findPanel';
import { codeHighlighting } from '@/lib/code/highlight';
import { resolveLanguage } from '@/lib/code/languages';
import { fillLanguageSlot, languageSlot } from '@/lib/code/languageSlot';
import { lineSelection, selectedLines, setLineSelection, type LineRange } from '@/lib/code/lineSelection';
import { viewerTheme } from '@/lib/code/viewerTheme';

import {
  lastLineOf,
  placeBlocks,
  sameRange,
  selectedRange,
  type BlockAt,
  type PlacedBlock,
  type Side,
} from '../model/anchors';
import { makeOverride } from '../model/changesToCm';
import { headEditing, type DiffEdit, type HeadEditing } from '../model/headEditing';
import { blockPosition, BlockHost, inlineBlocks, setInlineBlocks, unfoldAround } from '../model/inlineBlocks';
import { lineOfOld, removedLines, removedPicking, SELECTED, setRemovedLines } from '../model/removedPicking';
import { textPicking } from '../model/textPicking';

import type { DiffMode, LineSelection } from '../stores/reviewViewStore';

/** A block between the lines (design §12.4): a discussion's thread, or the composer, drawn under its last line. */
export interface InlineBlock extends BlockAt {
  /** Drawn into the block's place in the editor, as React content: it keeps its state and its context. */
  content: ReactNode;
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

export const COLLAPSE = { margin: 3, minSize: 4 };
export const wrapSlot = new Compartment();
export const wrapping = (wrap: boolean): Extension => (wrap ? EditorView.lineWrapping : []);

/** A column's editors, in screen order, each with the version it shows. */
export interface BuiltDiffEditors {
  editors: Array<{ view: EditorView; side: Side }>;
  /** The editor that `j`, `k`, paging and find act on: the head's. */
  primary: EditorView;
  /** Whether it is one unified editor, where the removed lines are widgets. */
  unified: boolean;
  /** The positions of unchanged runs the reader opened, in each editor. */
  expanded: Array<Set<number>>;
  /** The version an added or deleted file shows; `null` when both are shown. */
  sided: Side | null;
  /** Every run of unchanged lines is open, so there is none to open for a block. Changed in place by `setWholeFile`. */
  wholeFile: boolean;
  /**
   * Opens every run of unchanged lines, or folds them again, without building the editors again: what is drawn
   * into them (a comment being written, a tangent's conversation) and where the reader is must survive it.
   * An added or deleted file has no runs to fold.
   */
  setWholeFile: (whole: boolean) => void;
  host: BlockHost;
  /** What each editor was last given, so a block whose content alone changed does not touch the editor. */
  signatures: Map<EditorView, string>;
  /** The last place the primary editor was scrolled to, kept because its element may be gone by teardown. */
  scrollTop: () => number;
  /** Scrolls the primary editor, and counts it as the last place at once: its scroll event comes a frame later. */
  scrollTo: (px: number) => void;
  /** The head's editor, when the reader may type in it: the lens between the round's lines and the editor's. */
  editing: HeadEditing | null;
  destroy: () => void;
}

export interface BuildDiffEditorsInput {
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
  /** Where the blocks between the lines are drawn, and what the reader does in their gutter. */
  blockHost: BlockHost;
  /** Whether the editors are still wanted, for a grammar that arrives late. */
  wanted: () => boolean;
  /** An editor scrolled (`true`) or changed its geometry (`false`): where the picked lines are on screen has moved. */
  moved: (scrolled: boolean) => void;
  /** What the head's editor is typed in through; `null` for a diff that is only read. */
  edit: DiffEdit | null;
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

export function buildDiffEditors(input: BuildDiffEditorsInput): BuiltDiffEditors {
  const { host, path, mode, wrap, base, head, diff, wholeFile } = input;
  const codeLanguage = resolveLanguage(path, input.language);
  const expanded: Array<Set<number>> = [];
  // Only the head can be typed in, and only where there is a head: the round's text is what its lines are numbered by.
  const editing = input.edit && head !== null ? headEditing(head, input.edit, base !== null) : null;

  const extensions = (side: Side, label: string): Extension[] => {
    const opened = new Set<number>();
    expanded.push(opened);
    return [
      // First, so its gutter is the one nearest the edge.
      inlineBlocks(side, input.blockHost),
      viewerTheme,
      codeHighlighting,
      languageSlot(codeLanguage),
      findPanel(),
      lineSelection({ onSelect: (range) => input.pick(side, range), className: SELECTED }),
      highlightActiveLine(),
      wrapSlot.of(wrapping(wrap)),
      // Lines are the backend's: split at `\n` only, so its offsets are the editor's.
      EditorState.lineSeparator.of('\n'),
      editing && side === 'head' ? editing.extension : readOnlyExtension,
      // Focusable, so find and the column keys reach it after a click.
      EditorView.contentAttributes.of({ 'aria-label': label, tabindex: '0' }),
      EditorView.updateListener.of((update) => {
        for (const transaction of update.transactions) {
          for (const effect of transaction.effects) if (effect.is(uncollapseUnchanged)) opened.add(effect.value);
        }
        if (update.docChanged || update.geometryChanged || update.viewportChanged || update.heightChanged) input.moved(false);
      }),
      textPicking((range) => input.pick(side, range)),
    ];
  };

  const finish = (
    editors: BuiltDiffEditors['editors'],
    primary: EditorView,
    unified: boolean,
    stop: () => void,
    fold: (whole: boolean) => void = () => undefined,
  ): BuiltDiffEditors => {
    let top = 0;
    const tracking = new AbortController();
    primary.scrollDOM.addEventListener(
      'scroll',
      () => {
        top = primary.scrollDOM.scrollTop;
      },
      { passive: true, signal: tracking.signal },
    );
    const scrolled = () => input.moved(true);
    for (const { view } of editors) {
      view.scrollDOM.addEventListener('scroll', scrolled, { passive: true, signal: tracking.signal });
    }
    for (const { view } of editors) fillLanguageSlot(view, codeLanguage, input.wanted);
    return {
      editors,
      primary,
      unified,
      expanded,
      sided: base !== null && head !== null ? null : head === null ? 'base' : 'head',
      wholeFile,
      setWholeFile(whole) {
        if (this.wholeFile === whole) return;
        this.wholeFile = whole;
        fold(whole);
        // The runs the reader had opened were of the folds that are gone; folded again, every run is folded.
        for (const opened of expanded) opened.clear();
      },
      host: input.blockHost,
      signatures: new Map(),
      scrollTop: () => top,
      scrollTo: (px) => {
        top = px;
        primary.scrollDOM.scrollTop = px;
      },
      editing,
      destroy: () => {
        tracking.abort();
        stop();
        input.blockHost.destroy();
      },
    };
  };

  if (base !== null && head !== null && mode === 'split') {
    const merge = new MergeView({
      parent: host,
      a: { doc: base, extensions: extensions('base', `Old version of ${path}`) },
      b: { doc: editing?.doc ?? head, extensions: extensions('head', `New version of ${path}`) },
      highlightChanges: true,
      gutter: true,
      ...(wholeFile ? {} : { collapseUnchanged: COLLAPSE }),
      diffConfig: { override: makeOverride(diff, base, head, editing !== null) },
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
      (whole) => merge.reconfigure({ collapseUnchanged: whole ? undefined : COLLAPSE }),
    );
  }

  if (base !== null && head !== null) {
    const original = Text.of(base.split('\n'));
    const diffConfig = { override: makeOverride(diff, base, head, editing !== null) };
    // The merge view's own extensions are one compartment: the package folds the runs where it is made, so opening them
    // again, or folding them, is made by giving the compartment a merge view of the other kind. The fields it keeps
    // (the chunks, the original text) are made afresh from the same text, so what is shown is the same.
    const merging = new Compartment();
    const merged = (whole: boolean): Extension =>
      unifiedMergeView({
        original,
        highlightChanges: true,
        gutter: true,
        mergeControls: false,
        ...(whole ? {} : { collapseUnchanged: COLLAPSE }),
        diffConfig,
      });
    const view = new EditorView({
      parent: host,
      state: EditorState.create({
        doc: editing?.doc ?? head,
        extensions: [extensions('head', `Contents of ${path}`), removedPicking(input.pickRemoved), merging.of(merged(wholeFile))],
      }),
    });
    return finish([{ view, side: 'head' }], view, true, () => view.destroy(), (whole) =>
      view.dispatch({ effects: merging.reconfigure(merged(whole)) }),
    );
  }

  // An added or deleted file: its one version, every line of it a change.
  const side: Side = head === null ? 'base' : 'head';
  const view = new EditorView({
    parent: host,
    state: EditorState.create({
      doc: editing?.doc ?? head ?? base ?? '',
      extensions: [
        extensions(side, `Contents of ${path}`),
        EditorView.editorAttributes.of({ class: `cm-review-whole cm-review-whole-${side === 'head' ? 'added' : 'removed'}` }),
      ],
    }),
  });
  return finish([{ view, side }], view, false, () => view.destroy());
}

/**
 * Lines of the round's head as the head's editor numbers them, which is the same until the reader has typed in it.
 * The page keeps every line number of the head in the round's terms; only the editor's own are another.
 */
function inEditor(built: BuiltDiffEditors, view: EditorView, side: Side, range: LineRange | null): LineRange | null {
  return range && side === 'head' && built.editing ? built.editing.lens.rangeToEditor(view.state, range) : range;
}

/** A pick as the editor that holds it numbers its lines, for finding where they are on screen. */
export function inEditorLines(built: BuiltDiffEditors, selection: LineSelection): LineSelection {
  if (selection.side !== 'head' || !built.editing) return selection;
  const { startLine, endLine } = built.editing.lens.rangeToEditor(built.primary.state, {
    startLine: selection.startLine,
    endLine: lastLineOf(selection),
  });
  return { ...selection, startLine, lineCount: endLine - startLine + 1 };
}

/** Shows the reader's pick in the editors it belongs in, and clears it from the others. */
export function paintSelection(built: BuiltDiffEditors, path: string, selection: LineSelection | null): void {
  for (const { view, side } of built.editors) {
    const range = inEditor(built, view, side, selectedRange(selection, path, side));
    if (!sameRange(range, selectedLines(view.state))) view.dispatch({ effects: setLineSelection.of(range) });
  }
  if (built.unified) {
    const removed = selectedRange(selection, path, 'base');
    if (!sameRange(removed, built.primary.state.field(removedLines))) {
      built.primary.dispatch({ effects: setRemovedLines.of(removed) });
    }
  }
}

/** What an editor is given of its blocks, as a line of text: two lists with the same one need no new dispatch. */
const signatureOf = (blocks: readonly PlacedBlock[]): string =>
  blocks
    .map((block) =>
      [
        block.key,
        block.line,
        block.above,
        block.ghost,
        block.marks.join(','),
        block.note ? `${block.note.tone}/${block.note.count}/${block.note.folded}/${block.note.label}/${block.note.preview ?? ''}` : '',
      ].join(':'),
    )
    .join('|');

/**
 * Gives the editors the blocks that go in each (design §12.4), and opens the folded runs of unchanged lines
 * that hold any of their lines. An editor whose blocks are the same as last time is left alone.
 */
export function applyBlocks(
  built: BuiltDiffEditors,
  blocks: readonly InlineBlock[],
  diff: Wire.TextDiffDto,
  mode: DiffMode,
  /** The runs were folded again: the blocks are opened up, though the editors were given them before. */
  refold = false,
): void {
  const placed = placeBlocks(blocks, { diff, mode, sided: built.sided });
  // The blocks are placed by the round's lines, which the head's editor numbers otherwise once it has been typed in.
  const held = (view: EditorView, side: Side): PlacedBlock[] =>
    side === 'head' && built.editing ? built.editing.lens.blocks(view.state, placed[side]) : placed[side];
  let changed = false;
  for (const { view, side } of built.editors) {
    const signature = signatureOf(placed[side]);
    if (built.signatures.get(view) === signature) continue;
    built.signatures.set(view, signature);
    view.dispatch({ effects: setInlineBlocks.of(held(view, side)) });
    changed = true;
  }
  if ((!changed && !refold) || built.wholeFile) return;
  unfoldAround(
    built.editors.map(({ view, side }) => ({
      view,
      lines: held(view, side)
        .filter((block) => !block.ghost)
        .flatMap((block) => [block.line, ...block.marks.slice(0, 1)]),
    })),
    COLLAPSE.margin,
    COLLAPSE.minSize,
  );
}

/**
 * The editor that shows a line of one version, and the line in it as that editor numbers it. A split view has an
 * editor for each version; a unified one has the head's alone, which shows the old text's lines among its own. The
 * line is the round's: the head's editor numbers its lines otherwise once the reader has typed in it.
 */
export function locateLine(built: BuiltDiffEditors, side: Side, line: number): { view: EditorView; line: number } | null {
  const own = built.editors.find((candidate) => candidate.side === side);
  if (own) return { view: own.view, line: side === 'head' && built.editing ? built.editing.lens.toEditor(own.view.state, line) : line };
  if (!built.unified || side !== 'base') return null;
  return { view: built.primary, line: lineOfOld(built.primary, line) };
}

/** Scrolls the editor that has the block to it; `false` while no editor has. */
export function revealBlock(built: BuiltDiffEditors, key: string): boolean {
  for (const { view } of built.editors) {
    const at = blockPosition(view.state, key);
    if (at === null) continue;
    view.dispatch({ effects: EditorView.scrollIntoView(at, { y: 'center' }) });
    return true;
  }
  return false;
}
