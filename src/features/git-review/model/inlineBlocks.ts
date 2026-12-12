/**
 * Blocks between the lines of a diff, in CodeMirror (design §12.4): a
 * discussion's thread, or the composer, drawn as a block widget under its last
 * line, with a marker on its lines in a gutter of its own and a "+" that shows
 * on the line the pointer is over.
 *
 * What goes in a block is React's. A block here is an empty element the editor
 * makes and unmakes as the line scrolls into view and out; the owner (the
 * diff view) draws the content into it through a portal, and is told through
 * `BlockHost` when an element comes and goes. The editor knows where each block
 * goes (`PlacedBlock`, from `placeBlocks`), how tall it is once drawn, and
 * nothing else about it.
 *
 * Two things the merge package does not do for a block it did not draw:
 * - It levels the two panes of a split view where a change starts and ends,
 *   not along an unchanged run, so a block under an unchanged line would
 *   push that pane's lines down against the other's. `placeBlocks` gives the
 *   other pane a stand-in (`ghost`), which this makes as tall as the block.
 * - It folds long runs of unchanged lines, and a block inside one would be
 *   hidden. `unfoldAround` opens the runs that hold a block's lines.
 */

import { getChunks, uncollapseUnchanged } from '@codemirror/merge';
import {
  Facet,
  RangeSet,
  StateEffect,
  StateField,
  type EditorState,
  type Extension,
  type Range,
  type Transaction,
} from '@codemirror/state';
import {
  Decoration,
  EditorView,
  gutter,
  GutterMarker,
  ViewPlugin,
  WidgetType,
  type DecorationSet,
  type ViewUpdate,
} from '@codemirror/view';

import type { NoteInfo, PlacedBlock, Side } from './anchors';

/** What a block is taken to weigh until it has been drawn and measured. */
const ESTIMATED_PX = 96;

/** What the owner of the editors does when a block's element comes or goes, or the reader works in the gutter. */
export interface BlockHostHandlers {
  /** The elements blocks are drawn into now, by key: the owner draws each block's content into its element. */
  onContainers: (containers: ReadonlyMap<string, HTMLElement>) => void;
  /** A gutter marker was pressed: these discussions fold or unfold. */
  onToggle: (keys: readonly string[]) => void;
  /** The "+" beside a line was pressed. */
  onAdd: (side: Side, line: number) => void;
  /** The pointer is over a marker (`text` is what it says of its block, `rect` where the marker is) or has left it (`null`). */
  onPreview?: (preview: { text: string; rect: DOMRect } | null) => void;
}

/**
 * The editors' link to the owner: where blocks are drawn, how tall they came
 * out, and the reader's presses in the gutter. One per diff view, shared by
 * its editors, so a block in one pane and its stand-in in the other can be
 * kept as tall as each other.
 */
export class BlockHost {
  /** The elements a block's content is drawn into, by key. */
  readonly containers = new Map<string, HTMLElement>();
  private readonly ghosts = new Map<string, Set<HTMLElement>>();
  private readonly heights = new Map<string, number>();
  private readonly observers = new Map<HTMLElement, ResizeObserver>();
  private readonly views = new Set<EditorView>();

  constructor(readonly handlers: BlockHostHandlers) {}

  attach(view: EditorView): void {
    this.views.add(view);
  }

  detach(view: EditorView): void {
    this.views.delete(view);
  }

  /** A block's height once it was drawn, if it has been. */
  height(key: string): number | undefined {
    return this.heights.get(key);
  }

  mount(key: string, dom: HTMLElement): void {
    this.containers.set(key, dom);
    this.watch(key, dom);
    this.handlers.onContainers(new Map(this.containers));
  }

  unmount(key: string, dom: HTMLElement): void {
    this.unwatch(dom);
    // A block made again under the same key may have mounted before the old one went.
    if (this.containers.get(key) !== dom) return;
    this.containers.delete(key);
    this.handlers.onContainers(new Map(this.containers));
  }

  mountGhost(key: string, dom: HTMLElement): void {
    const set = this.ghosts.get(key) ?? new Set<HTMLElement>();
    set.add(dom);
    this.ghosts.set(key, set);
  }

  unmountGhost(key: string, dom: HTMLElement): void {
    this.ghosts.get(key)?.delete(dom);
  }

