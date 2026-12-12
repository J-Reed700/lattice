/**
 * Handing a review to a chat or an agent (design §10.8): which comments go,
 * and how the page knows the message that carried them was sent. The text of
 * a handoff is composed by the backend, in one place, so the composer and the
 * Markdown export never format separately; nothing here writes any of it.
 */

/** Which comments a handoff or an export covers, as the backend takes it: the ones not sent yet, all of them, or those named. */
export type HandoffScope = 'unsent' | 'all' | { comments: string[] };

export const UNSENT_COMMENTS: HandoffScope = 'unsent';
export const ALL_COMMENTS: HandoffScope = 'all';

/** A handoff that sits in a composer until its message goes. */
export interface PendingHandoff {
  conversationId: string;
  /** What the composer was given. */
  text: string;
  /** The comments the text carries, marked sent once the message is. */
  commentIds: string[];
  /** When it was placed, in Unix milliseconds: an earlier message is not this send. */
  since: number;
}

/** The part of a message `wasSent` reads. */
export interface SentCandidate {
  role: string;
  content: string;
  status: string;
  createdAt: string;
}

/**
 * The lines that say what a handoff is: its own lines, trimmed, without the
 * blank ones. The reader may edit any of them before sending, so a message is
 * recognised by most of them, not by one.
 */
export function handoffLines(text: string): string[] {
  return text
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line !== '');
}

/**
 * Whether the handoff has gone: a user message the backend has saved and
 * completed, written after the handoff was placed, that still holds at least
 * half of its lines. One that is still on its way is not a send yet, and one
 * that failed never was: the comments stay unsent until the chat has taken the
 * message and answered it.
 */
export function wasSent(pending: PendingHandoff, messages: readonly SentCandidate[]): boolean {
  const lines = [...new Set(handoffLines(pending.text))];
  if (lines.length === 0) return false;
  const needed = Math.ceil(lines.length / 2);
  return messages.some((message) => {
    if (message.role !== 'user' || message.status !== 'completed') return false;
    const wrote = Date.parse(message.createdAt);
    if (!Number.isNaN(wrote) && wrote < pending.since) return false;
    const held = new Set(handoffLines(message.content));
    return lines.filter((line) => held.has(line)).length >= needed;
  });
}

/**
 * The handoffs waiting for their message once `placed` joins them. Each stays
 * until its own message goes, so placing a second before the first was sent
 * forgets nothing; the same text placed again in a conversation adds its
 * comments to the handoff already waiting.
 */
export function withPending(waiting: readonly PendingHandoff[], placed: PendingHandoff): PendingHandoff[] {
  const same = waiting.find((item) => item.conversationId === placed.conversationId && item.text.trim() === placed.text.trim());
  if (!same) return [...waiting, placed];
  return waiting.map((item) =>
    item === same ? { ...item, commentIds: [...new Set([...item.commentIds, ...placed.commentIds])] } : item,
  );
}

/**
 * What the composer holds once a handoff joins it: the reader's own words stay,
 * with the handoff after a blank line. Placing the same handoff twice leaves it once.
 */
export function withHandoff(existing: string, handoff: string): string {
  const own = existing.trim();
  if (own === '') return handoff;
  if (own.includes(handoff.trim())) return existing;
  return `${own}\n\n${handoff}`;
}

/** The name a saved export gets: the review's title as a file name, `fix-the-parser-comments.md`. */
export function exportFileName(title: string): string {
  const slug = title
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 60)
    .replace(/-+$/g, '');
  return `${slug === '' ? 'review' : slug}-comments.md`;
}
