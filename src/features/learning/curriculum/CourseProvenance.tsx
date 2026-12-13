import { ArrowRight } from 'lucide-react';

import { OutlineReviewPanel, type OutlineOperation } from '@/features/learning/curriculum/OutlineReviewPanel';
import type { useLearningMemory } from '@/features/learning/memory/useLearningMemory';
import type { useQuizOverview } from '@/features/learning/quizzes/useQuizzes';
import { SourceLine } from '@/features/learning/sources/SourceLine';
import type { useRepairLearningOutline } from '@/features/learning/workspace/useLearningStudio';
import type { LearningProgramDto } from '@/lib/bindings';

/** How the review schedule reads in the evidence summary, and what it says under it. */
function dueForRecheck(active: boolean, memory: ReturnType<typeof useLearningMemory>) {
  if (!active) return { value: 'After acceptance', detail: 'Review scheduling starts with accepted work' };
  if (memory.isError) return { value: 'Unavailable', detail: 'Could not load the review schedule' };
  return { value: memory.data ? `${memory.data.dueCount} due` : 'Loading', detail: 'FSRS 6 review schedule' };
}

/** Where the learner stands on each signal of progress, and what the course was made from. */
export function CourseProvenance({ program, outlineGeneration, repair, quizzes, memory, lessonsReady, lessonsTotal, saving, onOpenSources }: {
  program: LearningProgramDto;
  outlineGeneration?: OutlineOperation;
  repair: ReturnType<typeof useRepairLearningOutline>;
  quizzes: ReturnType<typeof useQuizOverview>;
  memory: ReturnType<typeof useLearningMemory>;
  lessonsReady: number;
  lessonsTotal: number;
  /** A save is in flight, so the learner cannot move to the sources. */
  saving: boolean;
  onOpenSources: () => void;
}) {
  const active = program.summary.status === 'active';
  const overview = quizzes.data;
  const testsPassed = overview?.modules.filter((module) => module.test.verdict === 'passed').length ?? 0;
  const due = dueForRecheck(active, memory);
  const evidence = [
    { label: 'Encountered', value: `${lessonsReady} of ${lessonsTotal}`, detail: 'Lessons prepared' },
    { label: 'Checked', value: overview ? `${overview.quizzesPassed} of ${overview.quizzesTotal}` : '—', detail: 'Lesson quizzes passed' },
    { label: 'Demonstrated', value: overview ? `${testsPassed} of ${overview.modules.length}` : '—', detail: 'Module tests passed' },
    { label: 'Due for recheck', ...due },
  ];
  const sources = program.sources;
  return (
    <details className="studio-course-provenance border border-border-subtle px-4">
      <summary className="min-h-9 cursor-pointer py-2.5 text-xs font-semibold text-text-secondary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring">Progress, source materials & authorship</summary>
      <div className="grid gap-3 pb-4 md:grid-cols-2 xl:grid-cols-3">
        <section className="rounded-xl border border-border-subtle bg-bg p-4">
          <div className="text-xxs font-semibold uppercase tracking-wider text-text-muted">Outcome evidence</div>
          <h3 className="mt-1 font-sans text-base font-semibold tracking-tight text-text-primary">Where you are</h3>
          <p className="mt-1 text-xs leading-5 text-text-muted">Different signals answer different questions.</p>
          <div className="mt-3 space-y-2.5">
            {evidence.map((row) => (
              <div key={row.label} className="border-t border-border-subtle pt-2 first:border-0 first:pt-0">
                <div className="flex items-baseline justify-between gap-2">
                  <span className="text-xs font-medium text-text-secondary">{row.label}</span>
                  <span className="text-xs font-semibold tabular-nums text-text-primary">{row.value}</span>
                </div>
                <div className="mt-0.5 text-xs text-text-muted">{row.detail}</div>
              </div>
            ))}
          </div>
          <p className="mt-3 rounded-lg bg-surface px-3 py-2 text-xs leading-5 text-text-secondary">A quiz result is evidence from one attempt; it does not establish mastery or job readiness.</p>
        </section>
        <section className="rounded-xl border border-border-subtle bg-bg p-4">
          <h3 className="text-sm font-semibold text-text-primary">Source materials</h3>
          <p className="mt-1 text-xs leading-5 text-text-secondary">{sources.length ? `${sources.length} original ${sources.length === 1 ? 'source snapshot' : 'source snapshots'} grounding this program.` : 'No source snapshots are attached.'}</p>
          <OutlineReviewPanel program={program} generation={outlineGeneration} repair={repair} placement="provenance" />
          {active && (
            <button type="button" disabled={saving} onClick={onOpenSources} className="mt-3 inline-flex h-8 items-center text-xs font-medium text-accent hover:underline disabled:opacity-50">
              Open source library <ArrowRight size={14} className="ml-1" />
            </button>
          )}
          {sources.length > 0 && (
            <details className="mt-3">
              <summary className="cursor-pointer py-1.5 text-xs font-medium text-text-muted hover:text-text-primary">Original outline excerpts</summary>
              <SourceLine ids={sources.map((item) => item.id)} sources={sources} />
            </details>
          )}
        </section>
        <section className="rounded-xl border border-border-subtle bg-bg p-4">
          <h3 className="text-sm font-semibold text-text-primary">Course authorship</h3>
          <p className="mt-2 text-xs leading-5 text-text-secondary">Generated with {program.modelName || 'the selected model'}{sources.length ? ' using your chosen sources' : ' from general knowledge'}. {!sources.length ? 'Topic-based course — add references in Sources to ground future lessons. ' : ''}The outline is saved before review. Corrections are rechecked and unresolved findings remain available for repair. Lesson material receives its own review and source checks. Lesson answer keys are model-authored and shown after submission.</p>
        </section>
      </div>
    </details>
  );
}
