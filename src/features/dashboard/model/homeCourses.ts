import type { LearningProgramDto, LearningProgramSummaryDto } from '@/lib/bindings';

const TOP_HOME_COURSES = 3;

export interface HomeCourse {
  summary: LearningProgramSummaryDto;
  currentLessonId: string | null;
  currentLessonTitle: string | null;
  currentModuleTitle: string | null;
  currentLessonMinutes: number | null;
}

export function isCourseInProgress(
  program: Pick<LearningProgramSummaryDto, 'status' | 'completedLessons' | 'lessonCount'>,
): boolean {
  return program.status === 'active' && program.completedLessons < program.lessonCount;
}

export function coursePercent(
  program: Pick<LearningProgramSummaryDto, 'status' | 'completedLessons' | 'lessonCount'>,
): number {
  if (program.status !== 'active' || program.lessonCount <= 0) return 0;
  return Math.min(100, Math.round((program.completedLessons / program.lessonCount) * 100));
}

export function rankHomeCourses(
  programs: readonly LearningProgramSummaryDto[],
  limit = TOP_HOME_COURSES,
): LearningProgramSummaryDto[] {
  const priority = (program: LearningProgramSummaryDto): number => {
    if (isCourseInProgress(program)) return 0;
    if (program.status === 'active') return 1;
    return 2;
  };
  return [...programs]
    .sort((a, b) => priority(a) - priority(b) || b.createdAt - a.createdAt)
    .slice(0, limit);
}

/**
 * Matches `courseProgress.ts` (`nextCourseStep`): prefer `summary.currentLessonId`
 * only if it is still incomplete, otherwise take the first incomplete lesson.
 * When every lesson is completed, fall back to the final lesson for review.
 */
export function resolveCourseLessonContext(
  summary: LearningProgramSummaryDto,
  detail: LearningProgramDto | null | undefined,
): Omit<HomeCourse, 'summary'> {
  if (!detail || !Array.isArray(detail.modules) || detail.modules.length === 0) {
    return {
      currentLessonId: summary.currentLessonId,
      currentLessonTitle: null,
      currentModuleTitle: null,
      currentLessonMinutes: null,
    };
  }

  if (summary.currentLessonId) {
    for (const mod of detail.modules) {
      const match = mod.lessons.find(
        (lesson) => lesson.id === summary.currentLessonId && !lesson.completed,
      );
      if (match) {
        return {
          currentLessonId: match.id,
          currentLessonTitle: match.title,
          currentModuleTitle: mod.title,
          currentLessonMinutes: match.estimatedMinutes > 0 ? match.estimatedMinutes : null,
        };
      }
    }
  }

  for (const mod of detail.modules) {
    const nextIncomplete = mod.lessons.find((lesson) => !lesson.completed);
    if (nextIncomplete) {
      return {
        currentLessonId: nextIncomplete.id,
        currentLessonTitle: nextIncomplete.title,
        currentModuleTitle: mod.title,
        currentLessonMinutes:
          nextIncomplete.estimatedMinutes > 0 ? nextIncomplete.estimatedMinutes : null,
      };
    }
  }

  for (let i = detail.modules.length - 1; i >= 0; i -= 1) {
    const mod = detail.modules[i];
    const lastLesson = mod.lessons[mod.lessons.length - 1];
    if (lastLesson) {
      return {
        currentLessonId: lastLesson.id,
        currentLessonTitle: lastLesson.title,
        currentModuleTitle: mod.title,
        currentLessonMinutes: lastLesson.estimatedMinutes > 0 ? lastLesson.estimatedMinutes : null,
      };
    }
  }

  return {
    currentLessonId: summary.currentLessonId,
    currentLessonTitle: null,
    currentModuleTitle: null,
    currentLessonMinutes: null,
  };
}
