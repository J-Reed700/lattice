import { ArrowRight, BookOpenCheck } from 'lucide-react';

import { ProgressRing } from '@/components/ui';
import { coursePercent, type HomeCourse } from '@/features/dashboard/model/homeCourses';
import { cn } from '@/lib/utils';

export function buildCourseResumePath(course: HomeCourse): string {
  const params = new URLSearchParams({ course: course.summary.id });
  if (course.currentLessonId) {
    params.set('lesson', course.currentLessonId);
  }
  return `/studio?${params.toString()}`;
}

function courseStatusInfo(course: HomeCourse['summary']): {
  label: string;
  cta: string;
  shortCta: string;
  pillClass: string;
} {
  if (course.status === 'draft') {
    return {
      label: 'Draft',
      cta: 'Review outline',
      shortCta: 'Outline',
      pillClass: 'bg-surface-sunken text-text-secondary ring-1 ring-inset ring-border-subtle',
    };
  }
  if (course.lessonCount > 0 && course.completedLessons >= course.lessonCount) {
    return {
      label: 'Completed',
      cta: 'Review course',
      shortCta: 'Review',
      pillClass: 'bg-success-muted text-success-fg',
    };
  }
  if (course.completedLessons === 0) {
    return {
      label: 'Ready',
      cta: 'Start lesson',
      shortCta: 'Start',
      pillClass: 'bg-accent-muted text-accent',
    };
  }
  return {
    label: 'In progress',
    cta: 'Continue lesson',
    shortCta: 'Resume',
    pillClass: 'bg-accent-muted text-accent',
  };
}

export interface ContinueLearningSectionProps {
  courses: readonly HomeCourse[];
  error?: Error | null;
  onRetry?: () => void;
  onNavigate: (path: string) => void;
}

