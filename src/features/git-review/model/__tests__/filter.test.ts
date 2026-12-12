import { describe, expect, it } from 'vitest';

import {
  activeRules,
  describeRule,
  EMPTY_FILTER,
  filterIsEmpty,
  filtersEqual,
  FILTER_RULES,
  isRuleActive,
  languageLabel,
  parseGlobs,
  statusLabel,
  statusLetter,
  summarizeHidden,
  takesValue,
  withoutRule,
  withRule,
  type Filter,
} from '../filter';

const filter = (patch: Partial<Filter>): Filter => ({ ...EMPTY_FILTER, ...patch });

describe('the rules of a filter', () => {
  it('has none to begin with', () => {
    expect(filterIsEmpty(EMPTY_FILTER)).toBe(true);
    expect(activeRules(EMPTY_FILTER)).toEqual([]);
  });

  it('lists the rules in force in the order the menu does', () => {
    const held = filter({ hideViewed: true, include: ['src/**'], statuses: ['added'], pathText: 'auth', languages: ['rust'] });
    expect(activeRules(held)).toEqual(['status', 'include', 'pathText', 'language', 'viewed']);
    expect(filterIsEmpty(held)).toBe(false);
  });

  it('counts a blank path text as no rule', () => {
    expect(isRuleActive(filter({ pathText: '   ' }), 'pathText')).toBe(false);
    expect(isRuleActive(filter({ pathText: 'a' }), 'pathText')).toBe(true);
  });

  it('knows which rules take a value and which are on or off', () => {
    expect(FILTER_RULES.filter((rule) => rule.takesValue).map((rule) => rule.kind)).toEqual(['status', 'include', 'exclude', 'pathText', 'language']);
    expect(takesValue('status')).toBe(true);
    expect(takesValue('generated')).toBe(false);
  });

  it('puts each rule in words, for its chip', () => {
    expect(describeRule(filter({ statuses: ['modified', 'added'] }), 'status')).toBe('Status: Added, Modified');
    expect(describeRule(filter({ include: ['src/**', 'docs/'] }), 'include')).toBe('Include: src/**, docs/');
    expect(describeRule(filter({ exclude: ['*.lock'] }), 'exclude')).toBe('Exclude: *.lock');
    expect(describeRule(filter({ pathText: ' auth ' }), 'pathText')).toBe('Path contains “auth”');
    expect(describeRule(filter({ languages: ['rust', 'typescript'] }), 'language')).toBe('Language: Rust, TypeScript');
    expect(describeRule(EMPTY_FILTER, 'generated')).toBe('Hide generated');
    expect(describeRule(EMPTY_FILTER, 'whitespaceOnly')).toBe('Hide whitespace-only');
    expect(describeRule(EMPTY_FILTER, 'viewed')).toBe('Hide viewed');
    expect(describeRule(EMPTY_FILTER, 'discussions')).toBe('With discussions');
    expect(describeRule(EMPTY_FILTER, 'unresolved')).toBe('With unresolved discussions');
  });
});

