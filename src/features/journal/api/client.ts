import type * as Wire from '@/lib/bindings';
import { apiCall } from '@/shared/ipc/transport';
import type {
  ApiResult,
  WorkspaceNote,
  ListWorkspaceNotesResponse,
  QuickCaptureResultDto,
} from '@/types';

export const journalApi = {
  /**
   * Quickly captures text to today's daily note.
   * Appends content to existing note or creates new note if needed.
   * Ideal for inbox-style quick capture workflows.
   *
   * @param content - Text content to append to today's note
   * @returns Which page the capture landed on, so the UI can name it
   */
  quickCapture: async (
    content: string,
    sources?: Wire.SourceDto[],
    conversationIds?: string[],
  ): Promise<ApiResult<QuickCaptureResultDto>> =>
    apiCall('quick_capture', {
      content,
      ...(sources !== undefined ? { sources } : {}),
      ...(conversationIds !== undefined ? { conversationIds } : {}),
    }),

  /**
   * Lists persisted notes in the Daily Notes workspace.
   *
   * With a `journalId`, only the pages that journal owns — which is what a
   * journal's sidebar wants. Without one, every page across every journal,
   * for the cross-journal surfaces (reference inbox, weekly synthesis).
   */
  listWorkspaceNotes: async (
    journalId?: string,
  ): Promise<ApiResult<ListWorkspaceNotesResponse>> =>
    apiCall('list_workspace_notes', {
      request: { journalId: journalId ?? null },
    }),

  /**
   * Creates a new persisted workspace note, owned by `journalId` when given.
   * An unowned page is unfiled and appears in no journal's page list.
   */
  createWorkspaceNote: async (
    title?: string,
    journalId?: string,
  ): Promise<ApiResult<WorkspaceNote>> =>
    apiCall('create_workspace_note', {
      request: { title: title ?? null, journalId: journalId ?? null },
    }),

  /** Appends a reference atomically without replacing another editor's note. */
  captureReference: (
    request: Wire.CaptureReferenceRequestDto,
  ): Promise<ApiResult<Wire.CaptureReferenceResultDto>> =>
    apiCall('capture_reference', { request }),

  /** Saves an editor snapshot only when its revision is current. */
  updateWorkspaceNote: async (
    note: WorkspaceNote,
  ): Promise<ApiResult<WorkspaceNote>> =>
    apiCall('update_workspace_note', { note }),

  /**
   * Deletes a persisted workspace note by id.
   */
  deleteWorkspaceNote: async (noteId: string): Promise<ApiResult<null>> =>
    apiCall('delete_workspace_note', { request: { noteId } }),
};
