import type * as Wire from '@/lib/bindings';
import { apiCall } from '@/shared/ipc/transport';
import type { ApiResult } from '@/types';

export const explorerApi = {
  /** Canonicalises a folder the user picked; it must be an existing directory. */
  explorerResolveRoot: (
    path: string,
  ): Promise<ApiResult<Wire.ExplorerRootDto>> =>
    apiCall('explorer_resolve_root', { path }),

  /** One level of a directory under `root`; `path` is relative, `""` is the root. */
  explorerListDir: (
    root: string,
    path: string,
  ): Promise<ApiResult<Wire.ExplorerListingDto>> =>
    apiCall('explorer_list_dir', { root, path }),

  explorerReadFile: (
    root: string,
    path: string,
  ): Promise<ApiResult<Wire.ExplorerFileDto>> =>
    apiCall('explorer_read_file', { root, path }),

  /** Reads raw bytes of a file inside an Explorer folder root for binary previews. */
  explorerReadFileBytes: async (
    root: string,
    path: string,
  ): Promise<ApiResult<Uint8Array>> => {
    const result = await apiCall('explorer_read_file_bytes', { root, path });
    if (!result.ok) return result;
    return { ok: true, data: new Uint8Array(result.data) };
  },

  /**
   * Saves the edited text of a file, if the file is still the version `expectedFingerprint`
   * names. When the disk's version has moved on nothing is written, and the reply carries it.
   */
  explorerSaveFile: (
    root: string,
    path: string,
    expectedFingerprint: string,
    text: string,
  ): Promise<ApiResult<Wire.SaveOutcomeDto>> =>
    apiCall('explorer_save_file', { root, path, expectedFingerprint, text }),

  /** Files a path from an answer most likely means: itself, else by path ending, else by name. */
  explorerLocateFile: (
    root: string,
    path: string,
  ): Promise<ApiResult<string[]>> =>
    apiCall('explorer_locate_file', { root, path }),

  explorerSearch: (
    root: string,
    query: string,
    options: {
      regex?: boolean;
      pathPrefix?: string | null;
      maxResults?: number | null;
    } = {},
  ): Promise<ApiResult<Wire.ExplorerSearchResultDto>> =>
    apiCall('explorer_search', {
      root,
      query,
      regex: options.regex ?? false,
      pathPrefix: options.pathPrefix ?? null,
      maxResults: options.maxResults ?? null,
    }),

  /** Binds a conversation to a folder; `null` unbinds it. */
  setConversationExplorerRoot: (
    conversationId: string,
    root: string | null,
  ): Promise<ApiResult<null>> =>
    apiCall('set_conversation_explorer_root', { conversationId, root }),

  /** Opens the folder's search index and starts or resumes indexing; closes any other. */
  explorerIndexOpen: (
    root: string,
  ): Promise<ApiResult<Wire.FolderIndexStatusDto>> =>
    apiCall('explorer_index_open', { root }),

  /** Closes the open folder's index (watcher, indexing, database). */
  explorerIndexClose: (): Promise<ApiResult<null>> =>
    apiCall('explorer_index_close'),

  explorerIndexStatus: (
    root: string,
  ): Promise<ApiResult<Wire.FolderIndexStatusDto>> =>
    apiCall('explorer_index_status', { root }),

  /** Wipes the folder's index and builds it again. */
  explorerIndexRebuild: (
    root: string,
  ): Promise<ApiResult<Wire.FolderIndexStatusDto>> =>
    apiCall('explorer_index_rebuild', { root }),

  /** The folders picked in the Explorer, pinned first, each with its threads and index. */
  explorerFoldersList: (): Promise<ApiResult<Wire.ExplorerFolderListDto>> =>
    apiCall('explorer_folders_list'),

  /** Renames a folder in the list; an empty name goes back to the folder's own. */
  explorerFolderRename: (
    root: string,
    name: string,
  ): Promise<ApiResult<null>> =>
    apiCall('explorer_folder_rename', { root, name }),

  explorerFolderSetPinned: (
    root: string,
    pinned: boolean,
  ): Promise<ApiResult<null>> =>
    apiCall('explorer_folder_set_pinned', { root, pinned }),

  /** Remembers the thread the folder's chat shows, so the folder reopens on it. */
  explorerFolderSetLastThread: (
    root: string,
    conversationId: string,
  ): Promise<ApiResult<null>> =>
    apiCall('explorer_folder_set_last_thread', { root, conversationId }),

  /**
   * Sets a folder's system prompt (empty for none) and the space its threads
   * belong to. Its threads move to that space; returns how many moved.
   */
  explorerFolderSetSettings: (
    root: string,
    instructions: string,
    spaceId: string,
  ): Promise<ApiResult<number>> =>
    apiCall('explorer_folder_set_settings', { root, instructions, spaceId }),

  /** Deletes the folder's own index and keeps it listed; the next open builds it again. */
  explorerFolderDeleteIndex: (root: string): Promise<ApiResult<null>> =>
    apiCall('explorer_folder_delete_index', { root }),

  /** Removes a folder and its own index from the list; with `deleteThreads`, its threads too. */
  explorerFolderRemove: (
    root: string,
    deleteThreads: boolean,
  ): Promise<ApiResult<number>> =>
    apiCall('explorer_folder_remove', { root, deleteThreads }),
};
