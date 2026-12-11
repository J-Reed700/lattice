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
 * The line that says what a handoff is. The reader may edit the rest before
 * sending, so the message is recognised by this line, which opens every handoff.
 */
export function handoffSignature(text: string): string {
  return (
    text
      .split('\n')
      .map((line) => line.trim())
      .find((line) => line !== '') ?? ''
  );
}

/**
 * Whether the handoff has gone: a user message that is not a failed one,
 * written after the handoff was placed, carries its opening line. A message
 * still on its way, or one that failed, is not a send: the comments stay
 * unsent until the backend holds the message.
 */
export function wasSent(pending: PendingHandoff, messages: readonly SentCandidate[]): boolean {
  const signature = handoffSignature(pending.text);
  if (signature === '') return false;
  return messages.some((message) => {
    if (message.role !== 'user' || message.status === 'failed') return false;
    const wrote = Date.parse(message.createdAt);
    return (Number.isNaN(wrote) || wrote >= pending.since) && message.content.includes(signature);
  });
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
