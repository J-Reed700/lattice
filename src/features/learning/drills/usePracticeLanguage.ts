import { useQuery } from '@tanstack/react-query';

import { practiceProfileQuery } from '@/features/learning/practice/home/practiceProfileQuery';

/** The language of a course's practice profile, once it has been asked for; none when it names none or cannot be read. */
export function usePracticeLanguage(programId: string): { settled: boolean; language: string | null } {
  const query = useQuery(practiceProfileQuery(programId));

  if (!programId) return { settled: true, language: null };
  if (query.isPending) return { settled: false, language: null };
  return { settled: true, language: query.isError ? null : (query.data?.language ?? null) };
}
