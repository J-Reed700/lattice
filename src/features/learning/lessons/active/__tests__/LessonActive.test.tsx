import type { ReactNode } from 'react';

import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type { ApiClient } from '@/contexts/ApiContext';
import { checkCardId } from '@/features/learning/lessons/active/checkReveal';
import { comesBack } from '@/features/learning/lessons/active/CheckScheduling';
import { CheckAnswerScope, RecallAnswerScope } from '@/features/learning/lessons/active/LessonAnswer';
import { LessonCheck } from '@/features/learning/lessons/active/LessonCheck';
import { LessonFromMemory } from '@/features/learning/lessons/active/LessonFromMemory';
import { LessonWarmUp, warmUpQueue } from '@/features/learning/lessons/active/LessonWarmUp';
import type { LearningCheckDto, LearningRecallCardDto } from '@/lib/bindings';
import { expectPlainError, findAlertWith } from '@/tests/plainErrors';
import { renderWithApi } from '@/tests/renderWithApi';

vi.mock('@/features/reading/components/viewers/MarkdownViewer', () => ({ MarkdownViewer: ({ content }: { content: string }) => <div>{content}</div> }));

const mocks = {
  recall: vi.fn<ApiClient['getLearningRecallWorkspace']>(),
  save: vi.fn<ApiClient['saveLearningRecallCard']>(),
  review: vi.fn<ApiClient['reviewLearningRecallCard']>(),
};
const backend = () => ({
  getLearningRecallWorkspace: mocks.recall,
  saveLearningRecallCard: mocks.save,
  reviewLearningRecallCard: mocks.review,
});

const ok = <T,>(data: T) => ({ ok: true as const, data });
const fail = (error: string) => ({ ok: false as const, error });
const DAY = 86_400_000;
const VERSION = '0b5c3a3e-8f0e-4d7a-9c1b-2a6f4e8d1c90';
const parts = { question: 'A sealed jar is carried up a mountain. What does its lid do?', reveal: 'It bulges.\n\nOutside pressure falls; inside pressure stays. Caving in reverses which side lost pressure.' };
const bodyOf = ({ question, reveal }: LearningCheckDto) => `${question}\n\n### Check your thinking\n\n${reveal}`;
const body = bodyOf(parts);
/** The check after its reasoning is rewritten: the same case, another card. */
const rewritten = { question: parts.question, reveal: 'It bulges.\n\nLess air presses on the lid from outside, so the air inside pushes it out.' };

function card(id: string, overrides: Partial<LearningRecallCardDto> = {}): LearningRecallCardDto {
  return {
    id, format: 'question_answer',
    content: { prompt: `Prompt ${id}`, answer: `Answer ${id}`, explanation: '', options: [], correctOptionIndex: null, language: null, clozeDeletions: [] },
    sourceVersionIds: [], contentRevision: 1,
    scheduler: { stability: null, difficulty: null, lastReviewedAt: null, dueAt: Date.now() - DAY, intervalDays: 0, reviewCount: 0 },
    versions: [], createdAt: 0, updatedAt: 0, ...overrides,
  };
}
const workspace = (cards: LearningRecallCardDto[]) => ({ programId: 'program-1', cards, duplicates: [], dueCount: cards.length, schedulerDisclosure: '' });

function check({ active = true, sourceIds = [VERSION, 'not-a-version'], wrapReveal, text = parts }: {
  active?: boolean;
  sourceIds?: string[];
  wrapReveal?: (viewer: ReactNode) => ReactNode;
  /** The check as the lesson now has it. */
  text?: LearningCheckDto;
} = {}) {
  return (
    <CheckAnswerScope programId="program-1" lessonId="lesson-1" section={3} active={active}>
      <LessonCheck
        programId="program-1"
        lessonId="lesson-1"
        lessonTitle="Pressure"
        section={3}
        body={bodyOf(text)}
        parts={text}
        sourceIds={sourceIds}
        active={active}
        questionView={<p>{text.question}</p>}
        wrapReveal={wrapReveal}
      />
    </CheckAnswerScope>
  );
}

/** A rating button, once the card it rates is known: until then it waits. */
async function rating(name: string) {
  const button = await screen.findByRole('button', { name });
  await waitFor(() => expect(button).toBeEnabled());
  return button;
}

