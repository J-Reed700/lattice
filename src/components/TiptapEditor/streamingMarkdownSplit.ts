const FENCE_OPEN_REGEX = /^ {0,3}(`{3,}|~{3,})/;
const FENCE_CLOSE_REGEX = /^ {0,3}(`{3,}|~{3,})[ \t]*$/;
const MATH_FENCE_REGEX = /^\s*\$\$\s*$/;
const BLANK_LINE_REGEX = /^\s*$/;
const CONTINUATION_LINE_REGEX = /^(?:(?: {2,}|\t)|\s{0,3}(?:(?:[-*+]|\d+[.)])\s|>|\[[^\]]+\]:)|\s*\|)/;

export interface StreamingMarkdownBlocks {
  /** Completed top-level Markdown blocks whose content will not change as more tokens arrive. */
  settled: string[];
  /** The active trailing block still receiving streamed tokens. */
  tail: string;
}

function matchFenceOpen(line: string): { char: '`' | '~'; len: number } | null {
  const fenceMatch = FENCE_OPEN_REGEX.exec(line);
  if (!fenceMatch) return null;
  const marker = fenceMatch[1]!;
  const char = marker[0] as '`' | '~';
  // Backtick info strings cannot contain backticks in CommonMark.
  if (char === '`' && line.slice(fenceMatch.index + fenceMatch[0].length).includes('`')) {
    return null;
  }
  return { char, len: marker.length };
}

/**
 * Split streaming Markdown into immutable completed top-level blocks and an
 * active trailing block so only the tail needs to be re-parsed as tokens arrive.
 *
 * Never splits inside fenced code blocks, `$$` math blocks, loose lists,
 * blockquotes, tables, indented continuations, or reference link definitions.
 */
export function splitStreamingMarkdown(content: string): StreamingMarkdownBlocks {
  if (!content.includes('\n\n')) {
    return { settled: [], tail: content };
  }

  const lines = content.split('\n');
  const settled: string[] = [];

  let fenceChar: '`' | '~' | null = null;
  let fenceLen = 0;
  let inMathBlock = false;
  let blockStart = 0;

  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i]!;

    if (fenceChar !== null) {
      const closeMarker = FENCE_CLOSE_REGEX.exec(line)?.[1];
      if (closeMarker?.[0] === fenceChar && closeMarker.length >= fenceLen) {
        fenceChar = null;
        fenceLen = 0;
      }
      continue;
    }

    if (MATH_FENCE_REGEX.test(line)) {
      inMathBlock = !inMathBlock;
      continue;
    }

    if (inMathBlock) {
      continue;
    }

    const openFence = matchFenceOpen(line);
    if (openFence) {
      fenceChar = openFence.char;
      fenceLen = openFence.len;
      continue;
    }

    if (BLANK_LINE_REGEX.test(line)) {
      let nextIdx = i + 1;
      while (nextIdx < lines.length && BLANK_LINE_REGEX.test(lines[nextIdx]!)) {
        nextIdx += 1;
      }

      if (nextIdx < lines.length) {
        const nextLine = lines[nextIdx]!;
        if (matchFenceOpen(nextLine) !== null || !CONTINUATION_LINE_REGEX.test(nextLine)) {
          const block = lines.slice(blockStart, i).join('\n');
          if (block.trim().length > 0) {
            settled.push(block);
            blockStart = nextIdx;
          }
        }
      }
      i = nextIdx - 1;
    }
  }

  const tail = lines.slice(blockStart).join('\n');
  return { settled, tail };
}
