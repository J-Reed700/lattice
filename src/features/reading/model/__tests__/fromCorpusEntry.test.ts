import { describe, expect, it } from 'vitest';

import type { CorpusEntryDto, CorpusSearchHitDto, CorpusSourceDto } from '@/types/corpus';

import { fromCorpusEntry } from '../sourceAdapter';

const makeSource = (overrides: Partial<CorpusSourceDto> = {}): CorpusSourceDto => ({
  id: 'explorer:9f86d081884c7d659a2feaa0c55ad015',
  provider: 'explorer',
  name: 'lattice',
  displayPath: '~/Projects/lattice',
  rootPath: '/Users/ada/Projects/lattice',
  exists: true,
  pinned: false,
  entryCount: 420,
  lastActivityAt: '2026-12-10T10:00:00.000Z',
  indexStatus: {
    state: 'indexed',
    filesTotal: 420,
    filesIndexed: 420,
    passagesTotal: 2400,
    passagesEmbedded: 2400,
    etaSeconds: null,
    message: null,
  },
  capabilities: {
    browseable: true,
    readable: true,
    searchable: true,
    inVaultSearch: false,
    openInExplorer: true,
    revealInFileManager: true,
    supportsCollections: false,
    supportsSpaces: false,
    supportsNeighborhood: false,
    hasWebItems: false,
    renamable: false,
    deletable: false,
  },
  ...overrides,
});

const makeEntry = (overrides: Partial<CorpusEntryDto> = {}): CorpusEntryDto => ({
  sourceId: 'explorer:9f86d081884c7d659a2feaa0c55ad015',
  path: 'src/features/corpus/index.ts',
  name: 'index.ts',
  kind: 'file',
  sizeBytes: 1024,
  modifiedAt: '2026-12-11T12:00:00.000Z',
  language: 'typescript',
  extension: 'ts',
  childCount: null,
  embedded: true,
  ...overrides,
});

describe('fromCorpusEntry', () => {
  it('builds a SourceWithMetadata with capability-gated corpusRef and absolute filePath', () => {
    const source = makeSource();
    const entry = makeEntry();
    const target = fromCorpusEntry(source, entry);

    expect(target.locator).toBeNull();
    expect(target.source.fileName).toBe('index.ts');
    expect(target.source.filePath).toBe('/Users/ada/Projects/lattice/src/features/corpus/index.ts');
    expect(target.source.fileSizeBytes).toBe(1024);
    expect(target.source.category).toBe('typescript');
    expect(target.source.corpusRef).toEqual({
      sourceId: source.id,
      entryPath: 'src/features/corpus/index.ts',
      rootPath: '/Users/ada/Projects/lattice',
      line: null,
      canOpenInExplorer: true,
      canRevealInFileManager: true,
    });
  });

  it('uses a non-hostname synthetic path when rootPath is null and disables openInExplorer', () => {
    const source = makeSource({
      rootPath: null,
      capabilities: {
        ...makeSource().capabilities,
        openInExplorer: true,
        revealInFileManager: false,
      },
    });
    const entry = makeEntry({ path: 'README.md', name: 'README.md', extension: 'md', language: null });
    const target = fromCorpusEntry(source, entry);

    expect(target.source.filePath).toBe(`corpus:${source.id}/README.md`);
    expect(target.source.mimeType).toBe('text/markdown');
    expect(target.source.corpusRef).toEqual({
      sourceId: source.id,
      entryPath: 'README.md',
      rootPath: null,
      line: null,
      canOpenInExplorer: false,
      canRevealInFileManager: false,
    });
  });

  it('attaches search hit line range and snippet locator', () => {
    const source = makeSource();
    const entry = makeEntry({ path: 'src/main.rs', name: 'main.rs', extension: 'rs', language: 'rust' });
    const hit: CorpusSearchHitDto = {
      sourceId: source.id,
      path: 'src/main.rs',
      name: 'main.rs',
      language: 'rust',
      startLine: 18,
      endLine: 24,
      snippet: 'pub fn list_sources() -> Vec<CorpusSourceDto>',
      score: 0.91,
      matchKind: 'hybrid',
    };

    const target = fromCorpusEntry(source, entry, hit);
    expect(target.source.corpusRef?.line).toBe(18);
    expect(target.source.excerpt).toBe('pub fn list_sources() -> Vec<CorpusSourceDto>');
    expect(target.locator).toEqual({
      text: 'pub fn list_sources() -> Vec<CorpusSourceDto>',
      chunkId: `corpus:${source.id}:src/main.rs#L18`,
      label: 'L18–L24',
    });
  });
});
