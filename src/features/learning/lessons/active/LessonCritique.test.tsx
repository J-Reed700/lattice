import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type { ApiClient } from '@/contexts/ApiContext';
import { CheckAnswerScope, RecallAnswerScope, useLessonAnswerCritique } from '@/features/learning/lessons/active/LessonAnswer';
import { LessonCheck } from '@/features/learning/lessons/active/LessonCheck';
import { LessonCritiqueAction, LessonCritiqueResult } from '@/features/learning/lessons/active/LessonCritique';
import { LessonFromMemory } from '@/features/learning/lessons/active/LessonFromMemory';
import { SectionFooter } from '@/features/learning/lessons/SectionFooter';
import type { LessonResponseCritiqueDto } from '@/lib/bindings';
import { apiFailure } from '@/tests/plainErrors';
import { renderWithApi } from '@/tests/renderWithApi';

vi.mock('@/features/reading/components/viewers/MarkdownViewer', () => ({
  MarkdownViewer: ({ content }: { content: string }) => <span>{content}</span>,
}));

type Critique = ApiClient['critiqueLessonResponse'];
const solid: LessonResponseCritiqueDto = { verdict: 'solid', summary: 'You named the cause.', strengths: [], gaps: [], followUpQuestion: null };
const MEMORY = { programId: 'program-1', lessonId: 'lesson-1' };

/** The learner's recall of a lesson, with its critique where the lesson shows one. */
function recall({ active = true, compared = true } = {}) {
  return (
    <RecallAnswerScope {...MEMORY} active={active} compared={compared} onCompare={vi.fn()}>
      <LessonFromMemory />
      <LessonCritiqueResult />
      <SectionFooter><LessonCritiqueAction /></SectionFooter>
    </RecallAnswerScope>
  );
}

const field = () => screen.getByRole('textbox', { name: 'Explain it from memory' });
const footer = () => screen.getByRole('group', { name: 'Section actions' });

