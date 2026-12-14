import type * as Wire from '@/lib/bindings';
import { apiCall } from '@/shared/ipc/transport';
import type { ApiResult } from '@/types';

import type { ReviewLensDto, SavedReviewLensDto, SaveReviewLensInputDto } from './reviewTypes';

/**
 * Review lens commands: assigning a lens to a review and managing reusable
 * saved rubrics. Spread into `gitReviewApi` in `client.ts`.
 */
export const gitReviewLensesApi = {
  /** Sets the active review lens on a review and returns the updated review. */
  gitReviewSetLens: (reviewId: string, lens: ReviewLensDto): Promise<ApiResult<Wire.GitReviewDto>> =>
    apiCall('git_review_set_lens', { reviewId, lens }),

  /** Lists all saved reusable review lenses, ordered by position. */
  gitReviewLenses: (): Promise<ApiResult<SavedReviewLensDto[]>> => apiCall('git_review_lenses'),

  /** Creates or updates a saved reusable review lens. */
  gitReviewSaveLens: (input: SaveReviewLensInputDto): Promise<ApiResult<SavedReviewLensDto>> =>
    apiCall('git_review_save_lens', { input }),

  /** Deletes a saved reusable review lens by id. */
  gitReviewDeleteLens: (id: string): Promise<ApiResult<null>> => apiCall('git_review_delete_lens', { id }),

  /** Loads a user-picked rubric file from disk via Review's bounded document port. */
  gitReviewReadRubricFile: (path: string): Promise<ApiResult<string>> =>
    apiCall('git_review_read_rubric_file', { path }),
};
