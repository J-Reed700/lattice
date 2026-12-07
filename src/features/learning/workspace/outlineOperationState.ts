import type { LearningCourseDepth, LearningOutlineProgressDto } from '@/lib/bindings';

import type { QueryClient } from '@tanstack/react-query';


/** What the window knows of one outline operation, which the backend may be running on its behalf. */
export type OutlineOperationState = {
  requestId: string | null;
  isPending: boolean;
  progress: LearningOutlineProgressDto | null;
  cancelling: boolean;
  cancelError?: string;
  error: Error | null;
  finishedProgramId: string | null;
  goal: string | null;
  courseDepth: LearningCourseDepth | null;
  builderFocused: boolean;
  hasLiveChannel: boolean;
};

export const idleOutlineOperation: OutlineOperationState = {
  requestId: null,
  isPending: false,
  progress: null,
  cancelling: false,
  error: null,
  finishedProgramId: null,
  goal: null,
  courseDepth: null,
  builderFocused: false,
  hasLiveChannel: false,
};

const acknowledged = new WeakMap<QueryClient, Set<string>>();

/** The requests whose outcome this client has reported, so a later look at the backend's runs does not report it again. */
export function acknowledgedOutcomes(client: QueryClient): Set<string> {
  let requestIds = acknowledged.get(client);
  if (!requestIds) {
    requestIds = new Set<string>();
    acknowledged.set(client, requestIds);
  }
  return requestIds;
}
