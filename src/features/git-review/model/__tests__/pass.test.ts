import { describe, expect, it } from 'vitest';

import { jobFixture } from '@/tests/fixtures/jobs';

import { describePass, livePass } from '../pass';

const pass = (overrides: Parameters<typeof jobFixture>[0] = {}) =>
  jobFixture({ id: 'j1', kind: 'git_review.pass', subjectId: 'r1', ...overrides });

describe('the pass of a review', () => {
  it('is the job of that review that has not ended', () => {
    const reading = pass({ id: 'j2', status: 'running' });
    const jobs = [pass({ id: 'j0', status: 'completed' }), pass({ id: 'j9', subjectId: 'r2' }), reading];
    expect(livePass(jobs, 'r1')).toBe(reading);
    expect(livePass(jobs, 'r3')).toBeUndefined();
    expect(livePass(undefined, 'r1')).toBeUndefined();
  });

  it('counts a job still waiting for its turn', () => {
    const waiting = pass({ status: 'pending' });
    expect(livePass([waiting], 'r1')).toBe(waiting);
  });

  it('says how far it has got, or that it waits', () => {
    expect(describePass(pass({ status: 'running', progressMessage: 'Read 3 of 12 files' }))).toBe(
      'Review with AI · Read 3 of 12 files',
    );
    expect(describePass(pass({ status: 'pending', progressMessage: 'Waiting for its turn' }))).toBe(
      'Review with AI is waiting for its turn',
    );
  });
});
