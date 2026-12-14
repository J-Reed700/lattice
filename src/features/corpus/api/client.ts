import { apiCall } from '@/shared/ipc/transport';
import type { ApiResult } from '@/types';

import type {
  CorpusEntryContentDto,
  CorpusEntryPageDto,
  CorpusListRequestDto,
  CorpusListRequestInput,
  CorpusSearchPageDto,
  CorpusSearchRequestDto,
  CorpusSearchRequestInput,
  CorpusSourceDto,
  CorpusSourceId,
} from '../model/types';

function toListRequestDto(input: CorpusListRequestInput): CorpusListRequestDto {
  return {
    sourceId: input.sourceId,
    parentPath: input.parentPath ?? '',
    mode: input.mode,
    query: input.query ?? null,
    extension: input.extension ?? null,
    sortField: input.sortField ?? null,
    sortOrder: input.sortOrder ?? null,
    cursor: input.cursor ?? null,
    pageSize: input.pageSize ?? null,
  };
}

function toSearchRequestDto(input: CorpusSearchRequestInput): CorpusSearchRequestDto {
  return {
    sourceId: input.sourceId,
    query: input.query,
    pathPrefix: input.pathPrefix ?? null,
    cursor: input.cursor ?? null,
    pageSize: input.pageSize ?? null,
  };
}

/**
 * Thin IPC wrappers for the orthogonal `corpus` Tauri plugin.
 *
 * Uses `apiCall` (never raw `invoke()`) and never statically value-imports
 * `@/lib/bindings`, keeping initial-bundle JS overhead at zero.
 */
export const corpusApi = {
  /** Lists all registered corpus sources (Library folders, Explorer workspaces, etc.). */
  listSources: (): Promise<ApiResult<CorpusSourceDto[]>> =>
    apiCall('corpus_list_sources'),

  /** Streams paginated entries (`flat` or `directory` mode) for a single corpus source. */
  listEntries: (
    request: CorpusListRequestInput,
  ): Promise<ApiResult<CorpusEntryPageDto>> =>
    apiCall('corpus_list_entries', { request: toListRequestDto(request) }),

  /** Reads a corpus entry's text content and metadata under the provider's trust boundary. */
  readEntry: (
    sourceId: CorpusSourceId,
    path: string,
  ): Promise<ApiResult<CorpusEntryContentDto>> =>
    apiCall('corpus_read_entry', { sourceId, path }),

  /** Reads a corpus entry's raw bytes over binary IPC without widening `asset://` scope. */
  readEntryBytes: async (
    sourceId: CorpusSourceId,
    path: string,
  ): Promise<ApiResult<Uint8Array>> => {
    const result = await apiCall('corpus_read_entry_bytes', { sourceId, path });
    if (!result.ok) return result;
    return { ok: true, data: new Uint8Array(result.data) };
  },

  /** Searches inside a single corpus source (isolated from vault-wide search when `inVaultSearch` is false). */
  searchSource: (
    request: CorpusSearchRequestInput,
  ): Promise<ApiResult<CorpusSearchPageDto>> =>
    apiCall('corpus_search_source', { request: toSearchRequestDto(request) }),

  /** Reveals a corpus entry in the platform file manager when supported by the source. */
  revealEntry: (
    sourceId: CorpusSourceId,
    path: string,
  ): Promise<ApiResult<null>> =>
    apiCall('corpus_reveal_entry', { sourceId, path }),
};

/**
 * Prefixed client facade registered into `vaultClients` (`src/lib/apiClients.ts`)
 * so `useApi()` / `ApiClient` consumers (including isolated features such as
 * `src/features/reading`) can call corpus commands without cross-feature imports.
 */
export const corpusVaultClient = {
  corpusListSources: corpusApi.listSources,
  corpusListEntries: corpusApi.listEntries,
  corpusReadEntry: corpusApi.readEntry,
  corpusReadEntryBytes: corpusApi.readEntryBytes,
  corpusSearchSource: corpusApi.searchSource,
  corpusRevealEntry: corpusApi.revealEntry,
};
