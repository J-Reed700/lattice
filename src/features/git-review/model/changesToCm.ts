/**
 * The backend's text diff, as `@codemirror/merge` wants it (design §4.2,
 * §12.3). The merge view draws whatever `diffConfig.override` returns, so the
 * columns, the stats, the anchors and the model's tools all read one diff.
 *
 * The backend counts lines by `text_lines`: a line ends at `\n`, and a final
 * `\n` starts no line. CodeMirror, given `EditorState.lineSeparator` of `\n`,
 * has the same lines plus an empty one after a final `\n`; its offsets are
 * ours. The override receives the two documents joined with `\n`, and what it
 * returns goes through `Chunk.build`: `makePresentable` (which widens a change
 * to the whole word it starts or ends in, slides a block of equal lines to the
 * line after it, and joins changes less than 3 characters apart) and
 * `toChunks` (which turns the changes into whole lines). A diff that is right
 * as characters can be wrong as lines after that, so each block is written in
 * the form that comes out of both with the backend's lines:
 *
 * - A replacement is drawn from the first changed line's start to the last
 *   one's content end, terminators left out: a line between two changes that
 *   is one character long (a closing brace) keeps them 3 characters apart.
 * - An insertion or a deletion has to carry one `\n`. It carries the last
 *   line's (the "trail" form) unless the change after it is close enough to be
 *   joined, or the lines either side are empty in a way `toChunks` misreads;
 *   then it carries the previous line's (the "lead" form), which neither
 *   touches. `makePresentable` also slides a block of more than 3 characters
 *   forward onto the line after it when its first line begins the text after
 *   it (the lead form starts at a line break and is spared). Such a block is
 *   drawn as pieces of at most 3 characters, which `makePresentable` leaves
 *   alone and `mergeAdjacent` joins again.
 * - A line pair's inline edits are drawn as they are, when each line of the
 *   block has one. CodeMirror may still widen an edit to its word or join
 *   edits that are close; those change what is highlighted in a line, never
 *   which lines are changed.
 *
 * What cannot be drawn exactly is the end of a file whose line breaks differ:
 * a last line that gains or loses its terminator (a lone `a` against `a\nb\n`),
 * and the empty last line CodeMirror shows after a final `\n` against a last
 * line without one. The text really differs there, so CodeMirror flags that
 * line, as it does for a diff of its own and `git diff` does. The view avoids
 * both by drawing `withFinalNewline` texts: a last line the backend counts the
 * same whether or not it ends in `\n` is the same line on screen.
 */

import { Change, diff as cmDiff } from '@codemirror/merge';

import type * as Wire from '@/lib/bindings';
import { logger } from '@/utils/logger';

type Span = Wire.LineSpanDto;
type Block = Wire.LineChangeDto;
type Edit = Wire.InlineEditDto;

/** A text cut into lines the way the backend counts them. */
interface Lines {
  text: string;
  /** Where each line starts, in UTF-16 units: CodeMirror's offsets. */
  starts: number[];
}

function linesOf(text: string): Lines {
  const starts: number[] = [];
  for (let at = 0; at < text.length; ) {
    starts.push(at);
    const newline = text.indexOf('\n', at);
    if (newline < 0) break;
    at = newline + 1;
  }
  return { text, starts };
}

/** Where line `line` (1-based) starts; one past the last line is the end of the text. */
const startOf = ({ starts, text }: Lines, line: number): number => starts[line - 1] ?? text.length;

/** Where a line's content ends: at its `\n`, or at the end of the text for a last line without one. */
function endOf({ starts, text }: Lines, line: number): number {
  const next = starts[line];
  if (next !== undefined) return next - 1;
  return text.endsWith('\n') ? text.length - 1 : text.length;
}

const hasLine = ({ starts }: Lines, line: number): boolean => line >= 1 && line <= starts.length;
const isEmptyLine = (lines: Lines, line: number): boolean => endOf(lines, line) === startOf(lines, line);

/** Every line ends in `\n` (and an empty text has none to end). */
const isTerminated = ({ text }: Lines): boolean => text === '' || text.endsWith('\n');

const isSpan = ({ start, count }: Span): boolean =>
  Number.isSafeInteger(start) && start >= 1 && Number.isSafeInteger(count) && count >= 0;

