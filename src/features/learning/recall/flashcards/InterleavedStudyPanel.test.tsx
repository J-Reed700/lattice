import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { InterleavedStudyPanel } from '@/features/learning/recall/flashcards/InterleavedStudyPanel';
import type { StudyCardDto, StudyDeckDto, StudyDeckSummaryDto } from '@/lib/bindings';

const mocks = vi.hoisted(() => ({ getStudyDeck: vi.fn() }));
vi.mock('@/lib/api', () => ({ default: { getStudyDeck: mocks.getStudyDeck } }));

const summary = (id: string, title: string): StudyDeckSummaryDto => ({
  id, title, focus: '', cardCount: 1, dueCount: 1, quizAttempts: 0, quizCorrect: 0, createdAt: 100,
});

const card = (id: string, deckId: string, topic: string): StudyCardDto => ({
  id,
  format: 'question_answer',
  deckId,
  topic,
  question: `What do you know about ${topic}?`,
  answer: 'Your answer.',
  options: [],
  correctIndex: 0,
  explanation: '',
  source: { chunkId: id, documentId: id, fileName: 'notes.md', filePath: '/notes.md', excerpt: topic, citationId: 1, support: { relation: 'quotes', anchors: [] } },
  dueAt: 0,
  intervalDays: 1,
  reviewCount: 1,
  lapses: 0,
});

const fullDeck = (deck: StudyDeckSummaryDto, topic: string): StudyDeckDto => ({
  id: deck.id, title: deck.title, focus: '', modelName: 'test', createdAt: 100, cards: [card(`${deck.id}-card`, deck.id, topic)],
});

const tides = summary('deck-tides', 'Tides');
const glazes = summary('deck-glazes', 'Glazes');
const wounds = summary('deck-wounds', 'Wound care');
const decksById: Record<string, StudyDeckDto> = {
  [tides.id]: fullDeck(tides, 'Spring tides'),
  [glazes.id]: fullDeck(glazes, 'Celadon glaze'),
  [wounds.id]: fullDeck(wounds, 'Dressing a wound'),
};

function renderPanel(decks: StudyDeckSummaryDto[]) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  return render(<InterleavedStudyPanel decks={decks} />, { wrapper });
}

describe('InterleavedStudyPanel', () => {
  beforeEach(() => {
    vi.resetAllMocks();
    mocks.getStudyDeck.mockImplementation(async (id: string) => (
      decksById[id] ? { ok: true, data: decksById[id] } : { ok: false, error: 'Deck not found' }
    ));
  });

  it('stops counting a deck that has been deleted since it was chosen', async () => {
    const user = userEvent.setup();
    const view = renderPanel([tides, glazes]);
    await user.click(screen.getByRole('button', { name: /Open interleaved mixer/i }));
    expect(await screen.findByText(/2 cards across 2 topics ready to interleave/)).toBeVisible();

    view.rerender(<InterleavedStudyPanel decks={[tides, wounds]} />);

    expect(screen.getByText('Select 2 or more decks to enable interleaved practice.')).toBeVisible();
    expect(screen.getByRole('button', { name: /Start Interleaved Session/i })).toBeDisabled();
  });

  it('says when a selected deck could not be loaded, and still offers the ones that did', async () => {
    mocks.getStudyDeck.mockImplementation(async (id: string) => (
      id === glazes.id ? { ok: false, error: 'Deck not found' } : { ok: true, data: decksById[id] }
    ));
    const user = userEvent.setup();
    renderPanel([tides, glazes, wounds]);
    await user.click(screen.getByRole('button', { name: /Open interleaved mixer/i }));

    expect(await screen.findByRole('alert')).toHaveTextContent('A selected deck could not be loaded: Deck not found');
    expect(await screen.findByText(/2 cards across 2 topics ready to interleave/)).toBeVisible();
  });
});
