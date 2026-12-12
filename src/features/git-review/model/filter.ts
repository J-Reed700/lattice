import type * as Wire from '@/lib/bindings';
import { codeLanguages } from '@/lib/code/languages';

/**
 * What the columns show (§7.3), as the backend takes it. The backend applies
 * it and counts what it hides; the frontend only edits it, and never filters
 * or counts files itself (§5.5, rule 6).
 */
export type Filter = Wire.FilterDto;

/** How a path changed, as the backend names it. */
export type ChangeStatus = Wire.FileChangeDto['status'];

export const EMPTY_FILTER: Filter = {
  statuses: null,
  include: [],
  exclude: [],
  pathText: null,
  languages: null,
  hideGenerated: false,
  hideWhitespaceOnly: false,
  hideViewed: false,
  withDiscussionsOnly: false,
  withUnresolvedOnly: false,
};

export interface StatusChoice {
  status: ChangeStatus;
  label: string;
  /** Colour is never the only signal: the badge carries this letter. */
  letter: string;
}

export const STATUS_CHOICES: readonly StatusChoice[] = [
  { status: 'added', label: 'Added', letter: 'A' },
  { status: 'modified', label: 'Modified', letter: 'M' },
  { status: 'deleted', label: 'Deleted', letter: 'D' },
  { status: 'renamed', label: 'Renamed', letter: 'R' },
  { status: 'copied', label: 'Copied', letter: 'C' },
  { status: 'type_changed', label: 'Type changed', letter: 'T' },
  { status: 'submodule', label: 'Submodule', letter: 'S' },
];

/** A language as the viewer names it (`rust` is Rust); a name it has no label for stands as it is. */
export const languageLabel = (language: string): string =>
  codeLanguages.find((candidate) => candidate.id === language)?.label ?? language;

const choiceFor = (status: ChangeStatus) => STATUS_CHOICES.find((choice) => choice.status === status);

export const statusLetter = (status: ChangeStatus): string => choiceFor(status)?.letter ?? '?';
export const statusLabel = (status: ChangeStatus): string => choiceFor(status)?.label ?? status;

/** Rules with a value to edit. */
export type ValueRuleKind = 'status' | 'include' | 'exclude' | 'pathText' | 'language';

/** Rules that are on or off. */
export type SwitchRuleKind = 'generated' | 'whitespaceOnly' | 'viewed' | 'discussions' | 'unresolved';

/** The kinds of rule a filter holds, in the order the menu and the chips list them. */
export type FilterRuleKind = ValueRuleKind | SwitchRuleKind;

export type FilterRuleSpec = (
  | { kind: ValueRuleKind; takesValue: true }
  | { kind: SwitchRuleKind; takesValue: false }
) & {
  /** The "+ Filter" menu's entry. */
  menuLabel: string;
};

export const FILTER_RULES: readonly FilterRuleSpec[] = [
  { kind: 'status', menuLabel: 'Status', takesValue: true },
  { kind: 'include', menuLabel: 'Include paths', takesValue: true },
  { kind: 'exclude', menuLabel: 'Exclude paths', takesValue: true },
  { kind: 'pathText', menuLabel: 'Path contains', takesValue: true },
  { kind: 'language', menuLabel: 'Language', takesValue: true },
  { kind: 'generated', menuLabel: 'Hide generated files', takesValue: false },
  { kind: 'whitespaceOnly', menuLabel: 'Hide whitespace-only changes', takesValue: false },
  { kind: 'viewed', menuLabel: 'Hide viewed files', takesValue: false },
  { kind: 'discussions', menuLabel: 'Only files with discussions', takesValue: false },
  { kind: 'unresolved', menuLabel: 'Only files with unresolved discussions', takesValue: false },
];

export const ruleSpec = (kind: FilterRuleKind): FilterRuleSpec =>
  FILTER_RULES.find((rule) => rule.kind === kind) ?? FILTER_RULES[0];

/** Whether a rule has a value to edit, rather than being on or off. */
export const takesValue = (kind: FilterRuleKind): kind is ValueRuleKind => ruleSpec(kind).takesValue;

export function isRuleActive(filter: Filter, kind: FilterRuleKind): boolean {
  switch (kind) {
    case 'status':
      return filter.statuses !== null;
    case 'include':
      return filter.include.length > 0;
    case 'exclude':
      return filter.exclude.length > 0;
    case 'pathText':
      return (filter.pathText ?? '').trim() !== '';
    case 'language':
      return filter.languages !== null;
    case 'generated':
      return filter.hideGenerated;
    case 'whitespaceOnly':
      return filter.hideWhitespaceOnly;
    case 'viewed':
      return filter.hideViewed;
    case 'discussions':
      return filter.withDiscussionsOnly;
    case 'unresolved':
      return filter.withUnresolvedOnly;
  }
}

/** The rules the filter holds, one per chip. */
export const activeRules = (filter: Filter): FilterRuleKind[] =>
  FILTER_RULES.filter((rule) => isRuleActive(filter, rule.kind)).map((rule) => rule.kind);

export const filterIsEmpty = (filter: Filter): boolean => activeRules(filter).length === 0;