describe('editing a rule', () => {
  it('sets a value, and an empty one clears the rule', () => {
    expect(withRule(EMPTY_FILTER, { kind: 'status', statuses: ['added', 'deleted'] }).statuses).toEqual(['added', 'deleted']);
    expect(withRule(filter({ statuses: ['added'] }), { kind: 'status', statuses: [] }).statuses).toBeNull();
    expect(withRule(EMPTY_FILTER, { kind: 'include', globs: ['src/**'] }).include).toEqual(['src/**']);
    expect(withRule(EMPTY_FILTER, { kind: 'exclude', globs: ['*.snap'] }).exclude).toEqual(['*.snap']);
    expect(withRule(filter({ include: ['a'] }), { kind: 'include', globs: [] }).include).toEqual([]);
    expect(withRule(EMPTY_FILTER, { kind: 'pathText', text: '  auth ' }).pathText).toBe('auth');
    expect(withRule(filter({ pathText: 'a' }), { kind: 'pathText', text: '  ' }).pathText).toBeNull();
    expect(withRule(EMPTY_FILTER, { kind: 'language', languages: ['rust'] }).languages).toEqual(['rust']);
    expect(withRule(filter({ languages: ['rust'] }), { kind: 'language', languages: [] }).languages).toBeNull();
  });

  it('switches the rules that are on or off', () => {
    expect(withRule(EMPTY_FILTER, { kind: 'generated' }).hideGenerated).toBe(true);
    expect(withRule(EMPTY_FILTER, { kind: 'whitespaceOnly' }).hideWhitespaceOnly).toBe(true);
    expect(withRule(EMPTY_FILTER, { kind: 'viewed' }).hideViewed).toBe(true);
    expect(withRule(EMPTY_FILTER, { kind: 'discussions' }).withDiscussionsOnly).toBe(true);
    expect(withRule(EMPTY_FILTER, { kind: 'unresolved' }).withUnresolvedOnly).toBe(true);
  });

  it('removes exactly one rule and leaves the others', () => {
    const held = filter({ statuses: ['added'], include: ['src/**'], hideGenerated: true, hideViewed: true });
    for (const kind of activeRules(held)) {
      const without = withoutRule(held, kind);
      expect(isRuleActive(without, kind)).toBe(false);
      expect(activeRules(without)).toEqual(activeRules(held).filter((other) => other !== kind));
    }
  });

  it('never changes the filter it was given', () => {
    const held = filter({ include: ['a'] });
    withRule(held, { kind: 'include', globs: ['b'] });
    withoutRule(held, 'include');
    expect(held.include).toEqual(['a']);
  });
});

describe('patterns', () => {
  it('reads one per line, trimmed, without blanks or repeats', () => {
    expect(parseGlobs(' src/**/*.rs \n\ndocs/\nsrc/**/*.rs\n   \n')).toEqual(['src/**/*.rs', 'docs/']);
    expect(parseGlobs('')).toEqual([]);
  });
});

describe('comparing filters', () => {
  it('ignores the order of a list that has none', () => {
    expect(filtersEqual(filter({ statuses: ['added', 'deleted'] }), filter({ statuses: ['deleted', 'added'] }))).toBe(true);
    expect(filtersEqual(filter({ languages: ['rust', 'go'] }), filter({ languages: ['go', 'rust'] }))).toBe(true);
  });

  it('tells filters that differ', () => {
    expect(filtersEqual(EMPTY_FILTER, filter({ hideViewed: true }))).toBe(false);
    expect(filtersEqual(filter({ include: ['a', 'b'] }), filter({ include: ['b', 'a'] }))).toBe(false);
    expect(filtersEqual(filter({ statuses: ['added'] }), EMPTY_FILTER)).toBe(false);
  });

  it('reads a blank path text as the same as none', () => {
    expect(filtersEqual(filter({ pathText: null }), filter({ pathText: null }))).toBe(true);
    expect(filtersEqual(filter({ pathText: ' a ' }), filter({ pathText: 'a' }))).toBe(true);
  });
});

describe('what a filter hid', () => {
  it('adds up the backend\'s own counts and says why', () => {
    expect(
      summarizeHidden([
        { reason: 'generated', count: 6 },
        { reason: 'viewed', count: 3 },
        { reason: 'noDiscussions', count: 0 },
      ]),
    ).toEqual({ total: 9, parts: ['6 generated', '3 viewed'] });
  });

  it('names a reason it does not know as it is', () => {
    expect(summarizeHidden([{ reason: 'somethingNew', count: 2 }])).toEqual({ total: 2, parts: ['2 somethingNew'] });
  });

  it('is empty when nothing was hidden', () => {
    expect(summarizeHidden([])).toEqual({ total: 0, parts: [] });
  });
});

describe('words for what the backend names', () => {
  it('gives each change a letter and a label, so colour is never the only signal', () => {
    expect(statusLetter('added')).toBe('A');
    expect(statusLetter('type_changed')).toBe('T');
    expect(statusLabel('type_changed')).toBe('Type changed');
  });

  it('labels a language as the viewer does, and a stranger as it is', () => {
    expect(languageLabel('rust')).toBe('Rust');
    expect(languageLabel('klingon')).toBe('klingon');
  });
});
