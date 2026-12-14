import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { RecallEvolutionPanel } from '@/features/learning/recall/RecallEvolutionPanel';
import { useEditMode } from '@/shared/edits/editMode';
import { useEditorStore } from '@/shared/edits/editorStore';

const mocks = vi.hoisted(() => ({
  recall: vi.fn(),
  sources: vi.fn(),
  save: vi.fn(),
  duplicate: vi.fn(),
  review: vi.fn(),
  setSuspended: vi.fn(),
  resetProgress: vi.fn(),
  deleteCard: vi.fn(),
}));
vi.mock('@/lib/api', async (importOriginal) => ({ ...(await importOriginal<typeof import('@/lib/api')>()), default: {
  getLearningRecallWorkspace: mocks.recall,
  getLearningSourceWorkspace: mocks.sources,
  saveLearningRecallCard: mocks.save,
  decideLearningRecallDuplicate: mocks.duplicate,
  reviewLearningRecallCard: mocks.review,
  setStudyCardSuspended: mocks.setSuspended,
  resetStudyCardProgress: mocks.resetProgress,
  deleteStudyCard: mocks.deleteCard,
} }));
const ok = <T,>(data: T) => ({ ok: true as const, data });
const fail = (error: string, code?: string) => ({ ok: false as const, error, ...(code ? { details: { code } } : {}) });
const content = { prompt: 'Which boundary makes retries safe?', answer: 'A stable operation identifier and a payload fingerprint.', explanation: 'The same operation can be replayed without creating a second write.', options: [], correctOptionIndex: null, language: null, clozeDeletions: [] };
const card = (overrides: Record<string, unknown> = {}) => ({ id: 'card-1', format: 'question_answer', content, sourceVersionIds: ['version-1'], contentRevision: 2, scheduler: { stability: null, difficulty: null, lastReviewedAt: null, dueAt: 1, intervalDays: 2, reviewCount: 1 }, versions: [{ revision: 1, format: 'question_answer', content, sourceVersionIds: ['version-1'], changeReason: 'Created', createdAt: 1_790_000_000_000 }, { revision: 2, format: 'question_answer', content: { ...content, prompt: 'Which boundary makes retries safe?' }, sourceVersionIds: ['version-1'], changeReason: 'Tightened prompt', createdAt: 1_790_100_000_000 }], createdAt: 1_790_000_000_000, updatedAt: 1_790_100_000_000, ...overrides });
const workspace = (overrides: Record<string, unknown> = {}) => ({ programId: 'program-1', cards: [card()], duplicates: [], dueCount: 1, schedulerDisclosure: 'Cards are scheduled with FSRS 6.', ...overrides });
const sourceWorkspace = () => ({ programId: 'program-1', sources: [{ id: 'source-1', deletedAt: null, versions: [{ id: 'version-1', versionNumber: 1, title: 'Operations guide' }] }] });
function renderPanel() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: Infinity }, mutations: { retry: false } } });
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  return render(<RecallEvolutionPanel programId="program-1" active />, { wrapper });
}

