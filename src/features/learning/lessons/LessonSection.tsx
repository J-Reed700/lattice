import type { ReactElement, ReactNode } from 'react';

import { ArrowRight } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { CheckAnswerScope, RecallAnswerScope } from '@/features/learning/lessons/active/LessonAnswer';
import { LessonCheck } from '@/features/learning/lessons/active/LessonCheck';
import { LessonCritiqueAction, LessonCritiqueResult } from '@/features/learning/lessons/active/LessonCritique';
import { LessonFromMemory } from '@/features/learning/lessons/active/LessonFromMemory';
import { CitedSection } from '@/features/learning/lessons/CitedSection';
import { DeepenActions, LessonDeepDive } from '@/features/learning/lessons/LessonDeepDive';
import { LessonDeepDiveScope } from '@/features/learning/lessons/LessonDeepDiveScope';
import { SectionFooter } from '@/features/learning/lessons/SectionFooter';
import { UnverifiedStatements, unverifiedStatements } from '@/features/learning/lessons/UnverifiedStatements';
import { SourceLine } from '@/features/learning/sources/SourceLine';
import { SectionTangentBar, StudyTangentSelection } from '@/features/learning/tangents/StudyTangentSelection';
import { MarkdownViewer } from '@/features/reading/components/viewers/MarkdownViewer';
import { useCitationDisplayStore } from '@/features/reading/stores/citationDisplayStore';
import { ListenButton } from '@/features/speech/components/ListenButton';
import type {
  LearningBlockDto,
  LearningBlockKind,
  LearningDeepDiveDto,
  LearningLessonEvidenceDto,
  LearningPracticeCriterionDto,
  LearningSourceDto,
} from '@/lib/bindings';
import { Editable } from '@/shared/edits/Editable';
import type { SourceWithMetadata } from '@/types/conversation';

const LISTEN_CLASS =
  'inline-flex h-6 items-center gap-1 rounded-md px-1.5 text-xxs text-text-tertiary transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring';

export const blockLabels: Record<LearningBlockKind, string> = {
  explanation: 'The idea', worked_example: 'Worked example', contrast: 'Don’t confuse it with', check: 'Your turn',
  guided_practice: 'Try it with guidance', independent_practice: 'Your assignment', reflection: 'From memory', recap: 'Key takeaways',
};

/**
 * A lesson that has its learner recall it before its key takeaways open: the
 * reflection asks for the recall and the recap waits for it.
 */
export interface RecallGate {
  /** Whether the learner has compared their recall with the takeaways, which opens them. */
  compared: boolean;
  onCompare: () => void;
}

/** What good work looks like for an assignment, listed under its brief. */
function SectionRubric({ criteria }: { criteria: LearningPracticeCriterionDto[] }) {
  return (
    <div className="mt-4 rounded-lg border border-border-subtle bg-surface-sunken/40 px-3.5 py-3">
      <p className="text-xs font-medium text-text-primary">What good work looks like</p>
      <ul className="mt-2 space-y-1.5 text-xs leading-5 text-text-secondary">
        {criteria.map((criterion) => (
          <li key={criterion.id}>
            <span className="font-medium text-text-primary">{criterion.title}:</span> {criterion.description}
          </li>
        ))}
      </ul>
    </div>
  );
}

/** What stands in place of the takeaways until the learner has recalled the lesson. */
function HeldRecap({ onCompare }: { onCompare: () => void }) {
  return (
    <p className="mt-3 text-sm leading-6 text-text-secondary">
      These open once you have explained the lesson from memory above, so you can see what you recalled and what you missed.{' '}
      <button type="button" onClick={onCompare} className="underline underline-offset-2 hover:text-text-primary">Show them now</button>
    </p>
  );
}

export interface LessonSectionProps {
  block: LearningBlockDto;
  /** The section's place in its lesson. */
  index: number;
  lessonId: string;
  lessonTitle: string;
  moduleId: string;
  programId: string;
  /** The course's sources, which the section and its deep dive cite. */
  sources: LearningSourceDto[];
  /** Whether the course is active: only an active course schedules reviews and critiques answers. */
  courseActive: boolean;
  /** The lesson's evidence report: undefined while it loads, null when the lesson has none. */
  evidence: LearningLessonEvidenceDto | null | undefined;
  /** The lesson's citations, numbered as the report numbers its passages. */
  citationSources: SourceWithMetadata[];
  /** Whether the lesson says the section can take a deep dive now. */
  deepenable: boolean;
  /** The deep dive saved for the section, or null when it has none. */
  deepDive: LearningDeepDiveDto | null;
  /** Set when the lesson has the learner recall it before its takeaways open. */
  recall: RecallGate | null;
  /** The guided practice workbench, when it is open beside the lesson. */
  guidedWorkbench: ReactElement | null;
  onPractice: () => void;
  /** Opens the lesson's claim review screen. */
  onReview?: (programId: string, lessonId: string, claimId?: string) => void;
}