/**
 * Whether the changes describe texts of these line counts: in order, with the
 * same number of unchanged lines between them on both sides, and the same
 * number after the last (the domain's `LineMap::from_changes`). The backend
 * never splits one block in two, so two changes are never next to each other.
 */
function describes(blocks: readonly Block[], oldLines: number, newLines: number): boolean {
  let oldNext = 1;
  let newNext = 1;
  for (const [index, { old, new: added }] of blocks.entries()) {
    if (!isSpan(old) || !isSpan(added) || old.count + added.count === 0) return false;
    const gap = old.start - oldNext;
    if (gap !== added.start - newNext || gap < (index === 0 ? 0 : 1)) return false;
    oldNext = old.start + old.count;
    newNext = added.start + added.count;
    if (oldNext > oldLines + 1 || newNext > newLines + 1) return false;
  }
  return oldLines + 1 - oldNext === newLines + 1 - newNext;
}

/** One side's offsets for the two ends of a change. */
interface Reach {
  from: number;
  to: number;
}

function replacement(block: Block, old: Lines, added: Lines): Change {
  const reach = (lines: Lines, { start, count }: Span): Reach => ({
    from: startOf(lines, start),
    to: endOf(lines, start + count - 1),
  });
  const before = reach(old, block.old);
  const after = reach(added, block.new);
  return new Change(before.from, before.to, after.from, after.to);
}

const withinLine = (from: number, to: number, length: number): boolean =>
  Number.isSafeInteger(from) && Number.isSafeInteger(to) && from >= 0 && from <= to && to <= length;

/**
 * The block's inline edits as changes, when every line pair has one, so the
 * block is one chunk of exactly its lines. A pair without an edit, or an edit
 * that does not fit its line, leaves the block to be drawn whole.
 */
function inlineChanges(block: Block, old: Lines, added: Lines): Change[] | null {
  const { old: oldSpan, new: newSpan, inline } = block;
  if (inline.length === 0 || oldSpan.count !== newSpan.count || oldSpan.count === 0) return null;
  const changes: Change[] = [];
  let pair = -1;
  let previous: Edit | undefined;
  for (const edit of inline) {
    const at = edit.oldLine - oldSpan.start;
    if (at < 0 || at >= oldSpan.count || edit.newLine - newSpan.start !== at) return null;
    if (at !== pair && at !== pair + 1) return null;
    const oldStart = startOf(old, edit.oldLine);
    const newStart = startOf(added, edit.newLine);
    if (
      !withinLine(edit.oldFrom, edit.oldTo, endOf(old, edit.oldLine) - oldStart) ||
      !withinLine(edit.newFrom, edit.newTo, endOf(added, edit.newLine) - newStart) ||
      (edit.oldFrom === edit.oldTo && edit.newFrom === edit.newTo)
    ) {
      return null;
    }
    if (at === pair && previous && (edit.oldFrom < previous.oldTo || edit.newFrom < previous.newTo)) return null;
    changes.push(new Change(oldStart + edit.oldFrom, oldStart + edit.oldTo, newStart + edit.newFrom, newStart + edit.newTo));
    pair = at;
    previous = edit;
  }
  return pair === oldSpan.count - 1 ? changes : null;
}

/** An insertion or a deletion: the side that has the lines, and the side that has none. */
interface Run {
  src: Lines;
  span: Span;
  oth: Lines;
  at: Span;
  /** The lines are in the new text (an insertion) rather than the old one. */
  srcIsNew: boolean;
}

/** Offsets a form gives: the lines' two ends, and where the other side sits. */
interface Form extends Reach {
  at: number;
}

/** The lines and the `\n` after the last one: `L1\n … Lk\n`. */
function trail({ src, span, oth, at }: Run): Form {
  return { from: startOf(src, span.start), to: startOf(src, span.start + span.count), at: startOf(oth, at.start) };
}

/** The `\n` before the first line and the lines but the last `\n`: `\nL1\n … Lk`. */
function lead({ src, span, oth, at }: Run): Form {
  return {
    from: endOf(src, span.start - 1),
    to: endOf(src, span.start + span.count - 1),
    at: endOf(oth, at.start - 1),
  };
}