  /** Lets go of every element it watches. */
  destroy(): void {
    for (const observer of this.observers.values()) observer.disconnect();
    this.observers.clear();
    this.containers.clear();
    this.ghosts.clear();
    this.views.clear();
  }

  /** A block drawn into `dom` can change height whenever its content does, which the editor must be told. */
  private watch(key: string, dom: HTMLElement): void {
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(() => this.measured(key, dom));
    observer.observe(dom);
    this.observers.set(dom, observer);
  }

  private unwatch(dom: HTMLElement): void {
    this.observers.get(dom)?.disconnect();
    this.observers.delete(dom);
  }

  private measured(key: string, dom: HTMLElement): void {
    const height = dom.offsetHeight;
    if (height === this.heights.get(key)) return;
    this.heights.set(key, height);
    for (const ghost of this.ghosts.get(key) ?? []) ghost.style.height = `${height}px`;
    for (const view of this.views) view.requestMeasure();
  }
}

const hostFacet = Facet.define<BlockHost, BlockHost | null>({ combine: (hosts) => hosts[0] ?? null });

// The blocks themselves -------------------------------------------------------

class BlockWidget extends WidgetType {
  constructor(
    readonly key: string,
    readonly ghost: boolean,
    private readonly host: BlockHost,
  ) {
    super();
  }

  eq(other: WidgetType): boolean {
    return other instanceof BlockWidget && other.key === this.key && other.ghost === this.ghost;
  }

  get estimatedHeight(): number {
    return this.host.height(this.key) ?? ESTIMATED_PX;
  }

  toDOM(): HTMLElement {
    const dom = document.createElement('div');
    if (this.ghost) {
      dom.dataset.reviewGhost = this.key;
      dom.className = 'cm-review-ghost';
      dom.setAttribute('aria-hidden', 'true');
      dom.style.height = `${this.host.height(this.key) ?? ESTIMATED_PX}px`;
      this.host.mountGhost(this.key, dom);
    } else {
      dom.dataset.reviewBlock = this.key;
      dom.className = 'cm-review-block';
      this.host.mount(this.key, dom);
    }
    return dom;
  }

  destroy(dom: HTMLElement): void {
    if (this.ghost) this.host.unmountGhost(this.key, dom);
    else this.host.unmount(this.key, dom);
  }

  /** Everything inside a block is the owner's: the editor does not take its clicks and keys for its own. */
  ignoreEvent(): boolean {
    return true;
  }
}

/** One marker in the gutter: a discussion, or several that share a line. */
interface NoteEntry {
  key: string;
  note: NoteInfo;
  /** The first line of its discussion's lines, which carries the count. */
  first: boolean;
}

const sameNote = (a: NoteInfo, b: NoteInfo): boolean =>
  a.tone === b.tone && a.label === b.label && a.count === b.count && a.folded === b.folded && a.preview === b.preview;

class NoteMark extends GutterMarker {
  constructor(readonly entries: readonly NoteEntry[]) {
    super();
  }

  eq(other: GutterMarker): boolean {
    return (
      other instanceof NoteMark &&
      other.entries.length === this.entries.length &&
      other.entries.every((entry, index) => {
        const mine = this.entries[index];
        return mine?.key === entry.key && mine.first === entry.first && sameNote(mine.note, entry.note);
      })
    );
  }

  toDOM(): Node {
    const [lead] = this.entries;
    const dom = document.createElement('button');
    dom.type = 'button';
    dom.className = `cm-review-note cm-review-note--${lead?.note.tone ?? 'open'}${lead?.first ? ' cm-review-note--first' : ''}`;
    dom.dataset.notes = this.entries.map((entry) => entry.key).join(' ');
    const previews = this.entries.flatMap((entry) => (entry.note.preview ? [entry.note.preview] : []));
    if (previews.length > 0) dom.dataset.preview = previews.join('\n');
    dom.setAttribute(
      'aria-label',
      this.entries.length === 1 && lead ? lead.note.label : `${this.entries.length} discussions on this line`,
    );
    dom.setAttribute('aria-expanded', String(this.entries.some((entry) => !entry.note.folded)));
    if (lead?.first) dom.textContent = String(this.entries.reduce((sum, entry) => sum + entry.note.count, 0));
    return dom;
  }
}

