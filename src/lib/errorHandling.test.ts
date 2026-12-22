import { describe, expect, it } from 'vitest';

import { describeFailure, learnerError, parseApiError, waitingSentence, waitsOnModel } from './errorHandling';
import { ErrorCode } from '../types/api/errorCodes';

describe('parseApiError', () => {
  it('keeps a backend error as the generated ApiError', () => {
    expect(parseApiError({ code: 'NOT_FOUND', message: 'Space not found: x', details: 'space x' }))
      .toEqual({ code: 'NOT_FOUND', message: 'Space not found: x', details: 'space x' });
  });

  it('reads a serialized backend error and carries structured details as text', () => {
    expect(parseApiError(JSON.stringify({ code: 'DATABASE_ERROR', message: 'Database is locked', details: { operation: 'search' } })))
      .toEqual({ code: 'DATABASE_ERROR', message: 'Database is locked', details: '{"operation":"search"}' });
  });

  it('reports a code the backend does not define as UNKNOWN', () => {
    expect(parseApiError({ code: 'IO', message: 'Disk unavailable' }))
      .toMatchObject({ code: 'UNKNOWN', message: 'Disk unavailable', details: null });
  });

  it('wraps Tauri rejections and renderer exceptions as UNKNOWN', () => {
    expect(parseApiError('plugin search not found')).toEqual({ code: 'UNKNOWN', message: 'plugin search not found' });
    expect(parseApiError(new Error('boom'))).toEqual({ code: 'UNKNOWN', message: 'boom', details: null });
  });
});

describe('describeFailure', () => {
  it('has something to say for an error with no message', () => {
    expect(parseApiError(new Error())).toMatchObject({ message: 'Unknown error', details: null });
  });

  it('never shows a stack trace to the user', () => {
    const details = parseApiError(new Error('boom'));
    expect(describeFailure({ ok: false, error: details.message, details })).toBe('boom');
    expect(learnerError(new Error('boom')).raw).toBe('boom');
  });

  it('follows a generic message with the backend detail', () => {
    expect(describeFailure({
      ok: false,
      error: 'Network error',
      details: { code: 'NETWORK_ERROR', message: 'Network error', details: 'connection reset' },
    })).toBe('Network error: connection reset');
  });

  it('keeps a message that already carries its detail, or has none', () => {
    expect(describeFailure({
      ok: false,
      error: 'Not found: Download session not found: d1',
      details: { code: 'NOT_FOUND', message: 'Not found: Download session not found: d1', details: null },
    })).toBe('Not found: Download session not found: d1');
    expect(describeFailure({
      ok: false,
      error: 'Content extraction failed: a.pdf (bad xref)',
      details: { code: 'EXTRACTION_ERROR', message: 'Content extraction failed: a.pdf (bad xref)', details: 'bad xref' },
    })).toBe('Content extraction failed: a.pdf (bad xref)');
    expect(describeFailure({ ok: false, error: 'database is locked' })).toBe('database is locked');
  });
});

describe('a website that answered with an error status', () => {
  const answered = { code: 'HTTP_STATUS', message: 'HTTP 403 Forbidden: Site blocked automated access.', details: null };

  it('is a website problem, not a lost connection to the model server', () => {
    const { headline, raw } = learnerError(parseApiError(answered));
    expect(headline).toBe('The website answered with an error.');
    expect(raw).toBe('HTTP 403 Forbidden: Site blocked automated access.');
  });

  it('is waited out as a busy website', () => {
    expect(waitingSentence(ErrorCode.HTTP_STATUS))
      .toBe('The website is busy. Lattice tries again shortly.');
  });
});

describe('what a wait is on', () => {
  it('names a busy database as the database', () => {
    const busy: string = 'DATABASE_BUSY';
    expect(waitingSentence(busy as ErrorCode))
      .toBe('Another task is using the database. Lattice keeps trying.');
  });

  it('claims no cause for a code with no sentence', () => {
    for (const code of [undefined, 'UNKNOWN', 'temporarily_unavailable']) {
      expect(waitingSentence(code as ErrorCode | undefined)).toBe('Lattice is waiting to try again.');
    }
  });
});

describe('the codes of the model, cancellation and lesson errors', () => {
  const messages: Record<string, string> = {
    WINDOW_TOO_SMALL: 'This needs a larger context window than the model has. Choose a model with a larger context window in Settings.',
    MODEL_REJECTED: 'The model server turned the request down.',
    MODEL_ANSWER_UNUSABLE: "The model's answer could not be used.",
    ANSWER_CUT_OFF: "The model's answer was cut off before it finished.",
    CANCELLED: 'Stopped on request.',
    LESSON_HELD: 'The lesson was held back for review.',
  };

  it.each(Object.entries(messages))('%s has a message of its own', (code, message) => {
    expect(learnerError(parseApiError({ code, message: 'raw' })).headline).toBe(message);
  });

  it.each(Object.keys(messages))('%s is not waited out', code => {
    expect(waitingSentence(code as ErrorCode)).toBe('Lattice is waiting to try again.');
    expect(waitsOnModel(code as ErrorCode)).toBe(false);
  });
});
