import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type { ApiClient } from '@/contexts/ApiContext';
import { LessonCard } from '@/features/learning/lessons/LessonCard';
import { StudyTangentsContext } from '@/features/learning/tangents/StudyTangentSelection';
import { MAX_LEARNER_RESPONSE_CHARS, type CourseIndexStatusDto, type LearningLessonDto, type LearningPlanDto, type LearningProgramDto } from '@/lib/bindings';
import { block, lesson as lessonFixture, ok, program as programFixture } from '@/tests/learningStudioFixtures';
import { apiFailure } from '@/tests/plainErrors';
import { renderWithApi } from '@/tests/renderWithApi';

vi.mock('@/features/reading/components/viewers/MarkdownViewer', () => ({
  MarkdownViewer: ({ content }: { content: string }) => <div>{content}</div>,
}));
vi.mock('@/features/learning/practice/PracticeWorkbenchPanel', () => ({
  PracticeWorkbenchPanel: ({ taskKind }: { taskKind: string }) => <p>The {taskKind} workbench</p>,
}));

const QUESTION = 'Why does dough rise more slowly in a cold kitchen?';
const REVEAL = 'Yeast is less active when it is cold, so it releases gas more slowly.';
const DIVE = { content: 'The crest trails the Moon because ocean basins take hours to respond.', sourceIds: [] };

/** Four sections: an explanation with a saved deep dive, a check, a reflection that asks for recall, and the recap that waits for it. */
const lesson: LearningLessonDto = {
  ...lessonFixture('lesson-1', 'Tides and dough', true),
  blocks: [
    block('explanation', 'Tides', 'Tides rise and fall twice a day because the Moon pulls the oceans.'),
    { ...block('check', 'Proofing', `${QUESTION}\n\n${REVEAL}`), check: { question: QUESTION, reveal: REVEAL } },
    block('reflection', 'From memory', 'Explain how a tide forms in your own words.'),
    block('recap', 'Key takeaways', 'The Moon’s pull moves the oceans twice a day.'),
  ],
  deepenable: [0],
  deepDives: [{ sectionIndex: 0, deepDive: DIVE }],
};
const active = programFixture('active');
const draft = programFixture('draft');

const plan: LearningPlanDto = {
  programId: 'program-1', programRevision: 1, acceptedRevision: null, draftRevision: null, protectedLessonIds: [], previewChanges: [],
  requiredLessonCountBefore: 0, requiredLessonCountAfter: 0, resumeLessonId: null, jobs: [], latestDiagnostic: null,
};
const index: CourseIndexStatusDto = { state: 'ready', mode: 'hybrid' };

const backend: Partial<ApiClient> = {
  getLearningPlan: async () => ok(plan),
  getLearningLessonClaimReview: async () => ok(null),
  getLearningLessonEvidence: async () => ok(null),
  courseIndexStatus: async () => ok(index),
};

const tangents = {
  programId: 'program-1',
  tangents: [],
  activeTangentId: null,
  isCreating: false,
  startTangent: async () => undefined,
  openTangent: () => undefined,
  openTangentsDrawer: () => undefined,
};

function show(card: LearningLessonDto, program: LearningProgramDto, { api = {}, selected = false }: { api?: Partial<ApiClient>; selected?: boolean } = {}) {
  return renderWithApi(
    <MemoryRouter>
      <StudyTangentsContext.Provider value={tangents}>
        <LessonCard lesson={card} moduleId="module-1" program={program} isCurrent selected={selected} pending={false}
          onPrepare={vi.fn()} onComplete={vi.fn()} onSelect={vi.fn()} onPractice={vi.fn()} />
      </StudyTangentsContext.Provider>
    </MemoryRouter>,
    { ...backend, ...api },
  );
}

const sectionAt = (index: number) => document.getElementById(`lesson-lesson-1-section-${index}`) as HTMLElement;
const footerOf = (index: number) => within(sectionAt(index)).getByRole('group', { name: 'Section actions' });