/** Gives the gutter its width before any line has a marker, so it does not jump when the first one comes. */
class NoteSpacer extends GutterMarker {
  toDOM(): Node {
    const dom = document.createElement('span');
    dom.className = 'cm-review-note-spacer';
    return dom;
  }
}

interface Placed {
  blocks: readonly PlacedBlock[];
  decorations: DecorationSet;
  notes: RangeSet<GutterMarker>;
  /** Where each block (not its stand-in) sits in the document. */
  positions: ReadonlyMap<string, number>;
}

/** Sets the blocks of one editor: those `placeBlocks` put in it. */
export const setInlineBlocks = StateEffect.define<readonly PlacedBlock[]>();

function place(state: EditorState, blocks: readonly PlacedBlock[]): Placed {
  const host = state.facet(hostFacet);
  const { doc } = state;
  const widgets: Array<Range<Decoration>> = [];
  const positions = new Map<string, number>();
  const noted = new Map<number, NoteEntry[]>();
  if (host) {
    for (const block of blocks) {
      const line = doc.line(Math.min(Math.max(block.line, 1), doc.lines));
      const at = block.above ? line.from : line.to;
      // Removed lines are a widget above the line after them (side -1): a block goes after that widget, and
      // below the line it follows otherwise. Blocks at one place keep the order they were given in.
      widgets.push(
        Decoration.widget({ widget: new BlockWidget(block.key, block.ghost, host), block: true, side: block.above ? 0 : 1 }).range(at),
      );
      if (!block.ghost) positions.set(block.key, at);
      if (!block.note) continue;
      for (const mark of block.marks) {
        if (mark < 1 || mark > doc.lines) continue;
        const entries = noted.get(mark) ?? [];
        entries.push({ key: block.key, note: block.note, first: mark === block.marks[0] });
        noted.set(mark, entries);
      }
    }
  }
  const marks = [...noted].map(([line, entries]) => new NoteMark(entries).range(doc.line(line).from));
  return { blocks, decorations: Decoration.set(widgets, true), notes: RangeSet.of<GutterMarker>(marks, true), positions };
}

/**
 * The blocks after the text moved under them (the reader is editing it): each stays under the line it was under,
 * wherever the edit left that line. A line is followed by where it starts, so text typed at the end of it stays
 * with it and a line inserted above pushes it, and its block, down.
 */
function followEdit(blocks: readonly PlacedBlock[], transaction: Transaction): PlacedBlock[] {
  const before = transaction.startState.doc;
  const after = transaction.newDoc;
  const move = (line: number): number =>
    after.lineAt(transaction.changes.mapPos(before.line(Math.min(Math.max(line, 1), before.lines)).from, 1)).number;
  return blocks.map((block) => ({ ...block, line: move(block.line), marks: block.marks.map(move) }));
}

const placedField = StateField.define<Placed>({
  create: (state) => place(state, []),
  update(placed, transaction) {
    for (const effect of transaction.effects) {
      if (effect.is(setInlineBlocks)) return place(transaction.state, effect.value);
    }
    return transaction.docChanged ? place(transaction.state, followEdit(placed.blocks, transaction)) : placed;
  },
  provide: (field) => EditorView.decorations.from(field, (placed) => placed.decorations),
});

/** Where a block sits in the editor's document, or `null` when this editor has no such block. */
export function blockPosition(state: EditorState, key: string): number | null {
  return state.field(placedField, false)?.positions.get(key) ?? null;
}

/**
 * Sizes blocks to what the editor shows: a block is as wide as the visible part of the code and stays at
 * the left as the code scrolls sideways, instead of being as wide as the longest line.
 */
function paneWidth(host: BlockHost): Extension {
  return ViewPlugin.fromClass(
    class {
      constructor(private readonly view: EditorView) {
        host.attach(view);
        this.schedule();
      }

      update(update: ViewUpdate) {
        if (update.geometryChanged || update.viewportChanged) this.schedule();
      }

      destroy() {
        host.detach(this.view);
      }

      private schedule() {
        this.view.requestMeasure({
          key: this,
          read: (view) => ({
            pane: view.scrollDOM.clientWidth,
            gutters: view.dom.querySelector<HTMLElement>('.cm-gutters')?.offsetWidth ?? 0,
          }),
          write: ({ pane, gutters }, view) => {
            // No layout (a test's DOM) measures nothing, which would collapse the blocks.
            if (pane <= 0) return;
            view.dom.style.setProperty('--review-gutter-width', `${gutters}px`);
            view.dom.style.setProperty('--review-pane-width', `${Math.max(0, pane - gutters)}px`);
          },
        });
      }
    },
  );
}

