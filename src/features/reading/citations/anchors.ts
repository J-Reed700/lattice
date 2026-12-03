import type { QuoteDto } from '@/lib/bindings';
import { utf16Span, type Utf16Span } from '@/shared/edits/offsets';

/** A range of UTF-16 code units of a string. */
export type TextSpan = Utf16Span;

export { utf16Span };

/** The copy of `exact` in `text` whose start is nearest `expected`, or the first when there is no expectation. */
function nearestCopy(text: string, exact: string, expected: number | null): TextSpan | null {
  let best: TextSpan | null = null;
  let from = text.indexOf(exact);
  while (from >= 0) {
    if (expected === null) return { start: from, end: from + exact.length };
    if (best === null || Math.abs(from - expected) < Math.abs(best.start - expected)) {
      best = { start: from, end: from + exact.length };
    }
    from = text.indexOf(exact, from + 1);
  }
  return best;
}

/**
 * Where each anchor lies in `text`, which begins at byte `base` of the saved version.
 *
 * An anchor sits where its byte span says when the words there are its own; else at the copy of its
 * words nearest that place; else it is missing. Ranges come back in text order, merged where they touch.
 */
export function placeAnchors(
  text: string,
  anchors: readonly QuoteDto[],
  base = 0,
): { ranges: TextSpan[]; missing: QuoteDto[] } {
  const placed: TextSpan[] = [];
  const missing: QuoteDto[] = [];
  for (const anchor of anchors) {
    let found: TextSpan | null = null;
    let expected: number | null = null;
    if (anchor.span) {
      const span = utf16Span(text, anchor.span.start - base, anchor.span.end - base);
      if (span) {
        expected = span.start;
        if (text.slice(span.start, span.end) === anchor.exact) found = span;
      }
    }
    if (!found && anchor.exact) found = nearestCopy(text, anchor.exact, expected);
    if (found) placed.push(found);
    else missing.push(anchor);
  }
  placed.sort((a, b) => a.start - b.start || a.end - b.end);
  const ranges: TextSpan[] = [];
  for (const span of placed) {
    const last = ranges[ranges.length - 1];
    if (last && span.start <= last.end) last.end = Math.max(last.end, span.end);
    else ranges.push({ ...span });
  }
  return { ranges, missing };
}
