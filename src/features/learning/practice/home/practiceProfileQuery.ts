import { queryOptions } from '@tanstack/react-query';

import { learningPracticeProfileKey } from '@/features/learning/api/learningQueryKeys';

import { practiceHomeApi } from './practiceHomeApi';

/** How a course's practice profile is read. */
export const practiceProfileQuery = (programId: string) =>
  queryOptions({
    queryKey: learningPracticeProfileKey(programId),
    queryFn: () => practiceHomeApi.getProfile(programId),
    enabled: Boolean(programId),
    retry: false,
  });
