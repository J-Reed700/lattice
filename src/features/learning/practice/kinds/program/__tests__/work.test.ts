import { describe, expect, it } from 'vitest';

import type * as Wire from '@/lib/bindings';

import { programDebrief, programSession } from './fixtures';
import { programDebriefWork, programWork } from '../work';

describe('program practice work validation', () => {
  it('validates and caches well-formed program session work payloads', () => {
    const session = programSession();
    const first = programWork(session);
    const second = programWork(session);
    expect(first.problem.title).toBe('Pair with a sum');
    expect(second).toBe(first);
  });

  it('rejects malformed program session work payloads with a descriptive error', () => {
    const invalid = programSession({ work: { problem: { title: 42 } } as unknown as Wire.JsonValue });
    expect(() => programWork(invalid)).toThrow('Invalid program practice work payload');
  });

  it('validates and caches well-formed program debrief work payloads', () => {
    const debrief = programDebrief();
    const first = programDebriefWork(debrief);
    const second = programDebriefWork(debrief);
    expect(first.strongAnswer.complexity).toBe('O(n) time, O(n) space');
    expect(second).toBe(first);
  });

  it('rejects malformed program debrief work payloads with a descriptive error', () => {
    const invalid = programDebrief({ work: { strongAnswer: null } as unknown as Wire.JsonValue });
    expect(() => programDebriefWork(invalid)).toThrow('Invalid program debrief work payload');
  });
});
