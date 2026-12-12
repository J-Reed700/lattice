/** A line of a file with the break that ends it ('' for a last line with none). */
interface Line {
  content: string;
  ending: string;
}

function linesOf(text: string): Line[] {
  const lines: Line[] = [];
  const breaks = /\r\n|\r|\n/g;
  let from = 0;
  for (let found = breaks.exec(text); found !== null; found = breaks.exec(text)) {
    lines.push({ content: text.slice(from, found.index), ending: found[0] });
    from = found.index + found[0].length;
  }
  // What follows the last break is a line only when there is something in it.
  if (from < text.length || lines.length === 0) lines.push({ content: text.slice(from), ending: '' });
  return lines;
}

/** The lines of a quoted or suggested block, without the one break that may end it. */
function blockLines(block: string): string[] {
  if (block === '') return [];
  return block.replace(/(\r\n|\r|\n)$/, '').split(/\r\n|\r|\n/);
}

/**
 * Replaces the lines `[startLine, startLine + lineCount)` of `text` (lines count
 * from 1) with `replacement`, when they still read `expected`; `null` when they
 * moved, or are not there. Both blocks are compared and spliced by their lines,
 * so a final line break on either does not matter, and the file's own line
 * endings are kept: the new lines end as the ones they replace did, so a file
 * without a last line break is still without one. An empty `replacement`
 * removes the lines; with a `lineCount` of 0 and an empty `expected` it
 * inserts before `startLine`.
 */
export function replaceLines(
  text: string,
  startLine: number,
  lineCount: number,
  expected: string,
  replacement: string,
): string | null {
  const lines = linesOf(text);
  const from = startLine - 1;
  const to = from + lineCount;
  if (!Number.isInteger(from) || !Number.isInteger(to) || from < 0 || lineCount < 0 || to > lines.length) return null;

  const current = lines.slice(from, to).map((line) => line.content);
  const wanted = blockLines(expected);
  if (current.length !== wanted.length || current.some((line, index) => line !== wanted[index])) return null;

  // The first break the file uses is the one for lines that did not replace any.
  const fileEnding = lines.find((line) => line.ending !== '')?.ending ?? '\n';
  const lastEnding = to > from ? lines[to - 1]?.ending ?? fileEnding : fileEnding;
  const added = blockLines(replacement).map((content, index, all) => ({
    content,
    ending: index === all.length - 1 ? lastEnding : fileEnding,
  }));
  const before = lines.slice(0, from);
  // Lines added after the last line, which had no break to end it, need one between them; the new last line then has none, as it did.
  const previous = before[before.length - 1];
  const last = added[added.length - 1];
  if (previous?.ending === '' && last) {
    before[before.length - 1] = { ...previous, ending: fileEnding };
    added[added.length - 1] = { ...last, ending: '' };
  }
  return [...before, ...added, ...lines.slice(to)]
    .map((line) => line.content + line.ending)
    .join('');
}
