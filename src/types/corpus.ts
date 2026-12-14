/**
 * Unified CorpusSource domain and wire DTO types.
 *
 * Kept 1:1 with the Specta-exported Rust contracts in
 * `crates/lattice-core/src/{domain,application/contracts}/corpus.rs`
 * so consumer features (`corpus`, `files`, `reading`, `explorer`) never
 * statically value-import `@/lib/bindings` and never couple across features.
 */

/** Opaque stable identifier `<provider>:<opaque_key>` derived by the backend. */
export type CorpusSourceId = string;

export type CorpusEntryKind = 'directory' | 'file';

export type CorpusListMode = 'flat' | 'directory';

export type CorpusSortField = 'path' | 'name' | 'modified' | 'size';

export type CorpusSortOrder = 'asc' | 'desc';

export type CorpusIndexState =
  | 'indexed'
  | 'indexing'
  | 'partial'
  | 'notIndexed'
  | 'refused'
  | 'error';

export type CorpusSearchMatchKind = 'hybrid' | 'lexical' | 'path';

export interface CorpusCapabilities {
  browseable: boolean;
  readable: boolean;
  searchable: boolean;
  inVaultSearch: boolean;
  openInExplorer: boolean;
  revealInFileManager: boolean;
  supportsCollections: boolean;
  supportsSpaces: boolean;
  supportsNeighborhood: boolean;
  hasWebItems: boolean;
  renamable: boolean;
  deletable: boolean;
}

export interface CorpusIndexSummaryDto {
  state: CorpusIndexState;
  filesTotal: number;
  filesIndexed: number;
  passagesTotal: number;
  passagesEmbedded: number;
  etaSeconds: number | null;
  message: string | null;
}

export interface CorpusSourceDto {
  id: CorpusSourceId;
  provider: string;
  name: string;
  displayPath: string;
  rootPath: string | null;
  exists: boolean;
  pinned: boolean;
  entryCount: number;
  lastActivityAt: string | null;
  indexStatus: CorpusIndexSummaryDto;
  capabilities: CorpusCapabilities;
}

export interface CorpusEntryDto {
  sourceId: CorpusSourceId;
  path: string;
  name: string;
  kind: CorpusEntryKind;
  sizeBytes: number | null;
  modifiedAt: string | null;
  language: string | null;
  extension: string | null;
  childCount: number | null;
  embedded: boolean | null;
}

export interface CorpusListRequestDto {
  sourceId: CorpusSourceId;
  parentPath: string;
  mode: CorpusListMode;
  query: string | null;
  extension: string | null;
  sortField: CorpusSortField | null;
  sortOrder: CorpusSortOrder | null;
  cursor: string | null;
  pageSize: number | null;
}

export interface CorpusListRequestInput {
  sourceId: CorpusSourceId;
  parentPath?: string;
  mode: CorpusListMode;
  query?: string | null;
  extension?: string | null;
  sortField?: CorpusSortField | null;
  sortOrder?: CorpusSortOrder | null;
  cursor?: string | null;
  pageSize?: number | null;
}

export interface CorpusEntryPageDto {
  sourceId: CorpusSourceId;
  parentPath: string;
  entries: CorpusEntryDto[];
  nextCursor: string | null;
  totalEstimate: number | null;
}

export interface CorpusEntryContentDto {
  sourceId: CorpusSourceId;
  path: string;
  name: string;
  mimeType: string;
  language: string | null;
  sizeBytes: number;
  modifiedAt: string | null;
  text: string | null;
  lineCount: number | null;
  binary: boolean;
  tooLarge: boolean;
  rootPath: string | null;
}

export interface CorpusSearchRequestDto {
  sourceId: CorpusSourceId;
  query: string;
  pathPrefix: string | null;
  cursor: string | null;
  pageSize: number | null;
}

export interface CorpusSearchRequestInput {
  sourceId: CorpusSourceId;
  query: string;
  pathPrefix?: string | null;
  cursor?: string | null;
  pageSize?: number | null;
}

export interface CorpusSearchHitDto {
  sourceId: CorpusSourceId;
  path: string;
  name: string;
  language: string | null;
  startLine: number | null;
  endLine: number | null;
  snippet: string;
  score: number;
  matchKind: CorpusSearchMatchKind;
}

export interface CorpusSearchPageDto {
  sourceId: CorpusSourceId;
  hits: CorpusSearchHitDto[];
  nextCursor: string | null;
  indexState: CorpusIndexState;
}

/**
 * Capability-annotated reference attached to a `SourceWithMetadata` when
 * opened in the unified Reader from a `CorpusSource`.
 */
export interface CorpusSourceRef {
  sourceId: CorpusSourceId;
  entryPath: string;
  rootPath?: string | null;
  line?: number | null;
  canOpenInExplorer?: boolean;
  canRevealInFileManager?: boolean;
}
