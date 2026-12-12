import { RangeSetBuilder, type Text } from '@codemirror/state';
import { Decoration, type DecorationSet } from '@codemirror/view';

/** Lines of a document, 1-based and inclusive. */
export interface LineRange {
  startLine: number;
  endLine: number;
}

/**
 * A line decoration on each line of `range` that the document has, leaving out
 * the lines of `except`. The range is by line number, so the marks are rebuilt
 * from it whenever the document changes.
 */
export function lineMarks(doc: Text, range: LineRange | null, mark: Decoration, except: LineRange | null = null): DecorationSet {
  if (!range) return Decoration.none;
  const builder = new RangeSetBuilder<Decoration>();
  const last = Math.min(range.endLine, doc.lines);
  for (let line = Math.max(1, range.startLine); line <= last; line += 1) {
    if (except && line >= except.startLine && line <= except.endLine) continue;
    const { from } = doc.line(line);
    builder.add(from, from, mark);
  }
  return builder.finish();
}
