import type * as Wire from '@/lib/bindings';

import { EMPTY_FILTER } from '../model/filter';

/** A command's success, as the client hands it to a query. */
export const ok = <T>(data: T): { ok: true; data: T } => ({ ok: true, data });

/** A command's failure: the backend's words. */
export const failed = (error: string) => ({ ok: false as const, error });

export const ROOT = '/code/lattice';

export const repositoryFixture = (overrides: Partial<Wire.GitRepositoryDto> = {}): Wire.GitRepositoryDto => ({
  root: ROOT,
  name: 'lattice',
  head: { kind: 'branch', name: 'feat/review', commit: 'a'.repeat(40) },
  defaultBranch: 'main',
  detectedDefaultBranch: 'main',
  objectFormat: 'sha1',
  ...overrides,
});

export const reviewFixture = (overrides: Partial<Wire.GitReviewDto> = {}): Wire.GitReviewDto => ({
  id: 'r1',
  root: ROOT,
  title: 'Uncommitted changes',
  comparison: { mode: 'uncommitted', untracked: true },
  state: 'open',
  latestSequence: 1,
  filesChanged: 2,
  added: 10,
  removed: 4,
  statsComplete: true,
  openDiscussions: 0,
  draftComments: 0,
  unsentComments: 0,
  updatedAt: 1_700_000_000_000,
  snapshot: {
    id: 's1',
    sequence: 1,
    baseCommit: null,
    mergeBase: null,
    headKind: 'worktree',
    headCommit: null,
    createdAt: 1_700_000_000_000,
    truncated: false,
  },
  staleness: { stale: false, headMoved: false, filesChanged: false, newCommits: null },
  changeRequest: null,
  source: 'local',
  ...overrides,
});

/** A review as the lists show it: the detail without its round and staleness. */
export const summaryFixture = (overrides: Partial<Wire.GitReviewSummaryDto> = {}): Wire.GitReviewSummaryDto => {
  const { snapshot: _snapshot, staleness: _staleness, ...summary } = reviewFixture();
  return { ...summary, ...overrides };
};

export const fileFixture = (path: string, overrides: Partial<Wire.FileChangeDto> = {}): Wire.FileChangeDto => ({
  path,
  oldPath: null,
  status: 'modified',
  similarity: null,
  oldBlob: null,
  newBlob: null,
  oldMode: null,
  newMode: null,
  added: 1,
  removed: 1,
  binary: false,
  generated: null,
  whitespaceOnly: null,
  language: null,
  viewed: 'no',
  openDiscussions: 0,
  ...overrides,
});

export const listFixture = (
  files: Array<string | Wire.FileChangeDto>,
  overrides: Partial<Wire.FileChangeListDto> = {},
): Wire.FileChangeListDto => ({
  snapshotId: 's1',
  files: files.map((entry) => (typeof entry === 'string' ? fileFixture(entry) : entry)),
  total: files.length,
  hiddenBy: [],
  truncated: false,
  ...overrides,
});

export const presetFixture = (overrides: Partial<Wire.PresetDto> = {}): Wire.PresetDto => ({
  id: 'p1',
  root: null,
  name: 'Quiet',
  filter: { ...EMPTY_FILTER, hideGenerated: true },
  position: 0,
  ...overrides,
});

export const settingsFixture = (overrides: Partial<Wire.RepositorySettingsDto> = {}): Wire.RepositorySettingsDto => ({
  root: ROOT,
  defaultBase: null,
  generatedGlobs: [],
  lastPresetId: null,
  ...overrides,
});

export const refFixture = (short: string, overrides: Partial<Wire.RefSummaryDto> = {}): Wire.RefSummaryDto => ({
  name: `refs/heads/${short}`,
  short,
  kind: 'local',
  commit: 'b'.repeat(40),
  subject: `Work on ${short}`,
  committedAt: 1_700_000_000_000,
  aheadOfDefault: null,
  behindDefault: null,
  ...overrides,
});

export const commitFixture = (shortId: string, subject: string): Wire.CommitSummaryDto => ({
  id: shortId.padEnd(40, '0'),
  shortId,
  subject,
  author: 'Ada',
  authoredAt: 1_700_000_000_000,
  parents: [],
});

/** A file of the repository as Explorer reads it, which is what an editor starts from. */
export const explorerFileFixture = (
  text: string,
  path = 'src/a.rs',
  overrides: Partial<Wire.ExplorerFileDto> = {},
): Wire.ExplorerFileDto => ({
  root: ROOT,
  path,
  text,
  lineCount: text.split('\n').length - 1,
  sizeBytes: text.length,
  language: null,
  binary: false,
  tooLarge: false,
  fingerprint: 'fp-0',
  ...overrides,
});
