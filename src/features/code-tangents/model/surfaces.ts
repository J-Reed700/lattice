import { useEffect, useLayoutEffect, useRef } from 'react';

/**
 * A screen that shows a repository's code beside a chat, and so holds the
 * thread a tangent on that code hangs from: Explorer for a folder, Review for
 * a review. A tangent on code is a tangent of the chat the reader has beside
 * the code, so it opens in that chat's panel.
 */
export interface CodeTangentSurface {
  root: string;
  /** The review the screen shows, or `null` for Explorer. */
  reviewId: string | null;
  /** The thread the screen's chat shows, started if it has none; `null` when none can be had. */
  threadId: () => string | null | Promise<string | null>;
}

const keyOf = (root: string, reviewId: string | null) => `${root}\n${reviewId ?? ''}`;

const surfaces = new Map<string, CodeTangentSurface>();

/** Makes a screen known until the returned function is called. */
export function registerCodeTangentSurface(surface: CodeTangentSurface): () => void {
  const key = keyOf(surface.root, surface.reviewId);
  surfaces.set(key, surface);
  return () => {
    if (surfaces.get(key) === surface) surfaces.delete(key);
  };
}

/** The screen that is showing this repository (and review), if one is open. */
export function surfaceFor(root: string, reviewId: string | null): CodeTangentSurface | undefined {
  return surfaces.get(keyOf(root, reviewId));
}

/**
 * Registers the screen that calls it, while it is open. Pass `null` while there
 * is nothing to show (no folder open yet). `threadId` is read when a tangent is
 * asked, not when this renders, so it can be a function of whatever the screen
 * holds then.
 */
export function useCodeTangentSurface(surface: CodeTangentSurface | null): void {
  const threadId = useRef(surface?.threadId ?? null);
  useLayoutEffect(() => {
    threadId.current = surface?.threadId ?? null;
  });
  const root = surface?.root ?? null;
  const reviewId = surface?.reviewId ?? null;
  useEffect(() => {
    if (root === null) return;
    return registerCodeTangentSurface({ root, reviewId, threadId: () => threadId.current?.() ?? null });
  }, [root, reviewId]);
}
