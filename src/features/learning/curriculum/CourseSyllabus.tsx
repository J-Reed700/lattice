import { useRef, useState, type ReactNode } from 'react';

import { ArrowRight, Check, ChevronDown, Clock3, Layers3 } from 'lucide-react';

import { OutlineCitation } from '@/features/learning/curriculum/OutlineEvidence';
import { findOutlineCitation } from '@/features/learning/model/evidencePresentation';
import type {
  LearningModuleDto,
  LearningOutlineCitationDto,
  LearningOutlineEvidenceDto,
  LearningProgramDto,
} from '@/lib/bindings';
import { Editable } from '@/shared/edits/Editable';

export function CourseSyllabus({
  program,
  moduleId,
  onSelect,
  onSelectModule,
  evidence,
  onOpenCitation,
  compact = false,
  renderTopics,
}: {
  /** What to show under a lesson's objective, e.g. its planned topics. */
  renderTopics?: (lessonId: string) => ReactNode;
  compact?: boolean;
  program: LearningProgramDto;
  moduleId: string;
  evidence?: LearningOutlineEvidenceDto | null;
  onOpenCitation?: (citation: LearningOutlineCitationDto) => void;
  onSelect: (module: LearningModuleDto, lessonId: string) => void;
  onSelectModule: (module: LearningModuleDto) => void;
}) {
  const trigger = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(program.summary.status === 'draft');
  const lessons = program.modules.flatMap((module) => module.lessons);
  const minutes = lessons.reduce((total, lesson) => total + lesson.estimatedMinutes, 0);
  const completed = lessons.filter((lesson) => lesson.completed).length;
  const afterChoosing = () => {
    if (!compact) return;
    setOpen(false);
    trigger.current?.focus();
  };

  return (
    <section
      className={compact ? 'relative min-w-0' : 'mt-3 overflow-hidden rounded-xl border border-border-subtle bg-surface shadow-sm'}
      aria-label="Course syllabus"
      onKeyDown={(event) => {
        if (event.key === 'Escape') {
          setOpen(false);
          trigger.current?.focus();
        }
      }}
    >
      <button
        ref={trigger}
        type="button"
        onClick={() => setOpen(!open)}
        aria-label={compact ? 'Your course journey' : undefined}
        aria-expanded={open}
        aria-controls="course-syllabus-content"
        className={compact ? 'inline-flex h-8 items-center gap-1.5 rounded-lg px-2 text-left text-xs font-medium text-text-secondary transition-colors hover:bg-surface-raised hover:text-text-primary' : 'flex min-h-16 w-full items-center gap-3 px-5 py-3 text-left'}
      >
        <Layers3 size={compact ? 14 : 19} className={compact ? 'shrink-0' : 'shrink-0 text-accent'} />
        <span className="min-w-0 flex-1">
          <span className={compact ? 'block text-xs font-medium text-inherit' : 'block text-sm font-semibold text-text-primary'}>{compact ? 'Syllabus' : 'Your course journey'}</span>
          <span className={compact ? 'sr-only' : 'mt-1 block text-xs leading-5 text-text-muted'}>
            {program.modules.length} {program.modules.length === 1 ? 'module' : 'modules'} · {lessons.length} {lessons.length === 1 ? 'lesson' : 'lessons'} · about {minutes < 60 ? `${minutes} minutes` : `${Math.round(minutes / 60)} hours`}
            {program.summary.status === 'active' && ` · ${completed} lessons complete`}
          </span>
        </span>
        <ChevronDown size={compact ? 13 : 17} className={`shrink-0 text-text-muted transition ${open ? 'rotate-180' : ''}`} />
      </button>

      <div
        id="course-syllabus-content"
        hidden={!open}
        className={compact ? 'surface-pop absolute right-0 top-full z-30 mt-1.5 max-h-[75vh] w-[min(920px,calc(100vw-3rem))] overflow-y-auto rounded-xl bg-surface-overlay p-5 shadow-lg' : 'border-t border-border-subtle p-4 sm:p-5'}
      >
        <p className="mb-5 max-w-3xl text-sm leading-6 text-text-secondary">
          {program.summary.status === 'draft'
            ? 'Review the whole progression before you begin. Choose a module to open it, or a lesson to inspect its objective. Your pace is flexible, and you can revise upcoming work in the Plan.'
            : 'Follow the sequence or revisit a topic: choose a module to pick up at its next lesson, or a lesson to go straight to it. Opening a lesson never marks it complete.'}
        </p>
        {evidence?.unavailableCount ? (
          <p className="mb-4 rounded-lg border border-border-subtle bg-surface-sunken/70 p-3 text-xs leading-5 text-text-secondary">
            {evidence.unavailableCount} saved outline {evidence.unavailableCount === 1 ? 'citation is' : 'citations are'} hidden because the visible plan changed or the exact saved passage is unavailable.
          </p>
        ) : null}
        <ol className="grid gap-4 lg:grid-cols-2">
          {program.modules.map((module, index) => {
            const done = module.lessons.filter((lesson) => lesson.completed).length;
            const summaryCitation = findOutlineCitation(evidence, 'module_summary', module.id, module.summary);
            return (
              <li key={module.id} className={`min-w-0 rounded-xl border p-4 ${moduleId === module.id ? 'border-accent/40 bg-accent-muted/45' : 'border-border-subtle bg-bg/40'}`}>
                <div className="flex items-start gap-3">
                  <span className="grid h-8 w-8 shrink-0 place-items-center rounded-lg bg-surface font-mono text-xs font-semibold text-accent shadow-2xs ring-1 ring-border-subtle">
                    {done === module.lessons.length && done > 0 ? <Check size={15} /> : String(index + 1).padStart(2, '0')}
                  </span>
                  <div className="min-w-0 flex-1">
                    <span className="text-xs font-medium text-accent">Module {index + 1}{index === program.modules.length - 1 && ' · Final module'}</span>
                    <Editable content={{ kind: 'learning.module', key: module.id }} label={`module: ${module.title}`}>
                      <h3 className="mt-1 font-sans text-lg font-semibold leading-snug tracking-[-0.02em] text-text-primary">
                        <button
                          type="button"
                          aria-current={moduleId === module.id ? 'true' : undefined}
                          onClick={() => {
                            onSelectModule(module);
                            afterChoosing();
                          }}
                          className="studio-syllabus-module group inline-flex items-center gap-2 text-left hover:text-accent focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-accent"
                        >
                          {module.title}
                          <ArrowRight size={14} aria-hidden="true" className="shrink-0 text-accent opacity-0 group-hover:opacity-100 group-focus-visible:opacity-100" />
                        </button>
                      </h3>
                      <p className="mt-2 text-xs leading-5 text-text-secondary">{module.summary}</p>
                    </Editable>
                    <OutlineCitation citation={summaryCitation} onOpen={onOpenCitation} />
                  </div>
                </div>
                {Boolean(module.prerequisiteModuleIds?.length) && (
                  <p className="mt-3 text-xs text-text-muted">
                    Builds on {module.prerequisiteModuleIds?.map((id) => program.modules.find((candidate) => candidate.id === id)?.title).filter(Boolean).join(', ')}
                  </p>
                )}
                {module.project && (
                  <details className="mt-4 rounded-xl border border-accent/20 bg-surface p-3">
                    <summary className="cursor-pointer text-sm font-semibold text-accent">{index === program.modules.length - 1 ? 'Capstone' : 'Project milestone'} · {module.project.title}</summary>
                    <p className="mt-3 text-xs leading-5 text-text-secondary">{module.project.brief}</p>
                    <h4 className="mt-3 text-xs font-semibold">What you’ll produce</h4>
                    <ul className="mt-2 list-disc space-y-1 pl-4 text-xs leading-5 text-text-secondary">{module.project.deliverables.map((deliverable) => <li key={deliverable}>{deliverable}</li>)}</ul>
                    <h4 className="mt-3 text-xs font-semibold">What good work looks like</h4>
                    <ul className="mt-2 list-disc space-y-1 pl-4 text-xs leading-5 text-text-secondary">{module.project.successCriteria.map((criterion) => <li key={criterion}>{criterion}</li>)}</ul>
                  </details>
                )}
                <ul className="mt-4 space-y-3">
                  {module.outcomes.map((outcome, outcomeIndex) => (
                    <li key={`${outcomeIndex}-${outcome}`} className="text-xs leading-5 text-text-secondary">
                      <div className="flex gap-2"><Check size={13} className="mt-1 shrink-0 text-accent" /><span>{outcome}</span></div>
                      <OutlineCitation citation={findOutlineCitation(evidence, 'outcome', module.id, outcome, outcomeIndex)} onOpen={onOpenCitation} className="ml-5" />
                    </li>
                  ))}
                </ul>
                <ol className="mt-4 divide-y divide-border-subtle border-t border-border-subtle">
                  {module.lessons.map((lesson, lessonIndex) => (
                    <li key={lesson.id} className="py-1">
                      <Editable content={{ kind: 'learning.lesson', key: lesson.id }} label={`lesson: ${lesson.title}`}>
                        <button
                          type="button"
                          onClick={() => {
                            onSelect(module, lesson.id);
                            afterChoosing();
                          }}
                          className="group flex min-h-10 w-full items-center gap-2 py-1.5 text-left text-sm hover:text-accent"
                        >
                          <span className="w-8 shrink-0 text-xs tabular-nums text-text-muted">{lesson.completed ? <Check size={14} className="text-accent" /> : `${index + 1}.${lessonIndex + 1}`}</span>
                          <span className="min-w-0 flex-1 text-text-primary">{lesson.title}</span>
                          <span className="inline-flex shrink-0 items-center gap-1 text-xs text-text-muted"><Clock3 size={12} />{lesson.estimatedMinutes}m</span>
                          <ArrowRight size={13} className="shrink-0 text-accent opacity-0 group-hover:opacity-100 group-focus-visible:opacity-100" />
                        </button>
                        <p className="ml-10 text-xs leading-5 text-text-muted">{lesson.objective}</p>
                      </Editable>
                      <OutlineCitation citation={findOutlineCitation(evidence, 'lesson_objective', module.id, lesson.objective, lessonIndex, lesson.id)} onOpen={onOpenCitation} className="ml-10" />
                      {renderTopics && <div className="ml-10">{renderTopics(lesson.id)}</div>}
                    </li>
                  ))}
                </ol>
              </li>
            );
          })}
        </ol>
      </div>
    </section>
  );
}