describe('the sections of a prepared lesson', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it('draws one Section actions group per section, with the deep dive open as well as closed, and none for the lesson’s own tangent', async () => {
    const user = userEvent.setup();
    show(lesson, active);
    const toggle = await screen.findByRole('button', { name: 'Deep dive into “Tides”' });
    expect(screen.getAllByRole('group', { name: 'Section actions' })).toHaveLength(lesson.blocks.length);

    await user.click(toggle);

    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getAllByRole('group', { name: 'Section actions' })).toHaveLength(lesson.blocks.length);
    lesson.blocks.forEach((_, index) => expect(within(footerOf(index)).getByRole('button', { name: 'Start tangent' })).toBeVisible());
    const lessonTangent = screen.getByRole('button', { name: 'Start a tangent on this lesson' });
    screen.getAllByRole('group', { name: 'Section actions' }).forEach((group) => expect(group).not.toContainElement(lessonTangent));
  });

  it('puts the deep-dive actions and the AI check of a section in its footer', async () => {
    const user = userEvent.setup();
    show(lesson, active);
    await screen.findByRole('button', { name: 'Deep dive into “Tides”' });
    expect(within(footerOf(0)).getByRole('button', { name: 'Go even deeper' })).toBeVisible();
    expect(within(footerOf(1)).queryByRole('button', { name: /with AI$/ })).toBeNull();

    await user.click(within(sectionAt(1)).getByRole('button', { name: 'I don’t know yet: show me' }));

    expect(within(footerOf(1)).getByRole('button', { name: 'Check my reasoning with AI' })).toBeVisible();
    expect(within(footerOf(0)).queryByRole('button', { name: /with AI$/ })).toBeNull();
  });

  it('bounds both answer fields by the limit the backend enforces', async () => {
    show(lesson, active);

    expect(await screen.findByRole('textbox', { name: 'Your answer' })).toHaveAttribute('maxlength', String(MAX_LEARNER_RESPONSE_CHARS));
    expect(screen.getByRole('textbox', { name: 'Explain it from memory' })).toHaveAttribute('maxlength', String(MAX_LEARNER_RESPONSE_CHARS));
  });

  it('leaves it to the backend to refuse an answer over the limit, and shows why under the answer', async () => {
    const user = userEvent.setup();
    const refusal = 'Shorten your response to 12,000 characters or fewer before checking it.';
    const critique = vi.fn<ApiClient['critiqueLessonResponse']>().mockResolvedValue(apiFailure('INVALID_INPUT', `Invalid input: ${refusal}`, null));
    // A draft from before the field had a limit: the field shows it whole.
    localStorage.setItem('lattice.lesson-draft.lesson-1.from-memory', 'x'.repeat(MAX_LEARNER_RESPONSE_CHARS + 1));
    localStorage.setItem('lattice.lesson-draft.lesson-1.compared', '1');
    show(lesson, active, { api: { critiqueLessonResponse: critique } });

    await user.click(await screen.findByRole('button', { name: 'Check my recall with AI' }));

    await waitFor(() => expect(critique).toHaveBeenCalledTimes(1));
    expect(await within(sectionAt(2)).findByRole('alert')).toHaveTextContent(refusal);
  });

  describe('guided practice', () => {
    const rubric = [{ id: 'criterion-1', dimension: 'application' as const, title: 'Tide table', description: 'Reads high and low water from a table.', maxPoints: 4 }];
    const guided: LearningLessonDto = {
      ...lessonFixture('lesson-1', 'Tides and dough', true),
      blocks: [{ ...block('guided_practice', 'Read it with help', 'Work out high water together.'), rubric }],
    };

    it('opens its workbench beside a selected lesson in an active course, which then lists no rubric of its own', async () => {
      show(guided, active, { selected: true });

      expect(await screen.findByText('The guided workbench')).toBeVisible();
      expect(screen.queryByText('What good work looks like')).toBeNull();
    });

    it.each([
      ['a lesson that is not selected', active, false],
      ['a course that is not active', draft, true],
    ])('lists its rubric instead of opening a workbench for %s', async (_, program, selected) => {
      show(guided, program, { selected });

      expect(await screen.findByText('What good work looks like')).toBeVisible();
      expect(screen.queryByText('The guided workbench')).toBeNull();
    });
  });

  it('draws a prepared lesson from the shared fixture, which lists no deep dives', async () => {
    show(lessonFixture('lesson-1', 'Tides and dough', true), active);

    expect(await screen.findByRole('heading', { name: 'The idea' })).toBeVisible();
    expect(screen.getAllByRole('group', { name: 'Section actions' })).toHaveLength(2);
    expect(screen.queryByRole('button', { name: /deeper/ })).toBeNull();
  });

  it('asks the learner to accept a course that is still a draft before preparing a lesson', async () => {
    const user = userEvent.setup();
    show({ ...lessonFixture('lesson-1', 'Tides and dough'), objective: 'Explain tides.' }, draft);

    await user.click(await screen.findByRole('button', { name: /Tides and dough/ }));

    expect(await screen.findByRole('button', { name: 'Accept the course to begin' })).toBeDisabled();
  });
});
