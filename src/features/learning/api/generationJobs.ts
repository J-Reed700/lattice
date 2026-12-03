import type * as Wire from '@/lib/bindings';
import type { ApiResult } from '@/types';

import { learningCall } from './learningCall';

export const generationJobsApi = {
  startLearningGenerationJob: (
    request: Wire.StartLearningGenerationJobRequestDto,
  ): Promise<ApiResult<Wire.LearningGenerationJob>> =>
    learningCall('start_learning_generation_job', { request }),

  cancelLearningGenerationJob: (
    request: Wire.LearningGenerationJobActionRequestDto,
  ): Promise<ApiResult<Wire.LearningGenerationJob>> =>
    learningCall('cancel_learning_generation_job', { request }),

  retryLearningGenerationJob: (
    request: Wire.LearningGenerationJobActionRequestDto,
  ): Promise<ApiResult<Wire.LearningGenerationJob>> =>
    learningCall('retry_learning_generation_job', { request }),

  prioritizeLearningGenerationJob: (
    request: Wire.LearningGenerationJobActionRequestDto,
  ): Promise<ApiResult<Wire.LearningGenerationJob>> =>
    learningCall('prioritize_learning_generation_job', { request }),

  prepareLearningLessons: (
    request: Wire.StartLearningLessonsJobsRequestDto,
  ): Promise<ApiResult<Wire.LearningGenerationJob[]>> =>
    learningCall('prepare_learning_lessons', { request }),

  resetLearningLessonPreparation: (
    request: Wire.ResetLearningLessonPreparationRequestDto,
  ): Promise<ApiResult<Wire.ResetLearningLessonPreparationResultDto>> =>
    learningCall('reset_learning_lesson_preparation', { request }),

  getLearningGenerationJob: (
    id: string,
  ): Promise<ApiResult<Wire.LearningGenerationJob>> =>
    learningCall('get_learning_generation_job', { id }),
};