describe('a lesson check', () => {
  beforeEach(() => {
    vi.resetAllMocks();
    localStorage.clear();
    mocks.recall.mockResolvedValue(ok(workspace([])));
  });

  it('holds the reasoning back until the learner commits, then schedules the case by how close they came', async () => {
    const user = userEvent.setup();
    const id = await checkCardId('lesson-1', 3, body);
    const created = card(id);
    mocks.save.mockResolvedValue(ok(workspace([created])));
    mocks.review.mockResolvedValue(ok(workspace([card(id, { scheduler: { ...created.scheduler, dueAt: Date.now() + DAY, intervalDays: 1, reviewCount: 1 } })])));
    renderWithApi(check(), backend());
    expect(screen.queryByText(/Outside pressure falls/)).toBeNull();
    const commit = screen.getByRole('button', { name: 'Check my thinking' });
    expect(commit).toBeDisabled();
    await user.type(screen.getByRole('textbox', { name: 'Your answer' }), 'It caves in');
    await user.click(commit);
    expect(screen.getByText(/Outside pressure falls/)).toBeInTheDocument();
    await user.click(await rating('Missed it'));
    await waitFor(() => expect(mocks.review).toHaveBeenCalledTimes(1));
    expect(mocks.save.mock.calls[0][0]).toMatchObject({
      programId: 'program-1', cardId: id, expectedContentRevision: null, format: 'question_answer',
      content: { prompt: parts.question, answer: 'It bulges.', explanation: 'Outside pressure falls; inside pressure stays. Caving in reverses which side lost pressure.' },
      sourceVersionIds: [VERSION], changeReason: 'From the check in “Pressure”',
    });
    expect(mocks.review.mock.calls[0][0]).toMatchObject({ programId: 'program-1', cardId: id, expectedReviewCount: 0, rating: 'again', selectedOption: null });
    expect(await screen.findByRole('status')).toHaveTextContent('this case comes back tomorrow');
    expect(screen.queryByRole('button', { name: 'Missed it' })).toBeNull();
  });

  it('keeps the learner’s answer and the reveal when they come back', async () => {
    const user = userEvent.setup();
    const first = renderWithApi(check(), backend());
    await user.type(screen.getByRole('textbox', { name: 'Your answer' }), 'It bulges');
    await user.click(screen.getByRole('button', { name: 'I don’t know yet: show me' }));
    first.unmount();
    renderWithApi(check(), backend());
    expect(screen.getByRole('textbox', { name: 'Your answer' })).toHaveValue('It bulges');
    expect(screen.getByText(/Outside pressure falls/)).toBeInTheDocument();
  });

  it('retries a failed rating without creating the card twice', async () => {
    const user = userEvent.setup();
    const id = await checkCardId('lesson-1', 3, body);
    mocks.save.mockResolvedValue(ok(workspace([card(id)])));
    mocks.review.mockResolvedValueOnce(fail('Connection interrupted')).mockResolvedValue(ok(workspace([card(id, { scheduler: { ...card(id).scheduler, dueAt: Date.now() + 3 * DAY, reviewCount: 1 } })])));
    renderWithApi(check(), backend());
    await user.click(screen.getByRole('button', { name: 'I don’t know yet: show me' }));
    await user.click(await rating('Got it'));
    expect(await screen.findByRole('alert')).toHaveTextContent('Connection interrupted');
    await user.click(screen.getByRole('button', { name: 'Got it' }));
    await waitFor(() => expect(mocks.review).toHaveBeenCalledTimes(2));
    expect(mocks.save).toHaveBeenCalledTimes(1);
    expect(mocks.review.mock.calls[1][0].reviewId).toBe(mocks.review.mock.calls[0][0].reviewId);
    expect(await screen.findByRole('status')).toHaveTextContent('comes back in 3 days');
  });

  it('says why a rating could not be saved in a plain sentence, with the backend’s text under Details, and offers to try again', async () => {
    const user = userEvent.setup();
    const id = await checkCardId('lesson-1', 3, body);
    mocks.save.mockResolvedValue(ok(workspace([card(id)])));
    mocks.review.mockResolvedValue(fail('socket hang up after 3 tries'));
    renderWithApi(check(), backend());
    await user.click(screen.getByRole('button', { name: 'I don’t know yet: show me' }));
    await user.click(await rating('Got it'));

    const alert = await findAlertWith('Something went wrong.');
    await expectPlainError(alert, { headline: 'Something went wrong.', raw: 'socket hang up after 3 tries' });
    expect(alert.parentElement).toHaveTextContent('Choose again to retry; nothing is saved twice.');
    expect(screen.getByRole('button', { name: 'Got it' })).toBeEnabled();
  });

  it('says in a plain sentence when the check cannot be named as a review card, and rates nothing', async () => {
    const user = userEvent.setup();
    const digest = vi.spyOn(globalThis.crypto.subtle, 'digest').mockRejectedValue(new Error('digest unavailable'));
    try {
      renderWithApi(check(), backend());
      await user.click(screen.getByRole('button', { name: 'I don’t know yet: show me' }));
      const alert = await findAlertWith('Something went wrong.');
      await expectPlainError(alert, { headline: 'Something went wrong.', raw: 'digest unavailable' });
      expect(screen.getByRole('button', { name: 'Got it' })).toBeDisabled();
    } finally {
      digest.mockRestore();
    }
  });

  it('rates nothing until a rewritten check has named its own card, and then saves that card', async () => {
    const user = userEvent.setup();
    const rewrittenId = await checkCardId('lesson-1', 3, bodyOf(rewritten));
    mocks.save.mockResolvedValue(ok(workspace([card(rewrittenId)])));
    mocks.review.mockResolvedValue(ok(workspace([])));
    const view = renderWithApi(check(), backend());
    await user.click(screen.getByRole('button', { name: 'I don’t know yet: show me' }));
    await rating('Got it');

    view.rerender(check({ text: rewritten }));

    expect(screen.getByRole('button', { name: 'Got it' })).toBeDisabled();
    await user.click(await rating('Got it'));
    await waitFor(() => expect(mocks.save).toHaveBeenCalledTimes(1));
    expect(mocks.save.mock.calls[0][0]).toMatchObject({
      cardId: rewrittenId,
      content: { prompt: rewritten.question, answer: 'It bulges.', explanation: 'Less air presses on the lid from outside, so the air inside pushes it out.' },
    });
  });

  it('asks the backend for a rewritten check’s card as a new request, not as a repeat of the one it saved for the old text', async () => {
    const user = userEvent.setup();
    const id = await checkCardId('lesson-1', 3, body);
    const rewrittenId = await checkCardId('lesson-1', 3, bodyOf(rewritten));
    const first = card(id);
    const scheduled = { ...first.scheduler, dueAt: Date.now() + DAY, intervalDays: 1, reviewCount: 1 };
    mocks.save.mockResolvedValueOnce(ok(workspace([first]))).mockResolvedValue(ok(workspace([card(id, { scheduler: scheduled }), card(rewrittenId)])));
    mocks.review.mockResolvedValue(ok(workspace([card(id, { scheduler: scheduled })])));
    const view = renderWithApi(check(), backend());
    await user.click(screen.getByRole('button', { name: 'I don’t know yet: show me' }));
    await user.click(await rating('Got it'));
    expect(await screen.findByRole('status')).toHaveTextContent('comes back tomorrow');

    view.rerender(check({ text: rewritten }));
    await user.click(await rating('Got it'));

    await waitFor(() => expect(mocks.review).toHaveBeenCalledTimes(2));
    const [firstSave, secondSave] = mocks.save.mock.calls.map(([request]) => request);
    expect(firstSave.cardId).toBe(id);
    expect(secondSave.cardId).toBe(rewrittenId);
    expect(secondSave.operationId).not.toBe(firstSave.operationId);
    const [firstReview, secondReview] = mocks.review.mock.calls.map(([request]) => request);
    expect(secondReview.cardId).toBe(rewrittenId);
    expect(secondReview.reviewId).not.toBe(firstReview.reviewId);
  });

  it('only reveals in a course that is not active: nothing is scheduled', async () => {
    const user = userEvent.setup();
    renderWithApi(check({ active: false }), backend());
    await user.click(screen.getByRole('button', { name: 'I don’t know yet: show me' }));
    expect(screen.getByText(/Outside pressure falls/)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Got it' })).toBeNull();
    expect(mocks.recall).not.toHaveBeenCalled();
  });

  it('says when a card comes back in words', () => {
    const now = 1_000 * DAY;
    expect(comesBack(now, now)).toBe('later today');
    expect(comesBack(now + DAY, now)).toBe('tomorrow');
    expect(comesBack(now + 5 * DAY, now)).toBe('in 5 days');
  });

  it('wraps reveal prose when wrapReveal is provided', async () => {
    const user = userEvent.setup();
    renderWithApi(check({ sourceIds: [], wrapReveal: (viewer) => <div data-testid="wrapped-reveal">{viewer}</div> }), backend());
    await user.click(screen.getByRole('button', { name: 'I don’t know yet: show me' }));
    expect(screen.getByTestId('wrapped-reveal')).toHaveTextContent(/Outside pressure falls/);
  });
});

describe('explaining a lesson from memory', () => {
  beforeEach(() => {
    vi.resetAllMocks();
    localStorage.clear();
  });

  it('asks for an explanation before comparing, and allows showing the takeaways anyway', async () => {
    const user = userEvent.setup();
    const onCompare = vi.fn();
    const recall = (compared: boolean) => (
      <RecallAnswerScope programId="program-1" lessonId="lesson-1" active={false} compared={compared} onCompare={onCompare}>
        <LessonFromMemory />
      </RecallAnswerScope>
    );
    const view = renderWithApi(recall(false));
    const compare = screen.getByRole('button', { name: 'Compare with the key takeaways' });
    expect(compare).toBeDisabled();
    await user.type(screen.getByRole('textbox', { name: 'Explain it from memory' }), 'Pressure moves from high to low.');
    await user.click(compare);
    expect(onCompare).toHaveBeenCalledTimes(1);
    view.rerender(recall(true));
    expect(screen.queryByRole('button', { name: 'Show the takeaways now' })).toBeNull();
    expect(screen.getByRole('textbox', { name: 'Explain it from memory' })).toHaveValue('Pressure moves from high to low.');
  });
});

describe('the warm-up before a lesson', () => {
  beforeEach(() => {
    vi.resetAllMocks();
  });

  it('queues at most three due cards, longest overdue first', () => {
    const now = 100 * DAY;
    const at = (id: string, dueAt: number) => card(id, { scheduler: { ...card(id).scheduler, dueAt } });
    expect(warmUpQueue([at('later', now + DAY), at('b', now - DAY), at('a', now - 3 * DAY), at('c', now), at('d', now - 2 * DAY)], now)).toEqual(['a', 'd', 'b']);
  });

  it('reviews each due card from memory and then gets out of the way', async () => {
    const user = userEvent.setup();
    const due = card('due-1');
    mocks.recall.mockResolvedValue(ok(workspace([due])));
    mocks.review.mockResolvedValue(ok(workspace([card('due-1', { scheduler: { ...due.scheduler, dueAt: Date.now() + 2 * DAY, reviewCount: 1 } })])));
    renderWithApi(<LessonWarmUp programId="program-1" />, backend());
    expect(await screen.findByRole('heading', { name: 'Warm up from memory' })).toBeInTheDocument();
    expect(screen.queryByText('Answer due-1')).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Reveal the answer' }));
    expect(screen.getByText('Answer due-1')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Good' }));
    await waitFor(() => expect(mocks.review).toHaveBeenCalledTimes(1));
    expect(mocks.review.mock.calls[0][0]).toMatchObject({ programId: 'program-1', cardId: 'due-1', expectedReviewCount: 0, rating: 'good', selectedOption: null });
    expect(await screen.findByRole('status')).toHaveTextContent('Warmed up. Nothing else is due.');
  });

  it('shows nothing when no card is due', async () => {
    mocks.recall.mockResolvedValue(ok(workspace([card('later', { scheduler: { ...card('later').scheduler, dueAt: Date.now() + DAY } })])));
    const view = renderWithApi(<LessonWarmUp programId="program-1" />, backend());
    await waitFor(() => expect(mocks.recall).toHaveBeenCalled());
    expect(view.container).toBeEmptyDOMElement();
  });
});