describe('Learning Studio versioned recall', () => {
  beforeEach(() => {
    vi.resetAllMocks();
    useEditMode.getState().set(false);
    useEditorStore.setState({ current: null, next: null });
    mocks.recall.mockResolvedValue(ok(workspace()));
    mocks.sources.mockResolvedValue(ok(sourceWorkspace()));
    mocks.save.mockResolvedValue(ok(workspace()));
    mocks.duplicate.mockResolvedValue(ok(workspace({ duplicates: [{ id: 'duplicate-1', cardId: 'card-1', possibleDuplicateCardId: 'card-2', reason: 'Prompts overlap.', similarity: 0.91, status: 'confirmed', createdAt: 1, decidedAt: 2 }] })));
    mocks.review.mockResolvedValue(ok(workspace({ cards: [card({ scheduler: { stability: 3.2, difficulty: 5, lastReviewedAt: 1_790_100_000_000, dueAt: Date.now() + 86_400_000, intervalDays: 3, reviewCount: 2 } })], dueCount: 0 })));
  });

  it('creates a source-linked cloze card and retries the identical version operation', async () => {
    const user = userEvent.setup();
    mocks.save.mockResolvedValueOnce(fail('Connection interrupted'));
    renderPanel();
    await user.click(await screen.findByRole('button', { name: 'Create a typed card' }));
    await user.selectOptions(screen.getByLabelText('Card format'), 'cloze');
    for (const [name, text] of [
      ['Card prompt', 'A {{stable operation ID}} prevents duplicates.'],
      ['Card answer', 'stable operation ID'],
      ['Card explanation', 'A replay reuses its original request.'],
      ['Cloze deletions', 'stable operation ID'],
    ] as const) {
      await user.click(screen.getByRole('textbox', { name }));
      await user.paste(text);
    }
    await user.click(screen.getByLabelText(/Operations guide · v1/));
    await user.click(screen.getByRole('button', { name: 'Save card version' }));
    expect((await screen.findAllByRole('alert')).some((alert) => alert.textContent?.includes('Connection interrupted'))).toBe(true);
    const request = mocks.save.mock.calls[0][0];
    expect(request).toMatchObject({ programId: 'program-1', format: 'cloze', sourceVersionIds: ['version-1'], content: { prompt: expect.stringContaining('stable operation ID'), clozeDeletions: ['stable operation ID'] } });
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    await waitFor(() => expect(mocks.save).toHaveBeenCalledTimes(2));
    expect(mocks.save.mock.calls[1][0]).toEqual(request);
  });

  it('offers a reload of the cards, not Try again, when a save is refused as a conflict', async () => {
    const user = userEvent.setup();
    mocks.review.mockResolvedValueOnce(fail('This card changed elsewhere.', 'CONFLICT'));
    renderPanel();
    await user.type(await screen.findByLabelText(/Your answer/), 'An idempotency key');
    await user.click(screen.getByRole('button', { name: 'Check my answer' }));
    await user.click(screen.getByRole('button', { name: 'good' }));
    expect(await screen.findByText('This card changed elsewhere.')).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Try again' })).not.toBeInTheDocument();
    const loads = mocks.recall.mock.calls.length;
    await user.click(screen.getByRole('button', { name: 'Reload cards' }));
    await waitFor(() => expect(mocks.recall.mock.calls.length).toBeGreaterThan(loads));
  });

  it('treats a message that merely says "changed elsewhere" as a plain error with Try again', async () => {
    const user = userEvent.setup();
    mocks.review.mockResolvedValueOnce(fail('This card changed elsewhere.'));
    renderPanel();
    await user.type(await screen.findByLabelText(/Your answer/), 'An idempotency key');
    await user.click(screen.getByRole('button', { name: 'Check my answer' }));
    await user.click(screen.getByRole('button', { name: 'good' }));
    expect(await screen.findByText('This card changed elsewhere.')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Try again' })).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Reload cards' })).not.toBeInTheDocument();
  });

  it('does not cap the prompt, answer or explanation of a card, nor cap multiple-choice options at eight', async () => {
    const user = userEvent.setup();
    renderPanel();
    await user.click(await screen.findByRole('button', { name: 'Create a typed card' }));
    await user.selectOptions(screen.getByLabelText('Card format'), 'question_answer');
    for (const name of ['Card prompt', 'Card answer', 'Card explanation']) {
      expect(screen.getByRole('textbox', { name })).not.toHaveAttribute('maxlength');
    }

    await user.selectOptions(screen.getByLabelText('Card format'), 'multiple_choice');
    await user.type(screen.getByRole('textbox', { name: 'Card prompt' }), 'Which phylum includes mosses?');
    const tenOptions = Array.from({ length: 10 }, (_, i) => `Phylum ${i + 1}`);
    await user.click(screen.getByRole('textbox', { name: 'Card options' }));
    await user.paste(tenOptions.join('\n'));
    await user.selectOptions(screen.getByLabelText('Correct option'), '0');
    const saveButton = screen.getByRole('button', { name: 'Save card version' });
    expect(saveButton).toBeEnabled();
    await user.click(saveButton);
    await waitFor(() =>
      expect(mocks.save).toHaveBeenCalledWith(
        expect.objectContaining({
          format: 'multiple_choice',
          content: expect.objectContaining({ options: tenOptions, correctOptionIndex: 0 }),
        }),
      ),
    );
  });

  it('hides a due answer until reveal and retries the same review ID after failure', async () => {
    const user = userEvent.setup();
    mocks.review.mockResolvedValueOnce(fail('Temporary review error'));
    renderPanel();
    expect((await screen.findAllByText('Which boundary makes retries safe?')).length).toBeGreaterThan(0);
    expect(screen.queryByText(/A stable operation identifier and a payload fingerprint/)).not.toBeInTheDocument();
    await user.type(screen.getByLabelText(/Your answer/), 'An idempotency key');
    await user.click(screen.getByRole('button', { name: 'Check my answer' }));
    expect(screen.getByText('An idempotency key')).toBeVisible();
    expect(screen.getByText(/A stable operation identifier and a payload fingerprint/)).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'good' }));
    expect(await screen.findByText(/Temporary review error/)).toBeVisible();
    const request = mocks.review.mock.calls[0][0];
    expect(request).toMatchObject({ programId: 'program-1', cardId: 'card-1', expectedReviewCount: 1, rating: 'good', reviewId: expect.any(String) });
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    await waitFor(() => expect(mocks.review).toHaveBeenCalledTimes(2));
    expect(mocks.review.mock.calls[1][0]).toEqual(request);
    expect(await screen.findByRole('status')).toHaveTextContent(/Review saved/);
  });

  it('renders migrated multiple-choice cards and records the selected option with the review', async () => {
    const user = userEvent.setup();
    const multipleChoiceContent = {
      ...content,
      answer: 'A stable operation identifier.',
      options: ['A random request identifier.', 'A stable operation identifier.'],
      correctOptionIndex: 1,
    };
    mocks.recall.mockResolvedValue(ok(workspace({ cards: [card({ format: 'multiple_choice', content: multipleChoiceContent, versions: [{ revision: 1, format: 'multiple_choice', content: multipleChoiceContent, sourceVersionIds: ['version-1'], changeReason: 'Migrated from Study', createdAt: 1_790_000_000_000 }] })] })));
    renderPanel();

    expect(await screen.findByRole('button', { name: "I don't know yet: show me" })).toBeVisible();
    await user.click(screen.getByRole('radio', { name: 'A stable operation identifier.' }));
    await user.click(screen.getByRole('button', { name: 'Check my answer' }));
    expect(screen.getByText('Your choice matches the saved answer.')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'good' }));

    await waitFor(() => expect(mocks.review).toHaveBeenCalledOnce());
    expect(mocks.review.mock.calls[0][0]).toMatchObject({ cardId: 'card-1', selectedOption: 1, rating: 'good' });
  });

  it('shows each card on FSRS and retries a duplicate decision with its original request', async () => {
    const user = userEvent.setup();
    mocks.duplicate.mockResolvedValueOnce(fail('Duplicate decision failed'));
    mocks.recall.mockResolvedValue(ok(workspace({ cards: [card({ scheduler: { stability: 2.1, difficulty: 5, lastReviewedAt: 1, dueAt: 2, intervalDays: 2, reviewCount: 1 } })], duplicates: [{ id: 'duplicate-1', cardId: 'card-1', possibleDuplicateCardId: 'card-2', reason: 'Prompts overlap.', similarity: 0.91, status: 'pending', createdAt: 1, decidedAt: null }] })));
    renderPanel();
    await screen.findByText('Where each card stands');
    expect(screen.getByText(/FSRS 6 · stability 2.1 days/)).toBeVisible();
    expect(screen.queryByRole('button', { name: 'FSRS 6 v1' })).not.toBeInTheDocument();
    await user.click(await screen.findByRole('button', { name: 'Mark as duplicate' }));
    expect(await screen.findByText('Duplicate decision failed')).toBeVisible();
    const duplicateRequest = mocks.duplicate.mock.calls[0][0];
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    await waitFor(() => expect(mocks.duplicate).toHaveBeenCalledTimes(2));
    expect(mocks.duplicate.mock.calls[1][0]).toEqual(duplicateRequest);
  });

  it('opens the shared editor from Edit text and exposes Editable cards in edit mode', async () => {
    const user = userEvent.setup();
    useEditMode.getState().set(true);
    renderPanel();
    expect(await screen.findByRole('button', { name: `Edit card: ${content.prompt}` })).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Edit text' }));
    expect(useEditorStore.getState().current?.address).toEqual({
      content: { kind: 'study.card', key: 'card-1' },
      path: null,
      fragment: null,
    });
  });

  it('hides text controls when keeping the format, saves stored content with chosen sources, and shows text controls when changing format', async () => {
    const user = userEvent.setup();
    mocks.sources.mockResolvedValue(ok({
      programId: 'program-1',
      sources: [{
        id: 'source-1',
        deletedAt: null,
        versions: [
          { id: 'version-1', versionNumber: 1, title: 'Operations guide' },
          { id: 'version-2', versionNumber: 2, title: 'Operations guide' },
        ],
      }],
    }));
    renderPanel();
    await user.click(await screen.findByRole('button', { name: 'Change format or sources' }));
    expect(screen.queryByRole('textbox', { name: 'Card prompt' })).not.toBeInTheDocument();
    expect(screen.queryByRole('textbox', { name: 'Card answer' })).not.toBeInTheDocument();
    expect(screen.queryByRole('textbox', { name: 'Card explanation' })).not.toBeInTheDocument();
    await user.click(screen.getByLabelText(/Operations guide · v2/));
    await user.click(screen.getByRole('button', { name: 'Save card version' }));
    await waitFor(() => expect(mocks.save).toHaveBeenCalledWith(expect.objectContaining({
      programId: 'program-1',
      cardId: 'card-1',
      expectedContentRevision: 2,
      format: 'question_answer',
      content,
      sourceVersionIds: ['version-1', 'version-2'],
    })));

    await user.click(screen.getByRole('button', { name: 'Change format or sources' }));
    await user.selectOptions(screen.getByLabelText('Card format'), 'cloze');
    expect(screen.getByRole('textbox', { name: 'Card prompt' })).toBeVisible();
  });

  it('exposes format, pause, reset, and delete controls on non-due cards and excludes paused cards from due review', async () => {
    const user = userEvent.setup();
    const futureDue = Date.now() + 7 * 86_400_000;
    mocks.recall.mockResolvedValue(ok(workspace({
      cards: [
        card({ id: 'future-card', scheduler: { stability: 4, difficulty: 5, lastReviewedAt: 1, dueAt: futureDue, intervalDays: 7, reviewCount: 2 } }),
        card({ id: 'paused-card', suspended: true, content: { ...content, prompt: 'Paused recall prompt?' } }),
      ],
      dueCount: 0,
    })));
    mocks.setSuspended.mockResolvedValue(ok({ id: 'future-card', suspended: true }));
    mocks.resetProgress.mockResolvedValue(ok({ id: 'future-card', reviewCount: 0 }));
    mocks.deleteCard.mockResolvedValue(ok(null));

    renderPanel();

    expect(await screen.findByText('No cards are currently due according to their stored schedules.')).toBeVisible();
    const pausedBadge = screen.getByText('Paused');
    expect(pausedBadge).toBeVisible();
    expect(pausedBadge.closest('p')?.textContent).not.toContain('due');

    await user.click(screen.getAllByRole('button', { name: 'Change format or sources' })[0]);
    expect(screen.getByLabelText('Card format')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Cancel' }));

    await user.click(screen.getByRole('button', { name: 'Pause' }));
    await waitFor(() => expect(mocks.setSuspended).toHaveBeenCalledWith({ cardId: 'future-card', suspended: true }));

    await user.click(screen.getAllByRole('button', { name: 'Reset' })[0]);
    await user.click(screen.getByRole('button', { name: 'Reset progress' }));
    await waitFor(() => expect(mocks.resetProgress).toHaveBeenCalledWith('future-card'));

    await user.click(screen.getAllByRole('button', { name: 'Delete' })[0]);
    await user.click(screen.getByRole('button', { name: 'Delete card' }));
    await waitFor(() => expect(mocks.deleteCard).toHaveBeenCalledWith('future-card'));
  });
});
