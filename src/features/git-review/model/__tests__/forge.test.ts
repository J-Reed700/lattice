import { describe, expect, it } from 'vitest';

import type * as Wire from '@/lib/bindings';
import { ErrorCode } from '@/types/api/errorCodes';

import { hostFixture, userFixture } from '../../components/forge/__tests__/forgeFixtures';
import {
  classifyOpenFailure,
  countApprovals,
  describeChecks,
  describeEvent,
  describeState,
  describeSync,
  displayName,
  hostOfLink,
  initialsOf,
  isLive,
  linkIn,
  noHostConnected,
  normalizeHost,
  oldestFirst,
  parseAliases,
  parseOpenInput,
  verdictTone,
  webAddress,
} from '../forge';
import { forgeLabels } from '../forgeLabels';

describe('people', () => {
  it('go by their name, else the name they sign in with', () => {
    expect(displayName(userFixture({ name: 'Bob Stone' }))).toBe('Bob Stone');
    expect(displayName(userFixture({ name: null }))).toBe('bob');
    expect(displayName(userFixture({ name: '  ' }))).toBe('bob');
  });

  it('stand in as two letters: the first and last word of the name, else the start of the login', () => {
    expect(initialsOf(userFixture({ name: 'Bob Stone' }))).toBe('BS');
    expect(initialsOf(userFixture({ name: 'Ada Augusta King' }))).toBe('AK');
    expect(initialsOf(userFixture({ name: 'Prince' }))).toBe('PR');
    expect(initialsOf(userFixture({ name: null, login: 'dev-null' }))).toBe('DN');
    expect(initialsOf(userFixture({ name: null, login: 'x' }))).toBe('X');
  });
});

describe('state, checks and reviewers', () => {
  it('words the four states, and says which still take reviews', () => {
    expect(describeState('open')).toEqual({ label: 'Open', tone: 'success' });
    expect(describeState('draft').label).toBe('Draft');
    expect(describeState('merged').tone).toBe('accent');
    expect(describeState('closed').tone).toBe('danger');
    expect(['open', 'draft', 'merged', 'closed'].map((state) => isLive(state as Wire.ChangeRequestSummaryDto['state']))).toEqual([
      true,
      true,
      false,
      false,
    ]);
  });

  it('sums the checks up, with the tone of the whole', () => {
    expect(describeChecks({ state: 'failed', passed: 11, failed: 1, pending: 0, webUrl: null })).toEqual({
      tone: 'danger',
      text: '11 passed · 1 failing',
    });
    expect(describeChecks({ state: 'pending', passed: 2, failed: 0, pending: 3, webUrl: null }).text).toBe('2 passed · 3 running');
    expect(describeChecks({ state: 'passed', passed: 1234, failed: 0, pending: 0, webUrl: null })).toEqual({
      tone: 'success',
      text: '1,234 passed',
    });
    expect(describeChecks({ state: 'pending', passed: 0, failed: 0, pending: 0, webUrl: null }).text).toBe('No results yet');
  });

  it('gives each verdict its tone and counts approvals', () => {
    expect(verdictTone('approved')).toBe('success');
    expect(verdictTone('changesRequested')).toBe('danger');
    expect(verdictTone('requested')).toBe('warning');
    expect(verdictTone('commented')).toBe('neutral');
    const user = userFixture();
    expect(
      countApprovals([
        { user, verdict: 'approved' },
        { user, verdict: 'approved' },
        { user, verdict: 'changesRequested' },
      ]),
    ).toBe(2);
  });
});

describe('the conversation', () => {
  const at = (n: number) => 1_700_000_000_000 + n;

  it('reads oldest first, and keeps what arrived together in the order it came', () => {
    const comment = (id: string, when: number): Wire.TimelineItemDto => ({
      kind: 'comment',
      id,
      author: userFixture(),
      bodyMd: id,
      at: at(when),
      webUrl: null,
    });
    const items = [comment('c', 30), comment('a', 10), comment('b1', 20), comment('b2', 20)];
    expect(oldestFirst(items).map((item) => (item.kind === 'comment' ? item.id : ''))).toEqual(['a', 'b1', 'b2', 'c']);
    // The list it was given is left as it was.
    expect(items.map((item) => (item.kind === 'comment' ? item.id : ''))).toEqual(['c', 'a', 'b1', 'b2']);
  });

  it('says in a line what a verdict, a push and a change of state were', () => {
    const labels = forgeLabels('gitlab');
    const alice = userFixture({ login: 'alice', name: 'Alice' });
    expect(describeEvent({ kind: 'review', author: alice, verdict: 'approved', bodyMd: '', at: at(0) }, labels)).toBe('Alice approved');
    expect(describeEvent({ kind: 'review', author: alice, verdict: 'changesRequested', bodyMd: '', at: at(0) }, labels)).toBe(
      'Alice requested changes',
    );
    expect(describeEvent({ kind: 'commits', count: 2, headSha: 'a'.repeat(40), at: at(0) }, labels)).toBe('2 commits pushed');
    expect(describeEvent({ kind: 'commits', count: 1, headSha: 'a'.repeat(40), at: at(0) }, labels)).toBe('1 commit pushed');
    expect(describeEvent({ kind: 'state', state: 'merged', by: alice, at: at(0) }, labels)).toBe('Alice merged this merge request');
    expect(describeEvent({ kind: 'state', state: 'closed', by: alice, at: at(0) }, forgeLabels(null))).toBe(
      'Alice closed this change request',
    );
  });
});

