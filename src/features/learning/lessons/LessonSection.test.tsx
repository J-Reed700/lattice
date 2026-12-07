import type { ReactElement } from 'react';

import { screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { LessonSection, type LessonSectionProps } from '@/features/learning/lessons/LessonSection';
import { StudyTangentsContext } from '@/features/learning/tangents/StudyTangentSelection';
import { MAX_LEARNER_RESPONSE_CHARS, type LearningPracticeCriterionDto } from '@/lib/bindings';
import { block } from '@/tests/learningStudioFixtures';
import { renderWithApi } from '@/tests/renderWithApi';

vi.mock('@/features/reading/components/viewers/MarkdownViewer', () => ({
  MarkdownViewer: ({ content }: { content: string }) => <div>{content}</div>,
}));

const TIDES = block('explanation', 'Tides', 'Tides rise and fall twice a day because the Moon pulls the oceans.');
const DOUGH_QUESTION = 'Why does dough rise more slowly in a cold kitchen?';
const DOUGH_REVEAL = 'Yeast is less active when it is cold, so it releases gas more slowly.';
const DOUGH_CHECK = { ...block('check', 'Proofing', `${DOUGH_QUESTION}\n\n${DOUGH_REVEAL}`), check: { question: DOUGH_QUESTION, reveal: DOUGH_REVEAL } };
const RECALL_PROMPT = block('reflection', 'From memory', 'Explain how a tide forms in your own words.');
const TAKEAWAYS = block('recap', 'Key takeaways', 'The Moon’s pull moves the oceans twice a day.');
const CRITERIA: LearningPracticeCriterionDto[] = [
  { id: 'criterion-1', dimension: 'application', title: 'Tide table', description: 'Reads the day’s high and low water from a table.', maxPoints: 4 },
];
const DIVE = { content: 'The crest trails the Moon because ocean basins take hours to respond.', sourceIds: [] };

const tangents = {
  programId: 'program-1',
  tangents: [],
  activeTangentId: null,
  isCreating: false,
  startTangent: async () => undefined,
  openTangent: () => undefined,
  openTangentsDrawer: () => undefined,
};

/** A prepared lesson's section, in an active course whose lessons can start tangents. Override what a test varies. */
function sectionElement(overrides: Partial<LessonSectionProps> = {}): ReactElement {
  const props: LessonSectionProps = {
    block: TIDES,
    index: 0,
    lessonId: 'lesson-1',
    lessonTitle: 'Ocean tides',
    moduleId: 'module-1',
    programId: 'program-1',
    sources: [],
    courseActive: true,
    evidence: undefined,
    citationSources: [],
    deepenable: false,
    deepDive: null,
    recall: null,
    guidedWorkbench: null,
    onPractice: () => undefined,
    ...overrides,
  };
  return (
    <MemoryRouter>
      <StudyTangentsContext.Provider value={tangents}>
        <LessonSection {...props} />
      </StudyTangentsContext.Provider>
    </MemoryRouter>
  );
}

const footer = () => screen.getByRole('group', { name: 'Section actions' });
const aiCheck = /with AI$/;

describe('LessonSection', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it.each([
    ['explanation', 'The idea'],
    ['worked_example', 'Worked example'],
    ['contrast', 'Don’t confuse it with'],
    ['guided_practice', 'Try it with guidance'],
    ['independent_practice', 'Your assignment'],
    ['reflection', 'From memory'],
    ['recap', 'Key takeaways'],
  ] as const)('draws a %s section under its label, with one footer that holds the tangent action', (kind, label) => {
    renderWithApi(sectionElement({ block: block(kind, 'Spring tides', 'Spring tides are the highest of the month.') }));

    expect(screen.getByText(label)).toBeVisible();
    expect(screen.getByRole('heading', { name: 'Spring tides' })).toBeVisible();
    expect(screen.getByText('Spring tides are the highest of the month.')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Listen to the section “Spring tides”' })).toBeVisible();
    expect(within(footer()).getByRole('button', { name: 'Start tangent' })).toBeVisible();
  });

  describe('a check', () => {
    it('holds its reasoning back, bounds the answer by the backend limit, and offers the AI check in the footer once revealed', async () => {
      const user = userEvent.setup();
      renderWithApi(sectionElement({ block: DOUGH_CHECK }));

      expect(screen.getByText('Your turn')).toBeVisible();
      expect(screen.getByText(DOUGH_QUESTION)).toBeVisible();
      expect(screen.queryByText(DOUGH_REVEAL)).toBeNull();
      const answer = screen.getByRole('textbox', { name: 'Your answer' });
      expect(answer).toHaveAttribute('maxlength', String(MAX_LEARNER_RESPONSE_CHARS));
      expect(within(footer()).queryByRole('button', { name: aiCheck })).toBeNull();

      await user.type(answer, 'The yeast works slowly in the cold.');
      await user.click(screen.getByRole('button', { name: 'Check my thinking' }));

      expect(screen.getByText(DOUGH_REVEAL)).toBeVisible();
      expect(within(footer()).getByRole('button', { name: 'Check my reasoning with AI' })).toBeEnabled();
    });

    it('offers no AI check in a course that is not active', async () => {
      const user = userEvent.setup();
      renderWithApi(sectionElement({ block: DOUGH_CHECK, courseActive: false }));

      await user.click(screen.getByRole('button', { name: 'I don’t know yet: show me' }));

      expect(screen.getByText(DOUGH_REVEAL)).toBeVisible();
      expect(within(footer()).queryByRole('button', { name: aiCheck })).toBeNull();
    });
  });

  describe('a reflection', () => {
    it('asks for the learner’s recall when the lesson does, and offers the AI check in the footer once they have compared', () => {
      const onCompare = vi.fn();
      const view = renderWithApi(sectionElement({ block: RECALL_PROMPT, recall: { compared: false, onCompare } }));

      const field = screen.getByRole('textbox', { name: 'Explain it from memory' });
      expect(field).toHaveAttribute('maxlength', String(MAX_LEARNER_RESPONSE_CHARS));
      expect(within(footer()).queryByRole('button', { name: aiCheck })).toBeNull();

      view.rerender(sectionElement({ block: RECALL_PROMPT, recall: { compared: true, onCompare } }));

      expect(within(footer()).getByRole('button', { name: 'Check my recall with AI' })).toBeDisabled();
    });

    it('lets the learner compare their recall with the takeaways', async () => {
      const user = userEvent.setup();
      const onCompare = vi.fn();
      renderWithApi(sectionElement({ block: RECALL_PROMPT, recall: { compared: false, onCompare } }));

      await user.type(screen.getByRole('textbox', { name: 'Explain it from memory' }), 'The Moon pulls on the water.');
      await user.click(screen.getByRole('button', { name: 'Compare with the key takeaways' }));

      expect(onCompare).toHaveBeenCalledTimes(1);
    });

    it('asks for no recall when the lesson does not', () => {
      renderWithApi(sectionElement({ block: RECALL_PROMPT, recall: null }));

      expect(screen.queryByRole('textbox', { name: 'Explain it from memory' })).toBeNull();
      expect(within(footer()).queryByRole('button', { name: aiCheck })).toBeNull();
    });

    it('offers no AI check in a course that is not active', () => {
      renderWithApi(sectionElement({ block: RECALL_PROMPT, courseActive: false, recall: { compared: true, onCompare: vi.fn() } }));

      expect(within(footer()).queryByRole('button', { name: aiCheck })).toBeNull();
    });
  });

  describe('a recap', () => {
    it('is held, with nothing to listen to, until the learner has recalled the lesson', async () => {
      const user = userEvent.setup();
      const onCompare = vi.fn();
      renderWithApi(sectionElement({ block: TAKEAWAYS, recall: { compared: false, onCompare } }));

      expect(screen.queryByText(TAKEAWAYS.body)).toBeNull();
      expect(screen.queryByRole('button', { name: /^Listen/ })).toBeNull();

      await user.click(screen.getByRole('button', { name: 'Show them now' }));

      expect(onCompare).toHaveBeenCalledTimes(1);
    });

    it('opens once the learner has compared', () => {
      renderWithApi(sectionElement({ block: TAKEAWAYS, recall: { compared: true, onCompare: vi.fn() } }));

      expect(screen.getByText(TAKEAWAYS.body)).toBeVisible();
      expect(screen.getByRole('button', { name: 'Listen to the section “Key takeaways”' })).toBeVisible();
    });
  });

  describe('practice', () => {
    it('lists an assignment’s rubric under its brief, and opens the assignment', async () => {
      const user = userEvent.setup();
      const onPractice = vi.fn();
      renderWithApi(sectionElement({ block: { ...block('independent_practice', 'Read the tide table', 'Plan a harbour visit around the tides.'), rubric: CRITERIA }, onPractice }));

      expect(screen.getByText('What good work looks like')).toBeVisible();
      expect(screen.getByText(/Tide table:/)).toBeVisible();

      await user.click(screen.getByRole('button', { name: /Work on this assignment/ }));

      expect(onPractice).toHaveBeenCalledTimes(1);
    });

    it('lists guided practice’s rubric until the workbench beside it is open, and then shows the workbench instead', () => {
      const guided = { ...block('guided_practice', 'Read it with help', 'Work out high water together.'), rubric: CRITERIA };
      const view = renderWithApi(sectionElement({ block: guided, guidedWorkbench: null }));

      expect(screen.getByText('What good work looks like')).toBeVisible();
      expect(screen.queryByText('A guided workbench')).toBeNull();

      view.rerender(sectionElement({ block: guided, guidedWorkbench: <p>A guided workbench</p> }));

      expect(screen.queryByText('What good work looks like')).toBeNull();
      expect(screen.getByText('A guided workbench')).toBeVisible();
    });
  });

  describe('a deep dive', () => {
    it('puts the actions to go deeper in the one footer, beside the tangent action', () => {
      renderWithApi(sectionElement({ block: TIDES, deepenable: true, deepDive: null }));

      expect(within(footer()).getByRole('button', { name: 'Go deeper' })).toBeVisible();
      expect(within(footer()).getByRole('button', { name: 'Specific focus' })).toBeVisible();
      expect(within(footer()).getByRole('button', { name: 'Start tangent' })).toBeVisible();
    });

    it('keeps one footer whether the saved deep dive is closed or open', async () => {
      const user = userEvent.setup();
      renderWithApi(sectionElement({ block: TIDES, deepenable: true, deepDive: DIVE }));

      expect(within(footer()).getByRole('button', { name: 'Go even deeper' })).toBeVisible();
      const toggle = screen.getByRole('button', { name: 'Deep dive into “Tides”' });
      expect(toggle).toHaveAttribute('aria-expanded', 'false');

      await user.click(toggle);

      expect(toggle).toHaveAttribute('aria-expanded', 'true');
      expect(screen.getByText(DIVE.content)).toBeVisible();
      expect(within(footer()).getByRole('button', { name: 'Go even deeper' })).toBeVisible();
      expect(within(footer()).getByRole('button', { name: 'Start tangent' })).toBeVisible();
    });

    it('shows a saved deep dive but offers no more on a section the lesson no longer lists as deepenable', () => {
      renderWithApi(sectionElement({ block: TIDES, deepenable: false, deepDive: DIVE }));

      expect(screen.getByRole('button', { name: 'Deep dive into “Tides”' })).toBeVisible();
      expect(within(footer()).queryByRole('button', { name: /deeper/ })).toBeNull();
      expect(within(footer()).queryByRole('button', { name: 'Specific focus' })).toBeNull();
    });

    it('offers none on a section the lesson does not list as deepenable', () => {
      renderWithApi(sectionElement({ block: TIDES, deepenable: false, deepDive: null }));

      expect(within(footer()).queryByRole('button', { name: /deeper/ })).toBeNull();
    });

    it('leaves it to the lesson whether a course not yet accepted can go deeper: the section lists itself', () => {
      renderWithApi(sectionElement({ block: TIDES, deepenable: true, deepDive: null, courseActive: false }));

      expect(within(footer()).getByRole('button', { name: 'Go deeper' })).toBeVisible();
    });
  });

  describe('what the lesson says the section can do', () => {
    /** Types in a check, renders it again as the lesson now describes it, and finds the learner's place as they left it. */
    async function keepsTheLearnersPlace(before: Partial<LessonSectionProps>, after: Partial<LessonSectionProps>) {
      const user = userEvent.setup();
      const view = renderWithApi(sectionElement({ block: DOUGH_CHECK, ...before }));
      const answer = screen.getByRole('textbox', { name: 'Your answer' });
      await user.type(answer, 'Cold slows the yeast.');
      expect(answer).toHaveFocus();

      view.rerender(sectionElement({ block: DOUGH_CHECK, ...after }));

      expect(screen.getByRole('textbox', { name: 'Your answer' })).toBe(answer);
      expect(answer).toHaveFocus();
      expect(answer).toHaveValue('Cold slows the yeast.');
    }

    it('keeps what the learner typed and where their focus is when the section becomes one that can take a deep dive', async () => {
      await keepsTheLearnersPlace({ deepenable: false }, { deepenable: true });
    });

    it('keeps what the learner typed and where their focus is when the section can no longer take a deep dive', async () => {
      await keepsTheLearnersPlace({ deepenable: true }, { deepenable: false });
    });

    it('keeps what the learner typed and where their focus is when the section gains a saved deep dive', async () => {
      await keepsTheLearnersPlace({ deepDive: null }, { deepDive: DIVE });
    });

    it('keeps an explanation’s own section in place when accepting the course lets the lesson list it as deepenable', () => {
      const view = renderWithApi(sectionElement({ block: TIDES, courseActive: false, deepenable: false }));
      const drawn = document.getElementById('lesson-lesson-1-section-0');
      expect(drawn).not.toBeNull();

      view.rerender(sectionElement({ block: TIDES, courseActive: true, deepenable: true }));

      expect(document.getElementById('lesson-lesson-1-section-0')).toBe(drawn);
      expect(within(footer()).getByRole('button', { name: 'Go deeper' })).toBeVisible();
    });
  });

  describe('its sources', () => {
    const sources = [{ id: 'source-1', title: 'Harbour almanac', url: null, excerpt: 'High water falls about fifty minutes later each day.', acquiredAt: 1_790_000_000_000 }];
    const cited = { ...TIDES, sourceIds: ['source-1'] };

    it('names the section’s sources when the lesson has no evidence report', () => {
      renderWithApi(sectionElement({ block: cited, sources, evidence: null }));

      expect(screen.getByText('Harbour almanac')).toBeVisible();
    });

    it('waits for the evidence report before naming them', () => {
      renderWithApi(sectionElement({ block: cited, sources, evidence: undefined }));

      expect(screen.queryByText('Harbour almanac')).toBeNull();
    });
  });
});
