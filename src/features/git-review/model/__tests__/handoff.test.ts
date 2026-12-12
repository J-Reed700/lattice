import { describe, expect, it } from 'vitest';

import { exportFileName, handoffLines, withHandoff, withPending, wasSent, type PendingHandoff } from '../handoff';

const TEXT = '# Review comments on main…feat\n\n## src/a.rs\n- must fix, lines 11-12 (head): overflow\n';

const pending = (overrides: Partial<PendingHandoff> = {}): PendingHandoff => ({
  conversationId: 'c1',
  text: TEXT,
  commentIds: ['k1', 'k2'],
  since: Date.parse('2026-12-11T10:00:00Z'),
  ...overrides,
});

const message = (overrides: Partial<{ role: string; content: string; status: string; createdAt: string }> = {}) => ({
  role: 'user',
  content: TEXT,
  status: 'completed',
  createdAt: '2026-12-11T10:00:05Z',
  ...overrides,
});

describe('recognising a handoff', () => {
  it('goes by its own lines, trimmed, without the blank ones', () => {
    expect(handoffLines(TEXT)).toEqual([
      '# Review comments on main…feat',
      '## src/a.rs',
      '- must fix, lines 11-12 (head): overflow',
    ]);
    expect(handoffLines('\n\n  second  \nthird')).toEqual(['second', 'third']);
    expect(handoffLines('')).toEqual([]);
  });
});

describe('whether a handoff was sent', () => {
  it('is yes once a saved user message carries it', () => {
    expect(wasSent(pending(), [message()])).toBe(true);
  });

  it('is yes when the reader edited the rest of it first', () => {
    expect(wasSent(pending(), [message({ content: `Please fix these first.\n\n${TEXT.replace('overflow', 'the overflow')}` })])).toBe(true);
  });

  it('is yes when the reader rewrote its opening line', () => {
    expect(wasSent(pending(), [message({ content: TEXT.replace('# Review comments on main…feat', 'Please look at these') })])).toBe(true);
  });

  it('is no with nothing saved, or only the assistant\'s words', () => {
    expect(wasSent(pending(), [])).toBe(false);
    expect(wasSent(pending(), [message({ role: 'assistant' })])).toBe(false);
  });

  it('is no for a message that failed: the comments never reached the chat', () => {
    expect(wasSent(pending(), [message({ status: 'failed' })])).toBe(false);
  });

  it('is no for a message the chat has saved but not yet answered, and yes once it has', () => {
    expect(wasSent(pending(), [message({ status: 'pending' })])).toBe(false);
    expect(wasSent(pending(), [message({ status: 'processing' })])).toBe(false);
    expect(wasSent(pending(), [message({ status: 'completed' })])).toBe(true);
  });

  it('is no for a message written before the handoff was placed', () => {
    expect(wasSent(pending(), [message({ createdAt: '2026-12-11T09:59:00Z' })])).toBe(false);
  });

  it('is no for a message about something else, or one that kept less than half of it', () => {
    expect(wasSent(pending(), [message({ content: 'What does this do?' })])).toBe(false);
    expect(wasSent(pending(), [message({ content: '## src/a.rs\nWhat does this do?' })])).toBe(false);
  });

  it('is no for a handoff with no lines to recognise', () => {
    expect(wasSent(pending({ text: '   ' }), [message({ content: '' })])).toBe(false);
  });
});

describe('the handoffs waiting for their message', () => {
  const second = pending({ text: '# Review comments on main…feat\n\n## src/b.rs\n- nit: rename\n', commentIds: ['k3'] });

  it('keeps each one, so a second placed before the first went forgets nothing', () => {
    expect(withPending([pending()], second)).toEqual([pending(), second]);
  });

  it('joins the comments of the same text placed again to the handoff already waiting', () => {
    const again = pending({ commentIds: ['k2', 'k4'], since: Date.parse('2026-12-11T10:05:00Z') });
    expect(withPending([pending()], again)).toEqual([pending({ commentIds: ['k1', 'k2', 'k4'] })]);
  });

  it('does not join the same text in another conversation', () => {
    const elsewhere = pending({ conversationId: 'c2' });
    expect(withPending([pending()], elsewhere)).toEqual([pending(), elsewhere]);
  });
});

describe('the composer\'s text once a handoff joins it', () => {
  it('is the handoff alone in an empty composer', () => {
    expect(withHandoff('', TEXT)).toBe(TEXT);
    expect(withHandoff('  \n', TEXT)).toBe(TEXT);
  });

  it('keeps what the reader had typed, with the handoff after a blank line', () => {
    expect(withHandoff('Start with the parser.', TEXT)).toBe(`Start with the parser.\n\n${TEXT}`);
  });

  it('leaves a composer that already holds the handoff as it is', () => {
    const held = `Start with the parser.\n\n${TEXT}`;
    expect(withHandoff(held, TEXT)).toBe(held);
  });
});

describe('the name of a saved export', () => {
  it('is the review\'s title as a file name', () => {
    expect(exportFileName('Fix the parser!')).toBe('fix-the-parser-comments.md');
    expect(exportFileName('  main…feat/review  ')).toBe('main-feat-review-comments.md');
  });

  it('falls back to "review" for a title with nothing a file name can hold', () => {
    expect(exportFileName('…')).toBe('review-comments.md');
    expect(exportFileName('')).toBe('review-comments.md');
  });

  it('is kept short', () => {
    expect(exportFileName('a'.repeat(200)).length).toBeLessThanOrEqual(60 + '-comments.md'.length);
  });
});