/** A chip's words. */
export function describeRule(filter: Filter, kind: FilterRuleKind): string {
  switch (kind) {
    case 'status': {
      const held = new Set<ChangeStatus>(filter.statuses ?? []);
      const labels = STATUS_CHOICES.filter((choice) => held.has(choice.status)).map((choice) => choice.label);
      return `Status: ${labels.length > 0 ? labels.join(', ') : 'none'}`;
    }
    case 'include':
      return `Include: ${filter.include.join(', ')}`;
    case 'exclude':
      return `Exclude: ${filter.exclude.join(', ')}`;
    case 'pathText':
      return `Path contains “${(filter.pathText ?? '').trim()}”`;
    case 'language':
      return `Language: ${(filter.languages ?? []).map(languageLabel).join(', ') || 'none'}`;
    case 'generated':
      return 'Hide generated';
    case 'whitespaceOnly':
      return 'Hide whitespace-only';
    case 'viewed':
      return 'Hide viewed';
    case 'discussions':
      return 'With discussions';
    case 'unresolved':
      return 'With unresolved discussions';
  }
}

/** One rule set, from the editor behind a chip. An empty value clears the rule. */
export type RuleValue =
  | { kind: 'status'; statuses: readonly ChangeStatus[] }
  | { kind: 'include' | 'exclude'; globs: readonly string[] }
  | { kind: 'pathText'; text: string }
  | { kind: 'language'; languages: readonly string[] }
  | { kind: SwitchRuleKind };

export function withRule(filter: Filter, value: RuleValue): Filter {
  switch (value.kind) {
    case 'status':
      return { ...filter, statuses: value.statuses.length > 0 ? [...value.statuses] : null };
    case 'include':
      return { ...filter, include: [...value.globs] };
    case 'exclude':
      return { ...filter, exclude: [...value.globs] };
    case 'pathText':
      return { ...filter, pathText: value.text.trim() === '' ? null : value.text.trim() };
    case 'language':
      return { ...filter, languages: value.languages.length > 0 ? [...value.languages] : null };
    case 'generated':
      return { ...filter, hideGenerated: true };
    case 'whitespaceOnly':
      return { ...filter, hideWhitespaceOnly: true };
    case 'viewed':
      return { ...filter, hideViewed: true };
    case 'discussions':
      return { ...filter, withDiscussionsOnly: true };
    case 'unresolved':
      return { ...filter, withUnresolvedOnly: true };
  }
}

export function withoutRule(filter: Filter, kind: FilterRuleKind): Filter {
  switch (kind) {
    case 'status':
      return { ...filter, statuses: null };
    case 'include':
      return { ...filter, include: [] };
    case 'exclude':
      return { ...filter, exclude: [] };
    case 'pathText':
      return { ...filter, pathText: null };
    case 'language':
      return { ...filter, languages: null };
    case 'generated':
      return { ...filter, hideGenerated: false };
    case 'whitespaceOnly':
      return { ...filter, hideWhitespaceOnly: false };
    case 'viewed':
      return { ...filter, hideViewed: false };
    case 'discussions':
      return { ...filter, withDiscussionsOnly: false };
    case 'unresolved':
      return { ...filter, withUnresolvedOnly: false };
  }
}

/** Patterns from a box with one per line, in `.gitignore` syntax; blanks and repeats dropped. */
export function parseGlobs(text: string): string[] {
  const seen = new Set<string>();
  for (const line of text.split('\n')) {
    const glob = line.trim();
    if (glob !== '') seen.add(glob);
  }
  return [...seen];
}

const sorted = (values: readonly string[] | null): string[] | null => (values === null ? null : [...values].sort());

/**
 * Whether two filters hold the same rules, however the status and language
 * lists are ordered. The path patterns are compared in order: a pattern that
 * starts with `!` takes back what an earlier one matched, so their order is
 * part of what they mean.
 */
export function filtersEqual(a: Filter, b: Filter): boolean {
  return (
    JSON.stringify({ ...a, statuses: sorted(a.statuses), languages: sorted(a.languages), pathText: a.pathText?.trim() ?? null }) ===
    JSON.stringify({ ...b, statuses: sorted(b.statuses), languages: sorted(b.languages), pathText: b.pathText?.trim() ?? null })
  );
}

const HIDDEN_REASON_WORDS: Record<string, string> = {
  status: 'by status',
  path: 'by path',
  pathText: 'by path text',
  language: 'by language',
  generated: 'generated',
  whitespaceOnly: 'whitespace-only',
  viewed: 'viewed',
  noDiscussions: 'without discussions',
  noUnresolved: 'without unresolved discussions',
};

export interface HiddenSummary {
  /** Files the filter hides: the sum of the backend's own counts. */
  total: number;
  /** "6 generated", "3 viewed": why, as the backend counted. */
  parts: string[];
}

export function summarizeHidden(hiddenBy: Wire.FileChangeListDto['hiddenBy']): HiddenSummary {
  const shown = hiddenBy.filter((entry) => entry.count > 0);
  return {
    total: shown.reduce((sum, entry) => sum + entry.count, 0),
    parts: shown.map((entry) => `${entry.count} ${HIDDEN_REASON_WORDS[entry.reason] ?? entry.reason}`),
  };
}
