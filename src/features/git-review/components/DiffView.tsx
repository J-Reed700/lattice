import {
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type Ref,
} from 'react';

import { goToNextChunk, goToPreviousChunk, MergeView, uncollapseUnchanged, unifiedMergeView } from '@codemirror/merge';
import { openSearchPanel } from '@codemirror/search';
import { Compartment, EditorState, Text, type Extension } from '@codemirror/state';
import { EditorView, highlightActiveLine } from '@codemirror/view';
import { createPortal } from 'react-dom';

import type * as Wire from '@/lib/bindings';
import { findPanel } from '@/lib/code/findPanel';
import { codeHighlighting } from '@/lib/code/highlight';
import { resolveLanguage } from '@/lib/code/languages';
import { fillLanguageSlot, languageSlot } from '@/lib/code/languageSlot';
import { lineSelection, selectedLines, setLineSelection, type LineRange } from '@/lib/code/lineSelection';
import { viewerTheme } from '@/lib/code/viewerTheme';

import './discussions.css';
import { NotePreview } from './NotePreview';
import {
  changeNear,
  lastLineOf,
  pickedToSelection,
  placeBlocks,
  sameRange,
  selectedRange,
  type BlockAt,
  type LineCounts,
  type Picked,
  type PlacedBlock,
  type Side,
} from '../model/anchors';
import { makeOverride, withFinalNewline } from '../model/changesToCm';
import { headEditing, type DiffEdit, type HeadEditing } from '../model/headEditing';
import { blockPosition, BlockHost, inlineBlocks, setInlineBlocks, unfoldAround } from '../model/inlineBlocks';
import { lineOfOld, removedLines, removedPicking, SELECTED, setRemovedLines } from '../model/removedPicking';
import { placeFloating, type FloatingPlace } from '../model/selectionActions';
import { sameGeometry, selectionGeometry, type SelectionGeometry } from '../model/selectionSpan';
import { useReviewViewStore, type DiffMode, type LineSelection } from '../stores/reviewViewStore';

export type { DiffEdit } from '../model/headEditing';

/** What a column does for the keys that read its diff (design §12.8). */
export interface DiffViewHandle {
  /** Moves to the next (1) or previous (-1) change, wrapping at the ends; `false` when the diff has none. */
  goToChange: (direction: 1 | -1) => boolean;
  /** Scrolls the column a page down (1) or up (-1). */
  scrollPage: (direction: 1 | -1) => void;
  /** Opens the find bar over the column's code. */
  openSearch: () => void;
  /**
   * The change the reader is at, as lines to comment on: the one the cursor is in (where `j` and `k` left it),
   * else the next after it. `null` when the diff has no change.
   */
  currentChange: () => LineSelection | null;
  /** Scrolls lines of one version to the middle, opening the run of unchanged lines that holds them. */
  revealLines: (side: Side, startLine: number) => void;
  /** What the head's editor holds, as the file's text; `null` when this diff is not being edited. */
  text: () => string | null;
  /** Saves what the head's editor holds, as ⌘S does there; `false` when this diff is not being edited. */
  save: () => boolean;
}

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
  /** Blocks to draw between the lines, and a marker on each one's lines in the gutter. */
  blocks?: readonly InlineBlock[];
  /** A gutter marker was pressed: these blocks fold or unfold. */
  onToggleBlock?: (keys: readonly string[]) => void;
  /** The "+" beside a line was pressed: the lines to comment on, which are the pick if the line is in it. */
  onAdd?: (target: LineSelection) => void;
  /** A block to scroll to, once it is drawn. */
  reveal?: string | null;
  onRevealed?: (key: string) => void;
  /**
   * Something that floats against the picked lines without covering them (the action bar, the question box):
   * above them when there is room, else below, else docked at the corner. `room` is the height it needs.
   */
  floating?: { node: ReactNode; room: number } | null;
  /**
   * What makes the head's editor typeable (design §12.13), when the column is in Edit mode and the file can be
   * edited. The diff is then drawn live from what is typed, and the page's line numbers (blocks, picks) are
   * followed through the edits.
   */
  edit?: DiffEdit | null;
  ref?: Ref<DiffViewHandle>;
}