/** Where a form's ends fall in the old and the new text. */
const sides = (run: Run, form: Form, edge: 'from' | 'to' = 'from') => {
  const own = form[edge];
  return run.srcIsNew ? { old: form.at, new: own } : { old: own, new: form.at };
};

/** The trail form is possible: the other text ends at a line break, or holds a line where these would go. */
const trailFits = ({ oth, at }: Run): boolean => hasLine(oth, at.start) || isTerminated(oth);

/** The lead form is possible: there is a line before, on both sides, to take the `\n` of. */
const leadFits = ({ span, at }: Run): boolean => span.start >= 2 && at.start >= 2;

/**
 * Whether `makePresentable` would slide this form onto the line after it: a
 * block of more than 3 characters is moved forward by the length of its first
 * line when the text after it begins with that line.
 */
function slides(src: Lines, { from, to }: Reach): boolean {
  const first = src.text.indexOf('\n', from);
  if (first < 0 || first >= to || to - from <= 3) return false;
  return first > from && src.text.startsWith(src.text.slice(from, first), to);
}

/** `toChunks` starts a line late when both sides of the trail form begin at an empty line. */
function trailMisdrawn({ src, span, oth, at }: Run): boolean {
  return isEmptyLine(src, span.start) && hasLine(oth, at.start) && isEmptyLine(oth, at.start);
}

/** `toChunks` ends a line early when the lines both forms end on are empty. */
function leadMisdrawn({ src, span, oth, at }: Run): boolean {
  return isEmptyLine(src, span.start + span.count - 1) && isEmptyLine(oth, at.start - 1);
}

/** Changes closer than this are joined, and the unchanged lines between them drawn as changed. */
const JOIN_GAP = 3;

/** Where the neighbours are, for telling whether a form would be joined to one. */
interface Neighbours {
  /** Where the change before ends, in each text. */
  before: { old: number; new: number } | null;
  /** The block after, and the texts to find where it starts. */
  after: { block: Block; old: Lines; new: Lines } | null;
}

function joinsAfter(run: Run, neighbours: Neighbours): boolean {
  if (!neighbours.after) return false;
  const ends = sides(run, trail(run), 'to');
  const { block, old, new: added } = neighbours.after;
  return startOf(old, block.old.start) - ends.old < JOIN_GAP && startOf(added, block.new.start) - ends.new < JOIN_GAP;
}

function joinsBefore(run: Run, { before }: Neighbours): boolean {
  if (!before) return false;
  const starts = sides(run, lead(run));
  return starts.old - before.old < JOIN_GAP && starts.new - before.new < JOIN_GAP;
}

/**
 * The form to draw a block of lines in: the trail form, unless CodeMirror
 * would draw it on other lines, or it would join the change after it, and the
 * lead form does better. A wrong drawing costs more than a joined one.
 */
function pickForm(run: Run, neighbours: Neighbours): Form {
  const trailCost = trailFits(run) ? Number(joinsAfter(run, neighbours)) + (trailMisdrawn(run) ? 2 : 0) : null;
  const leadCost = leadFits(run) ? Number(joinsBefore(run, neighbours)) + (leadMisdrawn(run) ? 2 : 0) : null;
  if (trailCost !== null && (leadCost === null || trailCost <= leadCost)) return trail(run);
  return leadCost === null ? trail(run) : lead(run);
}

function lineRun(block: Block, old: Lines, added: Lines): Run {
  const srcIsNew = block.old.count === 0;
  return srcIsNew
    ? { src: added, span: block.new, oth: old, at: block.old, srcIsNew }
    : { src: old, span: block.old, oth: added, at: block.new, srcIsNew };
}

/** What `makePresentable` leaves alone of an insertion or a deletion. */
const SHORT = 3;

/**
 * Past this many characters a block is not cut up: joining the pieces again
 * costs more than the slide it would prevent (a block this long whose first
 * line begins the text after it is not found in practice).
 */
const MOST_CUT = 1_500;

/** `from` to `to` in pieces of at most `SHORT` characters, none ending between the halves of an emoji. */
function pieces(from: number, to: number, text: string): Array<[number, number]> {
  const cut: Array<[number, number]> = [];
  for (let at = from; at < to; ) {
    let end = Math.min(at + SHORT, to);
    const last = text.charCodeAt(end - 1);
    if (end < to && last >= 0xd800 && last <= 0xdbff) end -= 1;
    cut.push([at, end]);
    at = end;
  }
  return cut;
}