describe('what a sync found', () => {
  const outcome = (over: Partial<Wire.SyncOutcomeDto> = {}): Wire.SyncOutcomeDto => ({
    changed: false,
    newThreads: 0,
    updatedThreads: 0,
    removedThreads: 0,
    headMoved: false,
    ...over,
  });

  it('is nothing when nothing changed', () => {
    expect(describeSync(outcome())).toBeNull();
  });

  it('counts the threads that came, changed and went', () => {
    expect(describeSync(outcome({ changed: true, newThreads: 2, updatedThreads: 1, removedThreads: 1 }))).toBe(
      '2 new threads · 1 updated · 1 removed',
    );
    expect(describeSync(outcome({ changed: true, newThreads: 1 }))).toBe('1 new thread');
  });
});

describe('opening one', () => {
  it('takes a link, or a number with or without its prefix', () => {
    expect(parseOpenInput('')).toEqual({ kind: 'empty' });
    expect(parseOpenInput('   ')).toEqual({ kind: 'empty' });
    expect(parseOpenInput(' https://git.example.com/team/app/-/merge_requests/12 ')).toEqual({
      kind: 'url',
      url: 'https://git.example.com/team/app/-/merge_requests/12',
    });
    expect(parseOpenInput('12')).toEqual({ kind: 'number', number: 12 });
    expect(parseOpenInput('#12')).toEqual({ kind: 'number', number: 12 });
    expect(parseOpenInput('!12')).toEqual({ kind: 'number', number: 12 });
  });

  it('refuses what is neither', () => {
    for (const text of ['0', '#0', 'abc', '12 13', '#-4', 'ftp://host/x', 'https://']) {
      expect(parseOpenInput(text)).toEqual({ kind: 'invalid' });
    }
  });

  it('finds a pasted link only when the whole text is one', () => {
    expect(linkIn('https://git.example.com/a/b/pull/3')).toBe('https://git.example.com/a/b/pull/3');
    expect(linkIn('  https://git.example.com/a/b/pull/3\n')).toBe('https://git.example.com/a/b/pull/3');
    expect(linkIn('see https://git.example.com/a/b/pull/3')).toBeNull();
    expect(linkIn('12')).toBeNull();
    expect(linkIn('')).toBeNull();
  });

  it('names the host of a link', () => {
    expect(hostOfLink('https://Git.Example.com:8443/a/b')).toBe('git.example.com:8443');
    expect(hostOfLink('not a link')).toBeNull();
  });

  it('tells a host that is not connected, one with no token, a refused token and a missing request apart', () => {
    expect(classifyOpenFailure({ code: ErrorCode.NOT_FOUND }, null)).toBe('no-host');
    expect(classifyOpenFailure({ code: ErrorCode.NOT_FOUND }, { hasToken: false })).toBe('no-token');
    expect(classifyOpenFailure({ code: ErrorCode.UNAUTHORIZED }, { hasToken: true })).toBe('no-access');
    expect(classifyOpenFailure({ code: ErrorCode.PERMISSION_DENIED }, { hasToken: true })).toBe('no-access');
    expect(classifyOpenFailure({ code: ErrorCode.NOT_FOUND }, { hasToken: true })).toBe('not-found');
    expect(classifyOpenFailure({ code: ErrorCode.HTTP_STATUS }, { hasToken: true })).toBe('other');
    // Hosts that have not loaded are not known to be missing.
    expect(classifyOpenFailure({ code: ErrorCode.NOT_FOUND }, undefined)).toBe('not-found');
  });
});

describe('hosts as people write them', () => {
  it('keeps the host, and drops the scheme, the path and the case', () => {
    expect(normalizeHost('https://Git.Example.com/')).toBe('git.example.com');
    expect(normalizeHost('git.example.com/team/app')).toBe('git.example.com');
    expect(normalizeHost('  GIT.example.com:8443 ')).toBe('git.example.com:8443');
    expect(normalizeHost('')).toBe('');
  });

  it('reads the names a host is also known by, once each', () => {
    expect(parseAliases('git-work, git.internal\ngit-work')).toEqual(['git-work', 'git.internal']);
    expect(parseAliases('  ')).toEqual([]);
  });
});

describe('which hosts are connected', () => {
  it('is nothing until a host holds a token, though the backend always lists github.com and gitlab.com', () => {
    const idle = (host: string) => hostFixture({ host, hasToken: false, username: null });
    expect(noHostConnected([idle('github.com'), idle('gitlab.com')])).toBe(true);
    expect(noHostConnected([idle('github.com'), hostFixture({ host: 'gitlab.com' })])).toBe(false);
    expect(noHostConnected([])).toBe(true);
  });

  it('is not known while the hosts are still being read', () => {
    expect(noHostConnected(undefined)).toBe(false);
  });
});

describe('an address the host sent', () => {
  it('is linked only when it is http or https', () => {
    expect(webAddress('https://git.example.com/team/app/-/merge_requests/12#note_1')).toBe('https://git.example.com/team/app/-/merge_requests/12#note_1');
    expect(webAddress('http://git.internal/a')).toBe('http://git.internal/a');
    for (const bad of ['javascript:alert(1)', 'file:///etc/passwd', 'data:text/html,x', 'lattice://open', '/relative', 'not an address', '', null, undefined]) {
      expect(webAddress(bad)).toBeNull();
    }
  });
});
