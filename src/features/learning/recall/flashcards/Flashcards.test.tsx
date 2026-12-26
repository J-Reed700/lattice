import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { Link, MemoryRouter, Route, Routes, useSearchParams } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';


import { registerLearningAffected } from '@/features/learning/edits/affected';
import { FlashcardDeckView } from '@/features/learning/recall/flashcards/FlashcardDeckView';
import { FlashcardSession } from '@/features/learning/recall/flashcards/FlashcardSession';
import { FlashcardsSection } from '@/features/learning/recall/flashcards/FlashcardsSection';
import { NewFlashcardDeck } from '@/features/learning/recall/flashcards/NewFlashcardDeck';
import * as useFlashcards from '@/features/learning/recall/flashcards/useFlashcards';
import type { StudyCardDto } from '@/lib/bindings';
import { queryClient } from '@/lib/queryClient';
import * as affected from '@/shared/edits/affected';
import { useEditMode } from '@/shared/edits/editMode';
import { useEditorStore } from '@/shared/edits/editorStore';
import { LEARNING_MEMORY_ROOT, LEARNING_PRACTICE_DUE_ROOT, LEARNING_RECALL_ROOT, STUDY_DECK_ROOT } from '@/shared/queryKeys/learningQueryKeys';

const mocks = vi.hoisted(() => ({
  review: vi.fn(),
  generate: vi.fn(),
  documents: vi.fn(),
  decks: vi.fn(),
  deck: vi.fn(),
  createDeck: vi.fn(),
  addCard: vi.fn(),
  deleteCard: vi.fn(),
  setCardFormat: vi.fn(),
  setCardSuspended: vi.fn(),
  resetCardProgress: vi.fn(),
}));
vi.mock('@/lib/api', () => ({
  default: {
    reviewStudyCard: mocks.review,
    generateStudyDeck: mocks.generate,
    listAllDocuments: mocks.documents,
    listStudyDecks: mocks.decks,
    getStudyDeck: mocks.deck,
    createStudyDeck: mocks.createDeck,
    addStudyCard: mocks.addCard,
    deleteStudyCard: mocks.deleteCard,
    setStudyCardFormat: mocks.setCardFormat,
    setStudyCardSuspended: mocks.setCardSuspended,
    resetStudyCardProgress: mocks.resetCardProgress,
  },
}));
vi.mock('@/features/reading/components/FilePreviewModal', () => ({ FilePreviewModal: () => <div>Source viewer</div> }));
const card: StudyCardDto = {
  id: 'card', format: 'multiple_choice', deckId: 'deck', question: 'What absorbs light in photosynthesis?', answer: 'Chlorophyll',
  options: ['Chlorophyll', 'Water', 'Oxygen', 'Glucose', 'Carbon dioxide'], correctIndex: 0,
  explanation: 'Chlorophyll absorbs the light used in photosynthesis.', topic: 'Chlorophyll',
  source: {
    chunkId: 'chunk', documentId: 'document', fileName: 'biology.md', filePath: '/biology.md',
    excerpt: 'Chlorophyll absorbs the light used in photosynthesis.',
    citationId: 1,
    support: { relation: 'cites', anchors: [{ exact: 'Chlorophyll absorbs the light used in photosynthesis.', span: null }] },
  },
  citations: [{
    chunkId: 'chunk', documentId: 'document', fileName: 'biology.md', filePath: '/biology.md',
    excerpt: 'Chlorophyll absorbs the light used in photosynthesis.',
    citationId: 1,
    support: { relation: 'cites', anchors: [{ exact: 'Chlorophyll absorbs the light used in photosynthesis.', span: null }] },
  }],
  dueAt: 0, intervalDays: 0, reviewCount: 0, lapses: 0,
};
// Studio's own switch: a deck or the new-deck form replaces the landing page.
function StudioFlashcards() {
  const [params] = useSearchParams();
  return params.has('deck') || params.get('newDeck') === '1' ? <FlashcardDeckView /> : <FlashcardsSection />;
}
function show(ui: React.ReactNode) {
  return render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { ...queryClient.getDefaultOptions().queries, retry: false }, mutations: { retry: false } } })}>{ui}</QueryClientProvider>);
}
describe('Flashcards', () => {
  beforeEach(() => {
    vi.resetAllMocks();
    useEditMode.getState().set(false);
    useEditorStore.setState({ current: null, next: null });
  });
  it('opens the shared editor for a deck card and renders an Editable button in edit mode', async () => {
    const user = userEvent.setup();
    mocks.deck.mockResolvedValue({ ok: true, data: { id: 'deck', title: 'Biology', focus: '', studyGoal: '', modelName: 'test', createdAt: 0, cards: [card] } });
    useEditMode.getState().set(true);
    show(<MemoryRouter initialEntries={['/studio?deck=deck']}><StudioFlashcards /></MemoryRouter>);
    await user.click(await screen.findByText(/What absorbs light in photosynthesis\?/));
    expect('useUpdateFlashcard' in useFlashcards).toBe(false);
    expect(screen.getByRole('button', { name: `Edit card: ${card.question}` })).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Edit card' }));
    expect(useEditorStore.getState().current?.address).toEqual({
      content: { kind: 'study.card', key: card.id },
      path: null,
      fragment: null,
    });
  });
  it('refreshes study and recall queries through refreshAffected after a review', async () => {
    const user = userEvent.setup();
    registerLearningAffected();
    const client = new QueryClient({ defaultOptions: { queries: { ...queryClient.getDefaultOptions().queries, retry: false }, mutations: { retry: false } } });
    const refreshSpy = vi.spyOn(affected, 'refreshAffected');
    const invalidateSpy = vi.spyOn(client, 'invalidateQueries');
    mocks.review.mockResolvedValue({ ok: true, data: { ...card, reviewCount: 1 } });
    render(<QueryClientProvider client={client}><FlashcardSession cards={[card]} mode="flashcard" title="Biology" onClose={vi.fn()} /></QueryClientProvider>);
    await user.click(screen.getByRole('button', { name: 'Reveal answer: Not sure' }));
    await user.click(screen.getByRole('button', { name: 'Good' }));
    await waitFor(() => expect(refreshSpy).toHaveBeenCalledWith(['study.decks', 'learning.recall'], { feature: 'study', container: '' }, client));
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: STUDY_DECK_ROOT });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: LEARNING_MEMORY_ROOT });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: LEARNING_RECALL_ROOT });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: LEARNING_PRACTICE_DUE_ROOT });
  });
  it('keeps a revealed flashcard in place on save failure and retries the same review', async () => {
    const user = userEvent.setup();
    mocks.review
      .mockResolvedValueOnce({ ok: false, error: 'Disk full' })
      .mockResolvedValueOnce({ ok: false, error: 'Disk full' })
      .mockResolvedValueOnce({ ok: true, data: { ...card, reviewCount: 1 } });
    show(<FlashcardSession cards={[card]} mode="flashcard" title="Biology" onClose={vi.fn()} />);
    expect(screen.queryByText(card.answer, { exact: true })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Reveal answer: Not sure' }));
    expect(screen.getAllByText(card.answer, { exact: true }).length).toBeGreaterThan(0);
    await user.click(screen.getByRole('button', { name: 'Good' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('Disk full');
    expect(screen.queryByText('Review complete')).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Good' }));
    await waitFor(() => expect(mocks.review).toHaveBeenCalledTimes(2));
    expect(mocks.review.mock.calls[1][0].reviewId).toBe(mocks.review.mock.calls[0][0].reviewId);
    await user.click(screen.getByRole('button', { name: 'Hard' }));
    expect(await screen.findByText('Review complete')).toBeVisible();
    expect(mocks.review.mock.calls[2][0].reviewId).not.toBe(mocks.review.mock.calls[0][0].reviewId);
    expect(mocks.review.mock.calls[0][0]).toMatchObject({ cardId: 'card', rating: 'good', selectedOption: null, expectedReviews: 0 });
  });
  it('does not place question-answer recall cards into quiz sessions', () => {
    const recallCard: StudyCardDto = { ...card, format: 'question_answer', options: [] };
    show(<FlashcardSession cards={[recallCard]} mode="quiz" title="Biology" onClose={vi.fn()} />);
    expect(screen.getByRole('heading', { name: 'No quiz cards available' })).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Check answer' })).not.toBeInTheDocument();
  });
  it('ends a session early with a summary of the cards it reached', async () => {
    const user = userEvent.setup();
    const close = vi.fn();
    mocks.review.mockResolvedValue({ ok: true, data: { ...card, reviewCount: 1 } });
    show(<FlashcardSession cards={[card, { ...card, id: 'second', question: 'Second question?' }]} mode="flashcard" title="Biology" onClose={close} />);
    await user.click(screen.getByRole('button', { name: 'Reveal answer: Not sure' }));
    await user.click(screen.getByRole('button', { name: 'Good' }));
    await screen.findByText('Second question?');
    await user.click(screen.getByRole('button', { name: 'End session' }));
    expect(await screen.findByText('1 card · 1 recalled first try')).toBeVisible();
    expect(close).not.toHaveBeenCalled();
  });
  it('records a quiz selection before revealing the answer, relearns a miss and reports missed topics', async () => {
    const user = userEvent.setup();
    mocks.review.mockResolvedValue({ ok: true, data: { ...card, reviewCount: 1, lapses: 1 } });
    show(<FlashcardSession cards={[card]} mode="quiz" title="Biology" onClose={vi.fn()} />);
    expect(screen.getByRole('button', { name: 'Check answer: Not sure' })).toBeDisabled();
    await user.click(screen.getByRole('radio', { name: 'B. Water' }));
    await user.click(screen.getByRole('button', { name: 'Check answer: Not sure' }));
    expect(await screen.findByText('Review this answer')).toBeVisible();
    expect(mocks.review.mock.calls[0][0]).toMatchObject({ selectedOption: 1, expectedReviews: 0 });
    await user.click(screen.getByRole('button', { name: 'Next question' }));
    expect(screen.getByText(/relearning/)).toBeVisible();
    await user.click(screen.getByRole('radio', { name: 'A. Chlorophyll' }));
    await user.click(screen.getByRole('button', { name: 'Check answer: I know this' }));
    expect(await screen.findByText('Correct')).toBeVisible();
    expect(mocks.review.mock.calls[1][0]).toMatchObject({ selectedOption: 0, expectedReviews: 1 });
    expect(mocks.review.mock.calls[1][0].reviewId).not.toBe(mocks.review.mock.calls[0][0].reviewId);
    await user.click(screen.getByRole('button', { name: 'Finish practice' }));
    expect(await screen.findByText('1 question · 0 correct first try')).toBeVisible();
    expect(screen.getByText('Relearned').nextSibling).toHaveTextContent('1');
    expect(screen.getByText('Revisit')).toBeVisible();
  });
  it('shows the typed attempt beside the answer, holds a confident miss for the correction and brings it back', async () => {
    const user = userEvent.setup();
    const recall: StudyCardDto = { ...card, format: 'question_answer', options: [] };
    const other: StudyCardDto = { ...recall, id: 'other', question: 'What gas do plants release?', answer: 'Oxygen', topic: 'Gases' };
    mocks.review.mockImplementation((request: { cardId: string }) => Promise.resolve({ ok: true, data: { ...(request.cardId === 'card' ? recall : other), reviewCount: 1 } }));
    show(<FlashcardSession cards={[recall, other]} mode="flashcard" title="Biology" onClose={vi.fn()} targetAt={Date.now() + 86_400_000} />);
    await user.type(screen.getByLabelText(/Your answer/), 'Water');
    await user.click(screen.getByRole('button', { name: 'Reveal answer: I know this' }));
    expect(screen.getByText('Water')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Again' }));
    expect(await screen.findByRole('note')).toHaveTextContent('You were sure, and it was wrong.');
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    expect(screen.getByRole('heading', { level: 2 })).toHaveTextContent(other.question);
    await user.click(screen.getByRole('button', { name: 'Reveal answer: Not sure' }));
    await user.click(screen.getByRole('button', { name: 'Good' }));
    expect(await screen.findByText(/missed this earlier/)).toBeVisible();
    expect(screen.getByRole('heading', { level: 2 })).toHaveTextContent(recall.question);
    await user.click(screen.getByRole('button', { name: 'Reveal answer: Not sure' }));
    await user.click(screen.getByRole('button', { name: 'Good' }));
    expect(await screen.findByText('Review complete')).toBeVisible();
    expect(screen.getByText('You were sure, and it was wrong')).toBeVisible();
    expect(screen.getByText(/Target in 24 h/)).toBeVisible();
    expect(mocks.review.mock.calls.map(call => [call[0].cardId, call[0].rating, call[0].expectedReviews])).toEqual([['card', 'again', 0], ['other', 'good', 0], ['card', 'good', 1]]);
  });
  it('checks an interview answer point by point and suggests the rating', async () => {
    const user = userEvent.setup();
    const interview: StudyCardDto = { ...card, format: 'question_answer', options: [], topic: 'Behavioral', question: 'Tell me about a conflict.', answer: '- A specific situation\n- What you did\n- The result' };
    mocks.review.mockResolvedValue({ ok: true, data: { ...interview, reviewCount: 1 } });
    show(<FlashcardSession cards={[interview]} mode="flashcard" title="Interview" onClose={vi.fn()} />);
    expect(screen.getByText(/Answer aloud/)).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Reveal answer: Not sure' }));
    await user.click(screen.getByRole('checkbox', { name: 'A specific situation' }));
    await user.click(screen.getByRole('checkbox', { name: 'What you did' }));
    expect(screen.getByText('You covered 2 of 3: that suggests Hard.')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Hard' }));
    expect(await screen.findByText('Review complete')).toBeVisible();
    expect(mocks.review.mock.calls[0][0]).toMatchObject({ rating: 'hard', selectedOption: null });
  });
  it('shows every supporting citation on the answer side', async () => {
    const user = userEvent.setup();
    const citedCard: StudyCardDto = {
      ...card,
      citations: [
        card.source,
        {
          chunkId: 'chunk-2', documentId: 'document-2', fileName: 'botany.md', filePath: '/botany.md',
          excerpt: 'A second passage independently supports the verified claim.',
          citationId: 5,
          support: { relation: 'cites', anchors: [{ exact: 'A second passage independently supports the verified claim.', span: null }] },
        },
      ],
    };
    show(<FlashcardSession cards={[citedCard]} mode="flashcard" title="Biology" onClose={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: 'Reveal answer: Not sure' }));
    await user.click(screen.getByText('Citations · 2 sources'));
    const secondCard = screen.getByRole('group', { name: 'Source 5, cited (not checked) in botany.md' });
    expect(secondCard).toHaveTextContent('A second passage independently supports the verified claim.');
    expect(secondCard.textContent).not.toContain('“');
  });
  it('generates from selected documents with a separate optional learning goal', async () => {
    const user = userEvent.setup();
    mocks.documents.mockResolvedValue({ ok: true, data: ['biology.md', 'history.txt', 'notes.docx', 'manual.pdf'].map((fileName, i) => ({ id: String(i), fileName, filePath: `/${fileName}` })) });
    mocks.generate.mockResolvedValue({ ok: true, data: { id: 'new-deck' } });
    const created = vi.fn();
    show(<NewFlashcardDeck onCreated={created} onCancel={vi.fn()} />);
    const biology = await screen.findByRole('checkbox', { name: 'biology.md' });
    expect(mocks.documents).toHaveBeenCalledWith();
    expect(screen.getByLabelText(/Learning goal/)).toHaveValue('');
    await user.click(biology);
    await user.click(screen.getByRole('checkbox', { name: 'history.txt' }));
    await user.click(screen.getByRole('checkbox', { name: 'notes.docx' }));
    await user.click(screen.getByRole('checkbox', { name: 'manual.pdf' }));
    await user.type(screen.getByLabelText(/Topic or section/), 'photosynthesis');
    await user.type(screen.getByLabelText(/Learning goal/), 'Biology exam');
    await user.click(screen.getByRole('button', { name: 'Generate deck' }));
    await waitFor(() => expect(created).toHaveBeenCalledWith('new-deck'));
    expect(mocks.generate).toHaveBeenCalledWith({ title: 'New study deck', focus: 'photosynthesis', studyGoal: 'Biology exam', count: 6, documentIds: ['0', '1', '2', '3'] });
  });

  it('retains generation progress and failures across navigation and saves a retried deck while away', async () => {
    const user = userEvent.setup();
    mocks.documents.mockResolvedValue({ ok: true, data: [{ id: 'biology', fileName: 'biology.md', filePath: '/biology.md' }] });
    mocks.decks.mockResolvedValue({ ok: true, data: [] });
    let finish!: (result: unknown) => void;
    mocks.generate.mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    show(<MemoryRouter initialEntries={['/studio?newDeck=1']}><Link to="/away">Leave Studio</Link><Routes>
      <Route path="/studio" element={<StudioFlashcards />} />
      <Route path="/away" element={<Link to="/studio">Return to Studio</Link>} />
    </Routes></MemoryRouter>);
    await user.click(await screen.findByRole('checkbox', { name: 'biology.md' }));
    await user.click(screen.getByRole('button', { name: 'Generate deck' }));
    await user.click(screen.getByRole('link', { name: 'Leave Studio' }));
    await user.click(screen.getByRole('link', { name: 'Return to Studio' }));
    expect(await screen.findByRole('status')).toHaveTextContent('Generating 6 questions');
    expect(screen.queryByText('Put what you read into practice.')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'New deck' })).toBeDisabled();
    await user.click(screen.getByRole('link', { name: 'Leave Studio' }));
    await act(async () => { finish({ ok: false, error: 'Network error', details: { details: 'Server timed out' } }); });
    await user.click(screen.getByRole('link', { name: 'Return to Studio' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('Server timed out');
    await user.click(screen.getByRole('button', { name: 'Retry generation' }));
    expect(mocks.generate.mock.calls[1][0]).toEqual(mocks.generate.mock.calls[0][0]);
    await user.click(screen.getByRole('link', { name: 'Leave Studio' }));
    const saved = { id: 'deck', title: 'New study deck', focus: '', studyGoal: '', modelName: 'test', createdAt: 0, cards: [card] };
    mocks.decks.mockResolvedValue({ ok: true, data: [{ ...saved, cardCount: 1, dueCount: 1, quizAttempts: 0, quizCorrect: 0 }] });
    mocks.deck.mockResolvedValue({ ok: true, data: saved });
    await act(async () => { finish({ ok: true, data: saved }); });
    await user.click(screen.getByRole('link', { name: 'Return to Studio' }));
    await user.click(await screen.findByRole('button', { name: /New study deck/ }));
    expect(await screen.findByRole('heading', { name: 'New study deck' })).toBeVisible();
    expect(screen.getByText(card.question)).toBeVisible();
    expect(mocks.generate).toHaveBeenCalledTimes(2);
  });

  it('creates a blank deck without selecting documents', async () => {
    const user = userEvent.setup();
    mocks.documents.mockResolvedValue({ ok: true, data: [] });
    mocks.createDeck.mockResolvedValue({ ok: true, data: { id: 'blank-deck', title: 'My Rust deck', focus: 'Ownership', studyGoal: 'Interview', modelName: 'manual', createdAt: 0, cards: [] } });
    const created = vi.fn();
    show(<NewFlashcardDeck onCreated={created} onCancel={vi.fn()} />);

    await user.click(screen.getByRole('button', { name: 'Blank deck' }));
    const titleInput = screen.getByLabelText(/Deck title/);
    await user.clear(titleInput);
    await user.type(titleInput, 'My Rust deck');
    await user.type(screen.getByLabelText(/Topic or section/), 'Ownership');
    await user.type(screen.getByLabelText(/Learning goal/), 'Interview');
    await user.click(screen.getByRole('button', { name: 'Create deck' }));

    await waitFor(() => expect(created).toHaveBeenCalledWith('blank-deck'));
    expect(mocks.createDeck).toHaveBeenCalledWith({ title: 'My Rust deck', focus: 'Ownership', studyGoal: 'Interview' });
  });

  it('opens the shared editor for deck metadata and supports adding, switching format, pausing, resetting, and deleting cards', async () => {
    const user = userEvent.setup();
    const reviewedCard: StudyCardDto = { ...card, reviewCount: 2, lapses: 1, suspended: false };
    mocks.deck.mockResolvedValue({
      ok: true,
      data: { id: 'deck', title: 'Biology', focus: 'Photosynthesis', studyGoal: 'Exam prep', modelName: 'manual', createdAt: 0, cards: [reviewedCard] },
    });
    mocks.addCard.mockResolvedValue({ ok: true, data: { ...card, id: 'added-card', format: 'question_answer', options: [] } });
    mocks.setCardFormat.mockResolvedValue({ ok: true, data: { ...reviewedCard, format: 'question_answer', options: [] } });
    mocks.setCardSuspended.mockResolvedValue({ ok: true, data: { ...reviewedCard, suspended: true } });
    mocks.resetCardProgress.mockResolvedValue({ ok: true, data: { ...reviewedCard, reviewCount: 0, lapses: 0 } });
    mocks.deleteCard.mockResolvedValue({ ok: true, data: null });

    show(<MemoryRouter initialEntries={['/studio?deck=deck']}><StudioFlashcards /></MemoryRouter>);

    // Edit deck opens shared editor for study.deck
    await user.click(await screen.findByRole('button', { name: 'Edit deck' }));
    expect(useEditorStore.getState().current?.address).toEqual({
      content: { kind: 'study.deck', key: 'deck' },
      path: null,
      fragment: null,
    });
    useEditorStore.setState({ current: null, next: null });

    // Add a new Q&A card directly to the deck
    await user.click(screen.getByRole('button', { name: 'Add card' }));
    await user.type(screen.getByLabelText('Question'), 'Where do light reactions happen?');
    await user.type(screen.getByLabelText('Answer'), 'Thylakoid membranes');
    await user.click(screen.getByRole('button', { name: 'Add card', hidden: false }));
    await waitFor(() => expect(mocks.addCard).toHaveBeenCalledWith({
      deckId: 'deck',
      format: 'question_answer',
      question: 'Where do light reactions happen?',
      answer: 'Thylakoid membranes',
      options: [],
      correctIndex: 0,
      explanation: '',
      topic: 'Photosynthesis',
    }));

    // Expand card and switch format (multiple choice -> Q&A)
    await user.click(screen.getByText(/What absorbs light in photosynthesis\?/));
    await user.click(screen.getByRole('button', { name: 'To Q&A' }));
    await user.click(screen.getByRole('button', { name: 'Switch to Q&A' }));
    await waitFor(() => expect(mocks.setCardFormat).toHaveBeenCalledWith({
      cardId: 'card',
      format: 'question_answer',
      answer: 'Chlorophyll',
      options: [],
      correctIndex: 0,
    }));

    // Pause the card
    await user.click(screen.getByRole('button', { name: 'Pause' }));
    await waitFor(() => expect(mocks.setCardSuspended).toHaveBeenCalledWith({ cardId: 'card', suspended: true }));

    // Reset card progress with confirmation
    await user.click(screen.getByRole('button', { name: 'Reset' }));
    await user.click(screen.getByRole('button', { name: 'Reset progress' }));
    await waitFor(() => expect(mocks.resetCardProgress).toHaveBeenCalledWith('card'));

    // Delete card with confirmation
    await user.click(screen.getByRole('button', { name: 'Delete' }));
    await user.click(screen.getByRole('button', { name: 'Delete card' }));
    await waitFor(() => expect(mocks.deleteCard).toHaveBeenCalledWith('card'));
  });

  it('ignores flashcard session shortcuts when a modal dialog is open or defaultPrevented is true', () => {
    const qaCard: StudyCardDto = {
      ...card,
      id: 'card-qa',
      format: 'question_answer',
      options: [],
    };
    show(<FlashcardSession cards={[qaCard]} mode="flashcard" title="Biology" onClose={vi.fn()} />);

    const dialog = document.createElement('div');
    dialog.setAttribute('role', 'dialog');
    document.body.appendChild(dialog);
    try {
      act(() => {
        window.dispatchEvent(new KeyboardEvent('keydown', { key: '1', bubbles: true, cancelable: true }));
      });
      expect(screen.queryByRole('button', { name: /Again/ })).not.toBeInTheDocument();
    } finally {
      dialog.remove();
    }

    const prevented = new KeyboardEvent('keydown', { key: '1', bubbles: true, cancelable: true });
    prevented.preventDefault();
    act(() => {
      window.dispatchEvent(prevented);
    });
    expect(screen.queryByRole('button', { name: /Again/ })).not.toBeInTheDocument();

    act(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: '1', bubbles: true, cancelable: true }));
    });
    expect(screen.getByRole('button', { name: /Again/ })).toBeInTheDocument();
  });
});
