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

import { goToNextChunk, goToPreviousChunk, uncollapseUnchanged } from '@codemirror/merge';
import { openSearchPanel } from '@codemirror/search';
import { EditorView } from '@codemirror/view';
import { createPortal } from 'react-dom';

import type * as Wire from '@/lib/bindings';
import type { LineRange } from '@/lib/code/lineSelection';

import './discussions.css';
import {
  applyBlocks,
  buildDiffEditors,
  COLLAPSE,
  inEditorLines,
  locateLine,
  paintSelection,
  revealBlock,
  wrapping,
  wrapSlot,
  type BuiltDiffEditors,
  type DiffViewMemory,
  type InlineBlock,
} from './diffViewBuilder';
import { NotePreview } from './NotePreview';
import {
  changeNear,
  pickedToSelection,
  selectedRange,
  type LineCounts,
  type Picked,
  type Side,
} from '../model/anchors';
import { withFinalNewline } from '../model/changesToCm';
import { BlockHost, unfoldAround } from '../model/inlineBlocks';
import { placeFloating, type FloatingPlace } from '../model/selectionActions';
import { sameGeometry, selectionGeometry, type SelectionGeometry } from '../model/selectionSpan';
import { useReviewViewStore, type DiffMode, type LineSelection } from '../stores/reviewViewStore';

import type { DiffEdit } from '../model/headEditing';

export type { DiffEdit } from '../model/headEditing';
export type { DiffViewMemory, InlineBlock } from './diffViewBuilder';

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

/** The scrolling has been quiet this long: the floating bar comes back at the lines' new place. */
const SCROLL_SETTLE_MS = 140;
const NO_BLOCKS: readonly InlineBlock[] = [];
/** Where what floats goes when it has no lines to stand against yet. */
const DOCKED: FloatingPlace = { kind: 'dock' };
const NO_CONTAINERS: ReadonlyMap<string, HTMLElement> = new Map();
/** A page is the column's height less this, so the last few lines stay in view. */
const PAGE_OVERLAP_PX = 48;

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
  const builtRef = useRef<BuiltDiffEditors | null>(null);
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
    const built = buildDiffEditors({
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
      const saved = { key, scrollTop: built.scrollTop(), expanded: built.expanded.map((opened) => [...opened]) };
      left.current = saved;
      latest.current.onMemory?.(saved);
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