function insertionOrDeletion(block: Block, next: Block | undefined, old: Lines, added: Lines, before: Neighbours['before']): Change[] {
  const run = lineRun(block, old, added);
  const form = pickForm(run, { before, after: next ? { block: next, old, new: added } : null });
  const whole: Array<[number, number]> = [[form.from, form.to]];
  const parts = slides(run.src, form) && form.to - form.from <= MOST_CUT ? pieces(form.from, form.to, run.src.text) : whole;
  return parts.map(([from, to]) => (run.srcIsNew ? new Change(form.at, form.at, from, to) : new Change(from, to, form.at, form.at)));
}

/** The changes are in order and inside their texts, so CodeMirror can draw them. */
function inOrder(changes: readonly Change[], oldLength: number, newLength: number): boolean {
  let before: Change | undefined;
  return changes.every((change) => {
    const fits =
      change.fromA >= 0 &&
      change.fromA <= change.toA &&
      change.toA <= oldLength &&
      change.fromB >= 0 &&
      change.fromB <= change.toB &&
      change.toB <= newLength &&
      (!before || (before.toA <= change.fromA && before.toB <= change.fromB));
    before = change;
    return fits;
  });
}

/**
 * The backend's changes between two texts as character changes in the
 * `\n`-joined documents, or `null` when the diff does not describe these
 * texts (a line past the end of one, or unchanged runs of different lengths).
 */
export function changesToCm(diff: Wire.TextDiffDto, oldText: string, newText: string): Change[] | null {
  const old = linesOf(oldText);
  const added = linesOf(newText);
  const { changes: blocks } = diff;
  if (!describes(blocks, old.starts.length, added.starts.length)) return null;
  const changes: Change[] = [];
  for (const [index, block] of blocks.entries()) {
    if (block.old.count > 0 && block.new.count > 0) {
      changes.push(...(inlineChanges(block, old, added) ?? [replacement(block, old, added)]));
    } else {
      const last = changes.at(-1);
      changes.push(...insertionOrDeletion(block, blocks[index + 1], old, added, last ? { old: last.toA, new: last.toB } : null));
    }
  }
  return inOrder(changes, oldText.length, newText.length) ? changes : null;
}

/**
 * The text as the merge view shows it: a last line without a line break gets
 * one. Lines are counted the same either way, so the backend's diff and every
 * line number hold, and the view draws a changed last line as the changed line
 * it is rather than flagging the one before it for a terminator that is the
 * file's own business. An empty text stays empty.
 */
export function withFinalNewline(text: string): string {
  return text === '' || text.endsWith('\n') ? text : `${text}\n`;
}

/** What `diffConfig.override` is. */
export type DiffOverride = (a: string, b: string) => readonly Change[];

/** The package's own default for a merge view, kept when it computes the diff itself. */
const OWN_DIFF = { scanLimit: 500 };

/**
 * The override for one file's merge view. It draws the backend's diff when it
 * is handed the texts the diff was computed for, and says so once, in the log,
 * and falls back to the package's own diff when it is not: changes drawn at
 * offsets of other texts would mark the wrong lines. Each call returns a fresh
 * array, because `makePresentable` edits what it is given.
 *
 * A view the reader edits holds other texts than the diff's as soon as they
 * start from a draft, and the diff is the package's own from then on: that is
 * what `editing` says, so it is no cause for the log.
 */
export function makeOverride(diff: Wire.TextDiffDto, oldText: string, newText: string, editing = false): DiffOverride {
  const changes = changesToCm(diff, oldText, newText);
  let warned = editing;
  return (a, b) => {
    if (changes && a === oldText && b === newText) return [...changes];
    if (!warned) {
      warned = true;
      logger.warn(
        changes
          ? 'The merge view holds other texts than its diff was computed for; drawing its own diff instead'
          : "The diff does not describe the texts it came with; drawing the merge view's own diff instead",
        { component: 'git-review/changesToCm' },
      );
    }
    return cmDiff(a, b, OWN_DIFF);
  };
}
