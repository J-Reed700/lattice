import { describe, expect, it } from 'vitest';

import { exportFileName, handoffSignature, withHandoff, wasSent, type PendingHandoff } from '../handoff';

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
  it('goes by its opening line, which the reader is not likely to change', () => {
    expect(handoffSignature(TEXT)).toBe('# Review comments on main…feat');
    expect(handoffSignature('\n\n  second  \nthird')).toBe('second');
    expect(handoffSignature('')).toBe('');
  });
});

describe('whether a handoff was sent', () => {
  it('is yes once a saved user message carries it', () => {
    expect(wasSent(pending(), [message()])).toBe(true);
  });

  it('is yes when the reader edited the rest of it first', () => {
    expect(wasSent(pending(), [message({ content: `Please fix these first.\n\n${TEXT.replace('overflow', 'the overflow')}` })])).toBe(true);
  });

  it('is no with nothing saved, or only the assistant\'s words', () => {
    expect(wasSent(pending(), [])).toBe(false);
    expect(wasSent(pending(), [message({ role: 'assistant' })])).toBe(false);
  });

  it('is no for a message that failed: the comments never reached the chat', () => {
    expect(wasSent(pending(), [message({ status: 'failed' })])).toBe(false);
  });

  it('is no for a message written before the handoff was placed', () => {
    expect(wasSent(pending(), [message({ createdAt: '2026-12-11T09:59:00Z' })])).toBe(false);
  });

  it('is no for a message about something else', () => {
    expect(wasSent(pending(), [message({ content: 'What does this do?' })])).toBe(false);
  });

  it('is no for a handoff with no opening line to recognise', () => {
    expect(wasSent(pending({ text: '   ' }), [message({ content: '' })])).toBe(false);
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
