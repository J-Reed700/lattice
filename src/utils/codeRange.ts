/** "line 40" or "lines 40–42". */
export function describeLineRange(startLine: number, lineCount: number): string {
  return lineCount <= 1 ? `line ${startLine}` : `lines ${startLine}–${startLine + lineCount - 1}`;
}

/** A commit as people name it in conversation: its first seven characters. */
export function shortRevision(revision: string): string {
  return revision.slice(0, 7);
}

/** The text of a quotation without the line break that ends its last line. */
export function quotedLines(excerpt: string): string {
  return excerpt.replace(/(\r\n|\r|\n)+$/, '');
}