/**
 * The blocks of one editor, and the gutter that marks their lines. `side` is the version the editor shows: it is what
 * a press on a line's "+" reports.
 */
export function inlineBlocks(side: Side, host: BlockHost): Extension {
  const spacer = new NoteSpacer();
  return [
    hostFacet.of(host),
    placedField,
    paneWidth(host),
    gutter({
      class: 'cm-review-notes',
      // The "+" is drawn on the line the pointer is over, so every line has an element to be over.
      renderEmptyElements: true,
      markers: (view) => view.state.field(placedField).notes,
      initialSpacer: () => spacer,
      domEventHandlers: {
        // What a marker says of its block, shown beside it while the pointer is on it.
        mouseover(_view, _line, event) {
          const marker = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-preview]') : null;
          if (marker?.dataset.preview) host.handlers.onPreview?.({ text: marker.dataset.preview, rect: marker.getBoundingClientRect() });
          return false;
        },
        mouseout(_view, _line, event) {
          const to = event instanceof MouseEvent ? event.relatedTarget : null;
          if (!(to instanceof Element && to.closest('[data-preview]'))) host.handlers.onPreview?.(null);
          return false;
        },
        click(view, line, event) {
          const marker = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-notes]') : null;
          if (marker?.dataset.notes) {
            host.handlers.onToggle(marker.dataset.notes.split(' '));
            return true;
          }
          host.handlers.onAdd(side, view.state.doc.lineAt(line.from).number);
          return true;
        },
      },
    }),
  ];
}

// Folded runs of unchanged lines ----------------------------------------------

/** A run of unchanged lines the merge view folds into "N unchanged lines". */
export interface FoldedRun {
  /** Where it starts: what `uncollapseUnchanged` names it by. */
  at: number;
  from: number;
  to: number;
}

/**
 * The runs the merge view folds in this editor, by the package's own rule
 * (`buildCollapsedRanges` in @codemirror/merge 6.13): each run of unchanged
 * lines, less `margin` lines beside each change, if it is `minSize` lines or
 * more. The package does not say where it folded, so it is worked out the same way.
 */
export function foldedRuns(state: EditorState, margin: number, minSize: number): FoldedRun[] {
  const merged = getChunks(state);
  if (!merged) return [];
  const sideA = merged.side === 'a';
  const { doc } = state;
  const runs: FoldedRun[] = [];
  let previous = 1;
  for (let index = 0; ; index += 1) {
    const chunk = merged.chunks[index];
    const from = index > 0 ? previous + margin : 1;
    const to = chunk ? doc.lineAt(sideA ? chunk.fromA : chunk.fromB).number - 1 - margin : doc.lines;
    if (to - from + 1 >= minSize) runs.push({ at: doc.line(from).from, from, to });
    if (!chunk) break;
    previous = doc.lineAt(Math.min(doc.length, sideA ? chunk.toA : chunk.toB)).number;
  }
  return runs;
}

/**
 * Opens the folded runs that hold any of the given lines, in every editor given. The panes of a split view fold
 * the same runs, one for one, so a run is opened in both. A block inside a folded run would not be seen.
 */
export function unfoldAround(
  editors: ReadonlyArray<{ view: EditorView; lines: readonly number[] }>,
  margin: number,
  minSize: number,
): void {
  const runs = editors.map(({ view }) => foldedRuns(view.state, margin, minSize));
  const open = new Set<number>();
  editors.forEach(({ lines }, index) => {
    (runs[index] ?? []).forEach((run, number) => {
      if (lines.some((line) => line >= run.from && line <= run.to)) open.add(number);
    });
  });
  if (open.size === 0) return;
  editors.forEach(({ view }, index) => {
    const effects = [...open].flatMap((number) => {
      const run = runs[index]?.[number];
      return run ? [uncollapseUnchanged.of(run.at)] : [];
    });
    if (effects.length > 0) view.dispatch({ effects });
  });
}