const COLLAPSE = { margin: 3, minSize: 4 };
/** The scrolling has been quiet this long: the floating bar comes back at the lines' new place. */
const SCROLL_SETTLE_MS = 140;
const NO_BLOCKS: readonly InlineBlock[] = [];
/** Where what floats goes when it has no lines to stand against yet. */
const DOCKED: FloatingPlace = { kind: 'dock' };
const NO_CONTAINERS: ReadonlyMap<string, HTMLElement> = new Map();
/** A page is the column's height less this, so the last few lines stay in view. */
const PAGE_OVERLAP_PX = 48;

const wrapSlot = new Compartment();
const wrapping = (wrap: boolean): Extension => (wrap ? EditorView.lineWrapping : []);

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
  /** Where the blocks between the lines are drawn, and what the reader does in their gutter. */
  blockHost: BlockHost;
  /** Whether the editors are still wanted, for a grammar that arrives late. */
  wanted: () => boolean;
  /** An editor scrolled (`true`) or changed its geometry (`false`): where the picked lines are on screen has moved. */
  moved: (scrolled: boolean) => void;
  /** What the head's editor is typed in through; `null` for a diff that is only read. */
  edit: DiffEdit | null;
}

/** An editor the reader cannot type in. */
const READ_ONLY: Extension = [EditorState.readOnly.of(true), EditorView.editable.of(false)];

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
      editing && side === 'head' ? editing.extension : READ_ONLY,
      // Focusable, so find and the column keys reach it after a click.
      EditorView.contentAttributes.of({ 'aria-label': label, tabindex: '0' }),
      EditorView.updateListener.of((update) => {
        for (const transaction of update.transactions) {
          for (const effect of transaction.effects) if (effect.is(uncollapseUnchanged)) opened.add(effect.value);
        }
        if (update.docChanged || update.geometryChanged || update.viewportChanged || update.heightChanged) input.moved(false);
      }),
      // Text picked with the pointer picks its lines, as the line numbers do.
      EditorView.domEventHandlers({
        mouseup: (_event, view) => {
          const { from, to, empty } = view.state.selection.main;
          if (empty) return false;
          const startLine = view.state.doc.lineAt(from).number;
          const endLine = view.state.doc.lineAt(to);
          // A drag that ends at the very start of a line has not picked that line.
          input.pick(side, { startLine, endLine: endLine.number > startLine && to === endLine.from ? endLine.number - 1 : endLine.number });
          return false;
        },
      }),
    ];
  };

  const finish = (
    editors: Built['editors'],
    primary: EditorView,
    unified: boolean,
    stop: () => void,
    fold: (whole: boolean) => void = () => undefined,
  ): Built => {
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
function inEditor(built: Built, view: EditorView, side: Side, range: LineRange | null): LineRange | null {
  return range && side === 'head' && built.editing ? built.editing.lens.rangeToEditor(view.state, range) : range;
}

/** A pick as the editor that holds it numbers its lines, for finding where they are on screen. */
function inEditorLines(built: Built, selection: LineSelection): LineSelection {
  if (selection.side !== 'head' || !built.editing) return selection;
  const { startLine, endLine } = built.editing.lens.rangeToEditor(built.primary.state, {
    startLine: selection.startLine,
    endLine: lastLineOf(selection),
  });
  return { ...selection, startLine, lineCount: endLine - startLine + 1 };
}

/** Shows the reader's pick in the editors it belongs in, and clears it from the others. */
function paintSelection(built: Built, path: string, selection: LineSelection | null): void {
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
function applyBlocks(
  built: Built,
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
function locateLine(built: Built, side: Side, line: number): { view: EditorView; line: number } | null {
  const own = built.editors.find((candidate) => candidate.side === side);
  if (own) return { view: own.view, line: side === 'head' && built.editing ? built.editing.lens.toEditor(own.view.state, line) : line };
  if (!built.unified || side !== 'base') return null;
  return { view: built.primary, line: lineOfOld(built.primary, line) };
}

/** Scrolls the editor that has the block to it; `false` while no editor has. */
function revealBlock(built: Built, key: string): boolean {
  for (const { view } of built.editors) {
    const at = blockPosition(view.state, key);
    if (at === null) continue;
    view.dispatch({ effects: EditorView.scrollIntoView(at, { y: 'center' }) });
    return true;
  }
  return false;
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
 *
 * With `edit` the head's editor is typed in (design §12.13), and the merge view
 * draws its diff from what is typed. The page keeps the head's lines in the
 * round's numbering (blocks, the pick, what the keys reach); the editor's
 * `EditLens` turns them into its own, which the reader's edits have moved.
 *
 * `blocks` are drawn between the lines, under the last line they are about:
 * the editor makes an element for each as it scrolls into view, and the
 * content is drawn into it through a portal, so it is ordinary React, with
 * the state and the context of the page.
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
  blocks = NO_BLOCKS,
  onToggleBlock,
  onAdd,
  reveal = null,
  onRevealed,
  floating = null,
  edit = null,
  ref,
}: DiffViewProps) {
  const frameRef = useRef<HTMLDivElement>(null);
  const hostRef = useRef<HTMLDivElement>(null);
  const builtRef = useRef<Built | null>(null);
  const codePx = useReviewViewStore((state) => state.codePx);
  // Where the picked lines are, for what floats against them; and whether they are moving, which hides it until they stop.
  const [span, setSpan] = useState<SelectionGeometry | null>(null);
  const [moving, setMoving] = useState(false);
  const settle = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const [preview, setPreview] = useState<{ text: string; rect: DOMRect } | null>(null);
  const dismissPreview = useCallback(() => setPreview(null), []);
  // Where each block's content is drawn: the elements the editors made, by the block's key.
  const [containers, setContainers] = useState<ReadonlyMap<string, HTMLElement>>(NO_CONTAINERS);
  // A merge view draws a last line without a line break as a changed line, not as the one before it that
  // gains a terminator; the backend counts the two alike, and so do the lines on screen.
  const shown = useMemo(
    () => (base !== null && head !== null ? { base: withFinalNewline(base), head: withFinalNewline(head) } : { base, head }),
    [base, head],
  );
  // What the editors' handlers and teardown read, kept current without rebuilding them.
  const latest = useRef({ onSelect, counts, selection, wrap, wholeFile, memoryKey, memory, onMemory, blocks, onToggleBlock, onAdd, onRevealed, edit });
  useLayoutEffect(() => {
    latest.current = { onSelect, counts, selection, wrap, wholeFile, memoryKey, memory, onMemory, blocks, onToggleBlock, onAdd, onRevealed, edit };
  });
  // Typing in the head is a build of the editors, not a change inside them; `revision` asks for another build from the owner's text.
  const editable = edit !== null;
  const revision = edit?.revision ?? 0;
  // What the last build of these editors left, for the next one: `memory` is only what the owner last handed down.
  const left = useRef<DiffViewMemory | null>(null);

  /** Reads where the picked lines are now; the same geometry is not stored again. */
  const measureSpan = useCallback(() => {
    const built = builtRef.current;
    const frame = frameRef.current;
    const picked = latest.current.selection;
    const next = built && frame && picked?.path === path ? selectionGeometry(built.editors, inEditorLines(built, picked), frame) : null;
    setSpan((current) => (sameGeometry(current, next) ? current : next));
  }, [path]);

  /** The picked lines moved on screen: a scroll hides what floats against them until it stops; a change of layout is read at once. */
  const moved = useCallback(
    (scrolled: boolean) => {
      if (latest.current.selection?.path !== path) return;
      if (!scrolled) {
        measureSpan();
        return;
      }
      setMoving(true);
      clearTimeout(settle.current);
      settle.current = setTimeout(() => {
        setMoving(false);
        measureSpan();
      }, SCROLL_SETTLE_MS);
    },
    [measureSpan, path],
  );
  useEffect(() => () => clearTimeout(settle.current), []);

  useLayoutEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    let wanted = true;
    const choose = (picked: Picked | null) =>
      latest.current.onSelect(picked && pickedToSelection(path, picked, latest.current.counts));
    const sided = shown.base === null || shown.head === null;
    // Lines the editors report are theirs; the page's are the round's, which the reader's typing has moved the head's from.
    const inRound = (side: Side, range: LineRange): LineRange => {
      const built = builtRef.current;
      return side === 'head' && built?.editing ? built.editing.lens.rangeToRound(built.primary.state, range) : range;
    };
    const blockHost = new BlockHost({
      onContainers: setContainers,
      onToggle: (keys) => latest.current.onToggleBlock?.(keys),
      onPreview: setPreview,
      onAdd: (side, at) => {
        const { counts: lines, selection: picked, onAdd: add } = latest.current;
        const line = inRound(side, { startLine: at, endLine: at }).startLine;
        if (!add || line < 1 || line > lines[side]) return;
        // A "+" on a line inside the pick comments on the whole pick.
        const range = selectedRange(picked, path, side);
        add(
          range && line >= range.startLine && line <= range.endLine
            ? { path, side, startLine: range.startLine, lineCount: range.endLine - range.startLine + 1 }
            : { path, side, startLine: line, lineCount: 1 },
        );
      },
    });
    const built = build({
      host,
      path,
      language,
      mode,
      wrap: latest.current.wrap,
      base: shown.base,
      head: shown.head,
      diff,
      wholeFile: latest.current.wholeFile,
      pick: (side, picked) => {
        if (!picked) {
          choose(null);
          return;
        }
        const range = inRound(side, picked);
        choose(mode === 'unified' && !sided ? { kind: 'unified', head: range, removed: null } : { kind: 'editor', side, range });
      },
      pickRemoved: (range) => choose(range ? { kind: 'unified', head: null, removed: range } : null),
      blockHost,
      wanted: () => wanted,
      moved,
      // The owner's functions are the latest render's, whenever the editor calls them.
      edit:
        editable && latest.current.edit
          ? {
              text: () => latest.current.edit?.text() ?? '',
              revision,
              onChange: (text) => latest.current.edit?.onChange(text),
              onSave: (text) => latest.current.edit?.onSave(text),
            }
          : null,
    });
    builtRef.current = built;

    const { memory: given, memoryKey: key } = latest.current;
    const kept = left.current?.key === key ? left.current : given?.key === key ? given : null;
    if (kept) {
      built.editors.forEach(({ view }, index) => {
        const opened = kept.expanded[index] ?? [];
        if (opened.length > 0) view.dispatch({ effects: opened.map((position) => uncollapseUnchanged.of(position)) });
      });
      built.scrollTo(kept.scrollTop);
    }
    paintSelection(built, path, latest.current.selection);
    applyBlocks(built, latest.current.blocks, diff, mode);
    measureSpan();

    return () => {
      wanted = false;
      const memory = { key, scrollTop: built.scrollTop(), expanded: built.expanded.map((opened) => [...opened]) };
      left.current = memory;
      latest.current.onMemory?.(memory);
      built.destroy();
      builtRef.current = null;
      setContainers(NO_CONTAINERS);
      setPreview(null);
    };
  }, [path, language, mode, shown.base, shown.head, diff, editable, revision, measureSpan, moved]);

  // Opening the unchanged lines, or folding them, keeps the editors: what is drawn in them and where the reader is stay.
  useLayoutEffect(() => {
    const built = builtRef.current;
    if (!built || built.wholeFile === wholeFile) return;
    built.setWholeFile(wholeFile);
    if (!wholeFile) applyBlocks(built, latest.current.blocks, diff, mode, true);
    measureSpan();
  }, [diff, measureSpan, mode, wholeFile]);

  // Before the frame is drawn, as the editors' own build is: a block the render adds or moves is placed in the
  // frame its content is drawn in, not the one after.
  useLayoutEffect(() => {
    if (builtRef.current) applyBlocks(builtRef.current, blocks, diff, mode);
  }, [blocks, diff, mode]);

  useEffect(() => {
    if (reveal !== null && builtRef.current && revealBlock(builtRef.current, reveal)) latest.current.onRevealed?.(reveal);
  }, [reveal, blocks]);

  useEffect(() => {
    for (const { view } of builtRef.current?.editors ?? []) view.dispatch({ effects: wrapSlot.reconfigure(wrapping(wrap)) });
  }, [wrap]);

  useEffect(() => {
    if (builtRef.current) paintSelection(builtRef.current, path, selection);
    measureSpan();
  }, [measureSpan, path, selection]);

  // How large the code is drawn is the reader's: the editors measure their lines again for the new size.
  useLayoutEffect(() => {
    hostRef.current?.style.setProperty('--review-code-px', `${codePx}px`);
    for (const { view } of builtRef.current?.editors ?? []) view.requestMeasure();
  }, [codePx]);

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
    currentChange: () => {
      const built = builtRef.current;
      if (!built) return null;
      const { primary, sided, editing } = built;
      const line = primary.state.doc.lineAt(primary.state.selection.main.head).number;
      // The change is the round's, found by the round's line.
      const change = changeNear(diff, editing ? editing.lens.toRound(primary.state, line) : line, sided ?? 'head');
      return change && { path, ...change };
    },
    revealLines: (side, startLine) => {
      const built = builtRef.current;
      if (!built) return;
      const found = locateLine(built, side, startLine);
      if (!found) return;
      const { view, line } = found;
      if (!built.wholeFile) {
        // The panes of a split view fold the same runs, so every editor is given: the one with the line, and the others with none.
        const given = built.editors.map((other) => ({ view: other.view, lines: other.view === view ? [line] : [] }));
        unfoldAround(given, COLLAPSE.margin, COLLAPSE.minSize);
      }
      const at = view.state.doc.line(Math.min(Math.max(line, 1), view.state.doc.lines)).from;
      view.dispatch({ effects: EditorView.scrollIntoView(at, { y: 'center' }) });
    },
    text: () => builtRef.current?.editing?.text() ?? null,
    save: () => {
      const editing = builtRef.current?.editing;
      editing?.save();
      return editing !== null && editing !== undefined;
    },
  }));

  const place: FloatingPlace | null = floating ? (span ? placeFloating(span, span.frameHeight, floating.room) : DOCKED) : null;
  const floatingStyle =
    place?.kind === 'above'
      ? { left: Math.max(8, span?.left ?? 8), bottom: place.offset }
      : place?.kind === 'below'
        ? { left: Math.max(8, span?.left ?? 8), top: place.offset }
        : { right: 12, top: 8 };

  return (
    <>
      <div ref={frameRef} className="review-diff-frame">
        <div ref={hostRef} className={`review-diff review-diff--${mode} h-full min-h-0`} />
        {floating && place && (
          <div
            className="review-floating"
            data-place={place.kind}
            data-moving={moving || undefined}
            hidden={place.kind === 'hidden'}
            style={floatingStyle}
          >
            {floating.node}
          </div>
        )}
      </div>
      {blocks.map((block) => {
        const container = containers.get(block.key);
        return container ? createPortal(block.content, container, block.key) : null;
      })}
      {preview && <NotePreview text={preview.text} rect={preview.rect} onDismiss={dismissPreview} />}
    </>
  );
}
