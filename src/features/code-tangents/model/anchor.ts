import type * as Wire from '@/lib/bindings';
import { describeLineRange } from '@/utils/codeRange';

/** A range of lines of one file of a repository, at a commit or in the working tree. */
export interface CodeAnchor {
  /** The repository's folder, as an absolute path. */
  root: string;
  /** Relative to `root`. */
  path: string;
  /** 1-based. */
  startLine: number;
  lineCount: number;
  /** The commit the lines were read at; `null` for the working tree. */
  revision: string | null;
  /** The lines themselves, as they read now. */
  excerpt: string;
  surface: 'explorer' | 'review';
  reviewId?: string | null;
}

/** A side conversation about a range of code. */
export interface CodeTangent {
  /** The tangent's conversation id. */
  id: string;
  anchor: CodeAnchor;
  title: string;
  /** Milliseconds since the epoch. */
  updatedAt: number;
  /** Answers the tangent has given, not counting the lines it opened with. */
  replies: number;
  /**
   * The thread it hangs from: the chat of the screen it was asked on. Where the
   * tangent opens in a panel, and what lists it.
   */
  parentId: string;
  /** How many messages open the conversation before its own discussion: the lines it quotes. */
  inherited: number;
}

/** How many tangents a file has about one version of it, for a list of files. */
export interface CodeTangentSummary {
  path: string;
  /** The commit the tangents were asked at; `null` for the files on disk. */
  revision: string | null;
  count: number;
}

/** The most lines one tangent can quote; the backend refuses more. */
export const MAX_ANCHOR_LINES = 500;

/** The most bytes of text one tangent can quote, whatever the lines; the backend refuses more. */
export const MAX_ANCHOR_BYTES = 64 * 1024;

const utf8Bytes = (text: string): number => new TextEncoder().encode(text).length;

/** Why `anchor` cannot start a tangent, in words for the reader, or `null` when it can. */
export function anchorProblem(anchor: Pick<CodeAnchor, 'lineCount' | 'excerpt'>): string | null {
  if (anchor.lineCount > MAX_ANCHOR_LINES) return `Select ${MAX_ANCHOR_LINES} lines or fewer for a tangent.`;
  if (anchor.excerpt.trim() === '') return 'The selected lines are blank.';
  if (utf8Bytes(anchor.excerpt) > MAX_ANCHOR_BYTES) return 'The selected lines are too long for a tangent. Select a smaller part of the file.';
  return null;
}

/** The last line of the range, 1-based and inclusive. */
export function endLine(anchor: Pick<CodeAnchor, 'startLine' | 'lineCount'>): number {
  return anchor.startLine + Math.max(1, anchor.lineCount) - 1;
}

/** "lines 40–42 of src/app.rs", for a label. */
export function describeAnchor(anchor: Pick<CodeAnchor, 'path' | 'startLine' | 'lineCount'>): string {
  return `${describeLineRange(anchor.startLine, anchor.lineCount)} of ${anchor.path}`;
}

export function toWireAnchor(anchor: CodeAnchor): Wire.CodeAnchorDto {
  return {
    root: anchor.root,
    path: anchor.path,
    startLine: anchor.startLine,
    lineCount: anchor.lineCount,
    revision: anchor.revision,
    excerpt: anchor.excerpt,
    surface: anchor.surface,
    reviewId: anchor.reviewId ?? null,
  };
}

/** The tangent a listed one is, or `null` for a tangent of a reply, which is about no code. */
export function toCodeTangent(dto: Wire.ConversationTangentDto): CodeTangent | null {
  const code = dto.code;
  if (!code) return null;
  return {
    id: dto.conversationId,
    parentId: dto.parentConversationId,
    anchor: {
      root: code.root,
      path: code.path,
      startLine: code.startLine,
      lineCount: code.lineCount,
      revision: code.revision,
      excerpt: code.excerpt,
      surface: code.surface,
      reviewId: code.reviewId,
    },
    title: dto.title,
    updatedAt: Date.parse(dto.updatedAt) || 0,
    replies: dto.replyCount,
    inherited: dto.contextMessageCount,
  };
}

const LINE_BREAK = /\r\n|\r|\n/;

/** The lines of a quotation, without the break that ends the last. */
function quotedLinesOf(excerpt: string): string[] {
  return excerpt.replace(/(\r\n|\r|\n)$/, '').split(LINE_BREAK);
}

/**
 * Where the lines of `anchor` are in `fileLines` now: where they were asked
 * when the file still reads so there, else the nearest place the same lines
 * are found, and `null` when they are gone. `moved` says whether the file has
 * shifted under them.
 */
export function locateAnchor(
  fileLines: readonly string[],
  anchor: Pick<CodeAnchor, 'startLine' | 'excerpt'>,
): { startLine: number; moved: boolean } | null {
  const wanted = quotedLinesOf(anchor.excerpt);
  const first = wanted[0] ?? '';
  const matchesAt = (index: number) =>
    index >= 0 && index + wanted.length <= fileLines.length && wanted.every((line, offset) => fileLines[index + offset] === line);
  const asked = anchor.startLine - 1;
  if (matchesAt(asked)) return { startLine: anchor.startLine, moved: false };

  let nearest: number | null = null;
  for (let index = 0; index + wanted.length <= fileLines.length; index += 1) {
    if (fileLines[index] !== first || !matchesAt(index)) continue;
    if (nearest === null || Math.abs(index - asked) < Math.abs(nearest - asked)) nearest = index;
  }
  return nearest === null ? null : { startLine: nearest + 1, moved: true };
}

/** The lines of a file's text, split as the editor splits them. */
export function linesOf(text: string): string[] {
  return text.split(LINE_BREAK);
}