export function ContinueLearningSection({
  courses,
  error,
  onRetry,
  onNavigate,
}: ContinueLearningSectionProps) {
  const primary = courses[0] ?? null;
  const secondary = courses.slice(1);

  return (
    <section>
      <div className="mb-2.5 flex items-baseline justify-between px-0.5">
        <h2 className="text-ui font-medium tracking-[-0.01em] text-text-secondary">Continue learning</h2>
        <button
          type="button"
          onClick={() => onNavigate('/studio')}
          className="text-xs font-medium text-text-muted transition-colors duration-fast hover:text-accent focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
        >
          Open studio
        </button>
      </div>

      {error && !primary ? (
        <div
          role="alert"
          className="flex items-center justify-between gap-3 rounded-xl border border-border-subtle bg-surface px-4 py-3.5 text-xs text-text-secondary shadow-sm"
        >
          <span className="truncate">Couldn&rsquo;t load courses: {error.message}</span>
          {onRetry ? (
            <button
              type="button"
              onClick={onRetry}
              className="shrink-0 font-medium text-accent hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            >
              Retry
            </button>
          ) : null}
        </div>
      ) : !primary ? (
        <button
          type="button"
          onClick={() => onNavigate('/studio?new=1')}
          className="pressable group flex w-full items-center gap-3.5 rounded-xl border border-border-subtle bg-surface px-4 py-3.5 text-left shadow-sm transition-[transform,border-color,box-shadow,scale] duration-base hover:-translate-y-px hover:border-border-default hover:shadow-md focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
        >
          <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-accent-muted text-accent ring-1 ring-inset ring-accent/12">
            <BookOpenCheck className="h-[17px] w-[17px]" strokeWidth={1.65} />
          </span>
          <span className="min-w-0 flex-1">
            <span className="block font-sans text-ui font-semibold tracking-[-0.015em] text-text-primary">
              Start a course in Studio
            </span>
            <span className="mt-0.5 block truncate text-xs text-text-muted">
              Turn your documents and notes into structured lessons, practice, and recall.
            </span>
          </span>
          <span className="inline-flex shrink-0 items-center gap-1 text-xs font-semibold text-accent">
            New course
            <ArrowRight className="h-3.5 w-3.5 transition-transform duration-fast group-hover:translate-x-0.5" strokeWidth={1.75} />
          </span>
        </button>
      ) : (
        <div className="space-y-2.5">
          {/* Primary course card */}
          {(() => {
            const summary = primary.summary;
            const hasLessons = summary.lessonCount > 0;
            const pct = coursePercent(summary);
            const status = courseStatusInfo(summary);
            return (
              <button
                type="button"
                onClick={() => onNavigate(buildCourseResumePath(primary))}
                className="pressable group block w-full rounded-xl border border-border-subtle bg-surface p-5 text-left shadow-sm transition-[transform,border-color,box-shadow,scale] duration-base hover:-translate-y-px hover:border-border-default hover:shadow-md focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
              >
                <div className="flex items-start justify-between gap-4">
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-2.5">
                      <span
                        className={cn(
                          'inline-flex items-center rounded-md px-2 py-0.5 text-[11px] font-semibold tracking-[-0.01em]',
                          status.pillClass,
                        )}
                      >
                        {status.label}
                      </span>
                      {hasLessons ? (
                        <span className="text-xs tabular-nums text-text-muted">
                          {summary.completedLessons} of {summary.lessonCount}{' '}
                          {summary.lessonCount === 1 ? 'lesson' : 'lessons'} · {pct}%
                        </span>
                      ) : null}
                    </div>

                    <h3 className="mt-2.5 truncate font-sans text-[19px] font-semibold leading-snug tracking-[-0.025em] text-text-primary">
                      {summary.title}
                    </h3>

                    {primary.currentLessonTitle ? (
                      <div className="mt-1 flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-0.5 text-xs">
                        {primary.currentModuleTitle ? (
                          <span className="min-w-0 max-w-full truncate text-text-muted">
                            {primary.currentModuleTitle}
                          </span>
                        ) : null}
                        {primary.currentModuleTitle ? (
                          <span aria-hidden="true" className="shrink-0 text-text-disabled">·</span>
                        ) : null}
                        <span className="min-w-0 max-w-full truncate font-semibold text-text-primary">
                          {primary.currentLessonTitle}
                        </span>
                      </div>
                    ) : summary.goal ? (
                      <p className="mt-1 line-clamp-1 text-xs text-text-muted">{summary.goal}</p>
                    ) : null}
                  </div>

                  {hasLessons ? (
                    <ProgressRing
                      percent={pct}
                      active={summary.status === 'active'}
                      size={46}
                      strokeWidth={3.5}
                      ariaLabel={`${summary.title} progress`}
                    />
                  ) : null}
                </div>

                <div className="mt-4 flex items-center justify-between gap-3 border-t border-border-subtle pt-3.5 text-xs">
                  <span className="inline-flex items-center gap-1.5 tabular-nums text-text-muted">
                    <span>
                      {summary.moduleCount} {summary.moduleCount === 1 ? 'module' : 'modules'}
                    </span>
                    {primary.currentLessonMinutes ? (
                      <>
                        <span aria-hidden="true">·</span>
                        <span>~{primary.currentLessonMinutes}m</span>
                      </>
                    ) : null}
                  </span>
                  <span className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-action px-3.5 text-xs font-semibold text-action-fg shadow-action transition-colors duration-fast group-hover:bg-action-hover">
                    {status.cta}
                    <ArrowRight
                      className="h-3.5 w-3.5 transition-transform duration-fast group-hover:translate-x-0.5"
                      strokeWidth={2}
                      aria-hidden="true"
                    />
                  </span>
                </div>
              </button>
            );
          })()}

          {/* Secondary active courses */}
          {secondary.length > 0 ? (
            <div className="grid gap-2.5 sm:grid-cols-2">
              {secondary.map((course) => {
                const summary = course.summary;
                const hasLessons = summary.lessonCount > 0;
                const pct = coursePercent(summary);
                const status = courseStatusInfo(summary);
                return (
                  <button
                    key={summary.id}
                    type="button"
                    onClick={() => onNavigate(buildCourseResumePath(course))}
                    className="pressable group flex flex-col justify-between rounded-xl border border-border-subtle bg-surface p-4 text-left shadow-sm transition-[transform,border-color,box-shadow,scale] duration-base hover:-translate-y-px hover:border-border-default hover:shadow-md focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <div>
                      <div className="flex items-center justify-between gap-2">
                        <span className="truncate font-sans text-ui font-semibold tracking-[-0.02em] text-text-primary">
                          {summary.title}
                        </span>
                        {hasLessons ? (
                          <span className="shrink-0 text-[11px] tabular-nums text-text-muted">
                            {summary.completedLessons}/{summary.lessonCount}
                          </span>
                        ) : (
                          <span className="shrink-0 text-[11px] text-text-muted">
                            {status.label}
                          </span>
                        )}
                      </div>
                      <p className="mt-0.5 truncate text-xs text-text-muted">
                        {course.currentLessonTitle
                          ? course.currentLessonTitle
                          : summary.goal || status.label}
                      </p>
                    </div>

                    <div className="mt-3 flex items-center gap-2.5">
                      {hasLessons ? (
                        <div
                          role="progressbar"
                          aria-label={`${summary.title} progress`}
                          aria-valuenow={pct}
                          aria-valuemin={0}
                          aria-valuemax={100}
                          className="h-1.5 flex-1 overflow-hidden rounded-full bg-[hsl(var(--text-primary)/0.08)]"
                        >
                          <div
                            className="h-full rounded-full bg-accent"
                            style={{ width: `${Math.max(pct, summary.completedLessons > 0 ? 6 : 0)}%` }}
                          />
                        </div>
                      ) : (
                        <span className="flex-1 text-[11px] text-text-muted">
                          {summary.moduleCount > 0
                            ? `${summary.moduleCount} ${summary.moduleCount === 1 ? 'module' : 'modules'}`
                            : 'Outline draft'}
                        </span>
                      )}
                      <span className="shrink-0 text-[11px] font-semibold text-accent opacity-85 transition-opacity duration-fast group-hover:opacity-100">
                        {status.shortCta} →
                      </span>
                    </div>
                  </button>
                );
              })}
            </div>
          ) : null}
        </div>
      )}
    </section>
  );
}