/**
 * One section of a prepared lesson: its label, its body by kind (a check, a
 * held recap, or prose), what follows the body, and the one footer that holds
 * its actions. Its deep dive, and its answer where it takes one, are shared
 * through scopes around it. The deep dive scope is always there, so what the
 * lesson says the section can do never changes the tree beneath it.
 */
export function LessonSection({
  block, index, lessonId, lessonTitle, moduleId, programId, sources, courseActive, evidence, citationSources,
  deepenable, deepDive, recall, guidedWorkbench, onPractice, onReview,
}: LessonSectionProps) {
  const showCitations = useCitationDisplayStore((state) => state.visible);
  const tangent = (viewer: ReactNode) => (
    <StudyTangentSelection moduleId={moduleId} lessonId={lessonId} sectionIndex={index} sectionTitle={block.title}>{viewer}</StudyTangentSelection>
  );
  const check = block.check ?? null;
  const recallGate = block.kind === 'reflection' ? recall : null;
  const heldRecap = block.kind === 'recap' && recall !== null && !recall.compared ? recall : null;
  // What a section's answer is shared through, when it takes one: a check, or
  // the recall a reflection asks for. It also decides whether the critique shows.
  const answerScope: ((content: ReactElement) => ReactElement) | null = check
    ? (content) => <CheckAnswerScope programId={programId} lessonId={lessonId} section={index} active={courseActive}>{content}</CheckAnswerScope>
    : recallGate
      ? (content) => <RecallAnswerScope programId={programId} lessonId={lessonId} active={courseActive} compared={recallGate.compared} onCompare={recallGate.onCompare}>{content}</RecallAnswerScope>
      : null;
  const editing = { kind: 'learning.section', key: `${lessonId}/${index}` };
  // An assignment always lists its rubric. Guided practice does too, unless
  // the open workbench beside it already shows what good work looks like.
  const rubric = block.rubric ?? [];
  const listsRubric = rubric.length > 0 && (block.kind === 'independent_practice' || (block.kind === 'guided_practice' && guidedWorkbench === null));

  const body = check ? (
    <>
      <h4>{block.title}</h4>
      <LessonCheck
        programId={programId}
        lessonId={lessonId}
        lessonTitle={lessonTitle}
        section={index}
        sectionTitle={block.title}
        body={block.body}
        parts={check}
        sourceIds={block.sourceIds}
        active={courseActive}
        wrapReveal={tangent}
        questionView={(
          <Editable content={editing} path="/body" source={check.question} sourceStart={0} label={`question of section ${index + 1}: ${block.title}`}>
            {tangent(<MarkdownViewer content={check.question} sourceLines />)}
          </Editable>
        )}
      />
    </>
  ) : heldRecap ? (
    <>
      <h4>{block.title}</h4>
      <HeldRecap onCompare={heldRecap.onCompare} />
    </>
  ) : (
    <Editable content={editing} path="/body" source={block.body} label={`section ${index + 1}: ${block.title}`}>
      <h4>{block.title}</h4>
      <div className="studio-lesson-prose">
        <CitedSection lessonId={lessonId} sectionIndex={index} body={block.body} report={evidence} sources={citationSources} showCitations={showCitations} wrap={tangent} />
      </div>
    </Editable>
  );

  const section = (
    <section id={`lesson-${lessonId}-section-${index}`} className="studio-lesson-section">
      <div className="studio-section-head">
        <div className="studio-section-label">{blockLabels[block.kind]}</div>
        {!heldRecap && (
          <div className="studio-section-tools">
            <ListenButton
              sourceId={`lesson:${lessonId}:${index}`}
              markdown={`# ${block.title}\n\n${check ? check.question : block.body}`}
              subject={`the section “${block.title}”`}
              className={LISTEN_CLASS}
            />
          </div>
        )}
      </div>
      {body}
      {recallGate && <LessonFromMemory />}
      {answerScope && <LessonCritiqueResult />}
      <UnverifiedStatements programId={programId} lessonId={lessonId} statements={unverifiedStatements(evidence, index)} onReview={onReview} />
      {showCitations && evidence === null && <SourceLine ids={block.sourceIds} sources={sources} />}
      {listsRubric && <SectionRubric criteria={rubric} />}
      {block.kind === 'guided_practice' && guidedWorkbench}
      {block.kind === 'independent_practice' && (
        <Button variant="outline" type="button" onClick={onPractice} className="studio-button studio-button-primary mt-5">
          Work on this assignment <ArrowRight size={15} />
        </Button>
      )}
      <LessonDeepDive sectionTitle={block.title} sources={sources} wrap={tangent} />
      <SectionFooter
        trailing={(
          <SectionTangentBar
            moduleId={moduleId}
            lessonId={lessonId}
            sectionIndex={index}
            sectionTitle={block.title}
            sectionText={`${block.title}\n\n${block.body}`}
          />
        )}
      >
        <DeepenActions />
        {answerScope && <LessonCritiqueAction />}
      </SectionFooter>
    </section>
  );

  return (
    <LessonDeepDiveScope programId={programId} lessonId={lessonId} sectionIndex={index} deepenable={deepenable} deepDive={deepDive}>
      {answerScope ? answerScope(section) : section}
    </LessonDeepDiveScope>
  );
}