describe('the critique of a learner’s answer', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it('waits for something to check', async () => {
    const user = userEvent.setup();
    renderWithApi(recall());

    const button = within(footer()).getByRole('button', { name: 'Check my recall with AI' });
    expect(button).toBeDisabled();

    await user.type(field(), '   ');
    expect(button).toBeDisabled();

    await user.type(field(), 'The Moon pulls the oceans.');
    expect(button).toBeEnabled();
  });

  it('sends what the learner wrote, as their recall of the lesson', async () => {
    const user = userEvent.setup();
    const critique = vi.fn<Critique>().mockResolvedValue({ ok: true, data: solid });
    renderWithApi(recall(), { critiqueLessonResponse: critique });

    await user.type(field(), 'The Moon pulls the oceans.');
    await user.click(within(footer()).getByRole('button', { name: 'Check my recall with AI' }));

    await waitFor(() => expect(critique).toHaveBeenCalledWith({
      programId: 'program-1',
      lessonId: 'lesson-1',
      response: { kind: 'from_memory', learnerResponse: 'The Moon pulls the oceans.' },
    }));
  });

  it('shows the critique under the answer and offers to check again', async () => {
    const user = userEvent.setup();
    renderWithApi(recall(), { critiqueLessonResponse: vi.fn<Critique>().mockResolvedValue({ ok: true, data: { ...solid, strengths: ['Named the Moon'], gaps: ['Say why twice a day'], followUpQuestion: 'What happens at the new Moon?' } }) });

    await user.type(field(), 'The Moon pulls the oceans.');
    await user.click(within(footer()).getByRole('button', { name: 'Check my recall with AI' }));

    expect(await screen.findByText('Solid reasoning')).toBeVisible();
    expect(screen.getByText('You named the cause.')).toBeVisible();
    expect(screen.getByText('Named the Moon')).toBeVisible();
    expect(screen.getByText('Say why twice a day')).toBeVisible();
    expect(screen.getByText('What happens at the new Moon?')).toBeVisible();
    expect(within(footer()).getByRole('button', { name: 'Re-check my recall with AI' })).toBeEnabled();
  });

  it('shows nothing of a critique once the learner edits the text it judged, and again when the text matches', async () => {
    const user = userEvent.setup();
    renderWithApi(recall(), { critiqueLessonResponse: vi.fn<Critique>().mockResolvedValue({ ok: true, data: solid }) });
    await user.type(field(), 'The Moon pulls');
    await user.click(within(footer()).getByRole('button', { name: 'Check my recall with AI' }));
    expect(await screen.findByText('You named the cause.')).toBeVisible();

    await user.type(field(), ' the oceans.');

    expect(screen.queryByText('You named the cause.')).toBeNull();
    expect(within(footer()).getByRole('button', { name: 'Check my recall with AI' })).toBeEnabled();

    await user.type(field(), '{Backspace>12/}');

    expect(field()).toHaveValue('The Moon pulls');
    expect(screen.getByText('You named the cause.')).toBeVisible();
  });

  it('shows the backend’s refusal in the critique area instead of judging it on the client', async () => {
    const user = userEvent.setup();
    const refusal = 'Shorten your response to 12,000 characters or fewer before checking it.';
    const critique = vi.fn<Critique>().mockResolvedValue(apiFailure('INVALID_INPUT', `Invalid input: ${refusal}`, null));
    renderWithApi(recall(), { critiqueLessonResponse: critique });

    await user.type(field(), 'The Moon pulls the oceans.');
    await user.click(within(footer()).getByRole('button', { name: 'Check my recall with AI' }));

    expect(await screen.findByRole('alert')).toHaveTextContent(refusal);
    expect(critique).toHaveBeenCalledTimes(1);
    expect(within(footer()).getByRole('button', { name: 'Check my recall with AI' })).toBeEnabled();
  });

  it('disables the button while a critique is under way', async () => {
    const user = userEvent.setup();
    let finish!: (result: Awaited<ReturnType<Critique>>) => void;
    const critique = vi.fn<Critique>().mockReturnValue(new Promise((resolve) => { finish = resolve; }));
    renderWithApi(recall(), { critiqueLessonResponse: critique });

    await user.type(field(), 'The Moon pulls the oceans.');
    await user.click(within(footer()).getByRole('button', { name: 'Check my recall with AI' }));

    expect(await within(footer()).findByRole('button', { name: 'Checking recall…' })).toBeDisabled();
    expect(await screen.findByText('Checking your recall against the lesson…')).toBeVisible();
    expect(screen.queryByText(/reasoning/)).toBeNull();

    finish({ ok: true, data: solid });
    expect(await screen.findByText('You named the cause.')).toBeVisible();
  });

  it('lets the learner check what they have changed while an earlier check is still running', async () => {
    const user = userEvent.setup();
    const critique = vi.fn<Critique>()
      .mockReturnValueOnce(new Promise(() => undefined))
      .mockResolvedValue({ ok: true, data: solid });
    renderWithApi(recall(), { critiqueLessonResponse: critique });
    await user.type(field(), 'The Moon pulls');
    await user.click(within(footer()).getByRole('button', { name: 'Check my recall with AI' }));
    expect(await within(footer()).findByRole('button', { name: 'Checking recall…' })).toBeDisabled();

    await user.type(field(), ' the oceans.');

    expect(screen.queryByText('Checking your recall against the lesson…')).toBeNull();
    const button = within(footer()).getByRole('button', { name: 'Check my recall with AI' });
    expect(button).toBeEnabled();
    await user.click(button);

    expect(await screen.findByText('You named the cause.')).toBeVisible();
    expect(critique).toHaveBeenCalledTimes(2);
    expect(critique).toHaveBeenLastCalledWith({
      programId: 'program-1',
      lessonId: 'lesson-1',
      response: { kind: 'from_memory', learnerResponse: 'The Moon pulls the oceans.' },
    });
  });

  it('keeps one live region mounted from the start, so what arrives is announced', async () => {
    const user = userEvent.setup();
    const { container } = renderWithApi(recall(), { critiqueLessonResponse: vi.fn<Critique>().mockResolvedValue({ ok: true, data: solid }) });
    const region = container.querySelector('[aria-live="polite"]');
    expect(region).toBeEmptyDOMElement();

    await user.type(field(), 'The Moon pulls the oceans.');
    await user.click(within(footer()).getByRole('button', { name: 'Check my recall with AI' }));

    expect(await screen.findByText('You named the cause.')).toBeVisible();
    expect(container.querySelector('[aria-live="polite"]')).toBe(region);
    expect(region).toHaveTextContent('You named the cause.');
  });

  it.each([
    ['before the learner has compared', { compared: false }],
    ['in a course that is not active', { active: false }],
  ])('offers no critique %s', (_, situation) => {
    const { container } = renderWithApi(recall(situation));

    expect(within(footer()).queryByRole('button', { name: /with AI$/ })).toBeNull();
    expect(container.querySelector('[aria-live]')).toBeNull();
  });

  it('does not re-render critique consumers on subsequent keystrokes when critique state is unchanged', async () => {
    const user = userEvent.setup();
    const renders = vi.fn();
    function CritiqueObserver() {
      const critique = useLessonAnswerCritique();
      renders(critique?.canRequest ?? null);
      return null;
    }

    renderWithApi(
      <RecallAnswerScope {...MEMORY} active compared onCompare={vi.fn()}>
        <LessonFromMemory />
        <CritiqueObserver />
        <LessonCritiqueResult />
        <SectionFooter><LessonCritiqueAction /></SectionFooter>
      </RecallAnswerScope>,
    );

    await user.type(field(), 'A');
    const afterFirstChar = renders.mock.calls.length;

    await user.type(field(), ' longer explanation');
    expect(renders).toHaveBeenCalledTimes(afterFirstChar);
  });

  describe('of a check', () => {
    const question = 'Why does dough rise more slowly in a cold kitchen?';
    const reveal = 'Yeast is less active when it is cold, so it releases gas more slowly.';
    const proofing = (
      <CheckAnswerScope programId="program-1" lessonId="lesson-1" section={3} active>
        <LessonCheck
          programId="program-1"
          lessonId="lesson-1"
          lessonTitle="Baking bread"
          section={3}
          body={`${question}\n\n${reveal}`}
          parts={{ question, reveal }}
          sourceIds={[]}
          active
          questionView={<p>{question}</p>}
        />
        <LessonCritiqueResult />
        <SectionFooter><LessonCritiqueAction /></SectionFooter>
      </CheckAnswerScope>
    );

    it('sends the answer with the check’s place in the lesson, once the reasoning is revealed', async () => {
      const user = userEvent.setup();
      const critique = vi.fn<Critique>().mockResolvedValue({ ok: true, data: solid });
      renderWithApi(proofing, { critiqueLessonResponse: critique });
      expect(within(footer()).queryByRole('button', { name: /with AI$/ })).toBeNull();

      await user.type(screen.getByRole('textbox', { name: 'Your answer' }), 'Cold slows the yeast.');
      await user.click(screen.getByRole('button', { name: 'Check my thinking' }));
      await user.click(within(footer()).getByRole('button', { name: 'Check my reasoning with AI' }));

      await waitFor(() => expect(critique).toHaveBeenCalledWith({
        programId: 'program-1',
        lessonId: 'lesson-1',
        response: { kind: 'check', sectionIndex: 3, learnerResponse: 'Cold slows the yeast.' },
      }));
      expect(await screen.findByText('You named the cause.')).toBeVisible();
      expect(within(footer()).getByRole('button', { name: 'Re-check my reasoning with AI' })).toBeEnabled();
    });

    it('words its pending line for the reasoning it is checking', async () => {
      const user = userEvent.setup();
      const critique = vi.fn<Critique>().mockReturnValue(new Promise(() => undefined));
      renderWithApi(proofing, { critiqueLessonResponse: critique });

      await user.type(screen.getByRole('textbox', { name: 'Your answer' }), 'Cold slows the yeast.');
      await user.click(screen.getByRole('button', { name: 'Check my thinking' }));
      await user.click(within(footer()).getByRole('button', { name: 'Check my reasoning with AI' }));

      expect(await screen.findByText('Checking your reasoning against the lesson…')).toBeVisible();
      expect(screen.queryByText(/your recall/)).toBeNull();
    });

    it('announces its critique in a region of its own, outside the reveal’s', async () => {
      const user = userEvent.setup();
      renderWithApi(proofing, { critiqueLessonResponse: vi.fn<Critique>().mockResolvedValue({ ok: true, data: solid }) });

      await user.type(screen.getByRole('textbox', { name: 'Your answer' }), 'Cold slows the yeast.');
      await user.click(screen.getByRole('button', { name: 'Check my thinking' }));
      await user.click(within(footer()).getByRole('button', { name: 'Check my reasoning with AI' }));

      const region = (await screen.findByText('You named the cause.')).closest('[aria-live]');
      expect(region?.parentElement?.closest('[aria-live]')).toBeNull();
      expect(region).not.toContainElement(screen.getByText(reveal));
    });
  });
});
