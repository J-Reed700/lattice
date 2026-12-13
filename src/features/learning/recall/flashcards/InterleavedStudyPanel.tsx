import { useMemo, useState } from 'react';

import { useQueries, type UseQueryResult } from '@tanstack/react-query';
import {
  Layers,
  Play,
  Shuffle,
  Sparkles,
} from 'lucide-react';

import { Button } from '@/components/ui/button';
import { useApi } from '@/contexts/ApiContext';
import { studyDeckKey } from '@/features/learning/api/learningQueryKeys';
import {
  FlashcardSession,
  type FlashcardMode,
} from '@/features/learning/recall/flashcards/FlashcardSession';
import type { StudyCardDto, StudyDeckDto, StudyDeckSummaryDto } from '@/lib/bindings';
import { cn } from '@/lib/utils';

export interface InterleavedStudyPanelProps {
  decks: StudyDeckSummaryDto[];
}

function supportsQuiz(card: StudyCardDto) {
  return (card.format ?? 'multiple_choice') === 'multiple_choice' && card.options.length > 0;
}

/** What the selected decks have loaded so far, in a shape that stays the same until a deck's data changes. */
function loadedDecks(results: UseQueryResult<StudyDeckDto>[]) {
  return {
    decks: results.flatMap((result) => (result.data ? [result.data] : [])),
    loading: results.some((result) => result.isPending),
    errors: results.flatMap((result) => (result.error ? [result.error] : [])),
  };
}

export function InterleavedStudyPanel({ decks }: InterleavedStudyPanelProps) {
  const api = useApi();
  const [chosenDeckIds, setChosenDeckIds] = useState<string[]>(() =>
    decks.slice(0, 3).map((d) => d.id),
  );
  // A deck deleted since it was chosen is no longer selected.
  const existingDeckIds = useMemo(() => new Set(decks.map((deck) => deck.id)), [decks]);
  const selectedDeckIds = useMemo(
    () => chosenDeckIds.filter((id) => existingDeckIds.has(id)),
    [chosenDeckIds, existingDeckIds],
  );
  const [sessionMode, setSessionMode] = useState<FlashcardMode>('flashcard');
  const [onlyDueOrWeak, setOnlyDueOrWeak] = useState(false);
  // The cards are fixed when the session starts. Each review refetches the
  // decks, and with "due & weak only" a live list empties as the last cards
  // are reviewed, which would close the session before its summary.
  const [sessionCards, setSessionCards] = useState<StudyCardDto[] | null>(null);
  const inSession = sessionCards !== null;
  const [isExpanded, setIsExpanded] = useState(false);

  // Fetch full card data for each selected deck
  const { decks: loadedSelection, loading: isLoadingDecks, errors: loadErrors } = useQueries({
    queries: selectedDeckIds.map((id) => ({
      queryKey: studyDeckKey(id),
      queryFn: async () => {
        const res = await api.getStudyDeck(id);
        if (!res.ok) throw new Error(res.error);
        return res.data;
      },
      enabled: isExpanded || inSession,
    })),
    combine: loadedDecks,
  });

  // Collect candidate cards from loaded decks
  const candidateCards = useMemo(() => {
    const allCards = loadedSelection.flatMap((d) => d.cards);

    return allCards.filter((card) => {
      if (sessionMode === 'quiz' && !supportsQuiz(card)) {
        return false;
      }
      if (onlyDueOrWeak) {
        return card.dueAt <= Date.now() || card.lapses > 0;
      }
      return true;
    });
  }, [loadedSelection, sessionMode, onlyDueOrWeak]);

  // Round-robin interleaving by topic
  const interleavedCards = useMemo(() => {
    if (candidateCards.length === 0) return [];

    const topicGroups = new Map<string, StudyCardDto[]>();
    for (const card of candidateCards) {
      const topicKey = card.topic?.trim() || card.deckId;
      const group = topicGroups.get(topicKey) ?? [];
      group.push(card);
      topicGroups.set(topicKey, group);
    }

    const groupArrays = Array.from(topicGroups.values()).map((cards) => [...cards]);
    const result: StudyCardDto[] = [];
    let remaining = candidateCards.length;

    while (remaining > 0) {
      for (const group of groupArrays) {
        if (group.length > 0) {
          result.push(group.shift()!);
          remaining--;
        }
      }
    }

    return result;
  }, [candidateCards]);

  const shownCards = sessionCards ?? interleavedCards;
  const distinctTopicsCount = useMemo(() => {
    const topics = new Set(shownCards.map((c) => c.topic?.trim() || c.deckId));
    return topics.size;
  }, [shownCards]);

  const distinctDecksCount = useMemo(() => {
    const deckIds = new Set(shownCards.map((c) => c.deckId));
    return deckIds.size;
  }, [shownCards]);

  const toggleDeck = (id: string) => {
    setChosenDeckIds(
      selectedDeckIds.includes(id) ? selectedDeckIds.filter((dId) => dId !== id) : [...selectedDeckIds, id],
    );
  };

  const selectAll = () => {
    setChosenDeckIds(decks.map((d) => d.id));
  };

  const clearSelection = () => {
    setChosenDeckIds([]);
  };

  if (sessionCards && sessionCards.length > 0) {
    return (
      <div className="rounded-xl border border-border-subtle bg-surface p-6 shadow-sm">
        <div className="mb-6 flex flex-wrap items-center justify-between gap-3 border-b border-border-subtle pb-4">
          <div className="inline-flex items-center gap-2 rounded-full bg-accent-muted px-3 py-1 text-xs font-semibold text-accent">
            <Shuffle size={13} />
            <span>
              Interleaved Topic Mix: {distinctTopicsCount} distinct {distinctTopicsCount === 1 ? 'topic' : 'topics'} · {distinctDecksCount} {distinctDecksCount === 1 ? 'deck' : 'decks'} mixed
            </span>
          </div>

          <button
            type="button"
            onClick={() => setSessionCards(null)}
            className="inline-flex h-8 items-center rounded-lg border border-border-default bg-surface px-3 text-xs font-medium text-text-secondary shadow-control transition-colors hover:border-border-strong hover:bg-surface-raised hover:text-text-primary"
          >
            Exit session
          </button>
        </div>

        <FlashcardSession
          cards={sessionCards}
          mode={sessionMode}
          title={`Interleaved Mix (${distinctTopicsCount} topics)`}
          onClose={() => setSessionCards(null)}
        />
      </div>
    );
  }

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-border-subtle bg-surface px-4 py-3 shadow-sm">
        <div className="flex items-center gap-3">
          <span className="grid h-8 w-8 shrink-0 place-items-center rounded-lg bg-accent-muted text-accent">
            <Shuffle size={15} />
          </span>
          <div>
            <h3 className="font-sans text-sm font-semibold tracking-tight text-text-primary">
              Interleaved Topic Practice
            </h3>
            <p className="text-xs text-text-muted">
              Mix cards across {decks.length} decks to practice differentiating concepts
            </p>
          </div>
        </div>

        <Button
          type="button"
          variant="outline"
          size="sm"
          aria-expanded={isExpanded}
          onClick={() => setIsExpanded((prev) => !prev)}
          className="inline-flex items-center gap-1.5 text-xs"
        >
          <Shuffle size={12} />
          <span>{isExpanded ? 'Configure mix' : 'Open interleaved mixer'}</span>
        </Button>
      </div>

      {isExpanded && (
        <section
          aria-label="Interleaved Multi-Deck Study"
          className="rounded-xl border border-border-subtle bg-surface p-5 shadow-sm sm:p-6"
        >
          <div className="flex flex-wrap items-start justify-between gap-4">
            <div>
              <div className="inline-flex items-center gap-1.5 text-xxs font-semibold uppercase tracking-[.14em] text-accent">
                <Shuffle size={13} />
                <span>Interleaving · Cross-Topic Practice</span>
              </div>
              <h3 className="mt-1 font-sans text-lg font-semibold tracking-tight text-text-primary">
                Interleaved Multi-Deck Study Session
              </h3>
            </div>

            <span className="inline-flex items-center gap-1.5 rounded-full bg-surface-sunken px-3 py-1 text-xs font-medium text-text-secondary">
              <Layers size={12} className="text-accent" />
              <span>{decks.length} decks available</span>
            </span>
          </div>

          <p className="mt-2 text-xs leading-relaxed text-text-secondary">
            Mix up different sub-topics, decks, or problem types during a single study session rather than blocking hours for one topic. This forces your brain to constantly identify and differentiate concepts.
          </p>

          {/* Deck Selection & Options */}
          <div className="mt-5 rounded-xl border border-border-subtle bg-surface-sunken/40 p-4">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="flex items-center gap-2">
                <span className="text-xs font-medium text-text-primary">Select decks to mix:</span>
                <button
                  type="button"
                  onClick={selectAll}
                  className="text-xxs font-medium text-accent underline hover:text-text-primary"
                >
                  Mix all decks
                </button>
                <span className="text-text-muted">·</span>
                <button
                  type="button"
                  onClick={clearSelection}
                  className="text-xxs text-text-muted underline hover:text-text-primary"
                >
                  Clear
                </button>
              </div>

              <div className="flex flex-wrap items-center gap-3">
                {/* Mode selection */}
                <div className="inline-flex rounded-lg border border-border-subtle bg-surface-sunken p-0.5 text-xs">
                  <button
                    type="button"
                    onClick={() => setSessionMode('flashcard')}
                    className={cn(
                      'inline-flex h-7 items-center rounded-md px-2.5 text-xs font-medium transition-colors',
                      sessionMode === 'flashcard'
                        ? 'bg-surface text-text-primary shadow-2xs'
                        : 'text-text-secondary hover:text-text-primary',
                    )}
                  >
                    Flashcards
                  </button>
                  <button
                    type="button"
                    onClick={() => setSessionMode('quiz')}
                    className={cn(
                      'inline-flex h-7 items-center rounded-md px-2.5 text-xs font-medium transition-colors',
                      sessionMode === 'quiz'
                        ? 'bg-surface text-text-primary shadow-2xs'
                        : 'text-text-secondary hover:text-text-primary',
                    )}
                  >
                    Practice Quiz
                  </button>
                </div>

                {/* Filter Toggle */}
                <label className="flex cursor-pointer items-center gap-1.5 text-xs text-text-secondary">
                  <input
                    type="checkbox"
                    checked={onlyDueOrWeak}
                    onChange={(e) => setOnlyDueOrWeak(e.target.checked)}
                    className="rounded accent-accent"
                  />
                  <span>Due &amp; weak cards only</span>
                </label>
              </div>
            </div>

            {/* Deck List Checkboxes */}
            <div className="mt-3 grid gap-2 sm:grid-cols-2 lg:grid-cols-3">
              {decks.map((deck) => {
                const isSelected = selectedDeckIds.includes(deck.id);
                return (
                  <label
                    key={deck.id}
                    className={cn(
                      'flex cursor-pointer items-start gap-2.5 rounded-lg border p-3 text-left transition-colors',
                      isSelected
                        ? 'border-accent bg-accent-muted/25 ring-1 ring-accent/20'
                        : 'border-border-subtle bg-surface hover:border-border-default',
                    )}
                  >
                    <input
                      type="checkbox"
                      checked={isSelected}
                      onChange={() => toggleDeck(deck.id)}
                      className="mt-0.5 accent-accent"
                    />
                    <span className="min-w-0 flex-1">
                      <span className="block truncate text-xs font-medium text-text-primary">{deck.title}</span>
                      <span className="mt-0.5 block truncate text-xxs text-text-muted">
                        {deck.cardCount} cards · {deck.dueCount} due
                        {deck.focus ? ` · ${deck.focus}` : ''}
                      </span>
                    </span>
                  </label>
                );
              })}
            </div>
          </div>

          {loadErrors.length > 0 && (
            <p role="alert" className="mt-3 text-xs text-danger-fg">
              {loadErrors.length === 1 ? 'A selected deck' : `${loadErrors.length} selected decks`} could not be loaded: {loadErrors[0].message}
            </p>
          )}

          {/* Launch Footer */}
          <div className="mt-4 flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-2">
              {selectedDeckIds.length >= 2 ? (
                <span className="inline-flex items-center gap-1.5 rounded-full bg-accent-muted px-3 py-1 text-xs font-medium text-accent">
                  <Sparkles size={12} />
                  <span>
                    {interleavedCards.length} {sessionMode === 'quiz' ? 'quiz questions' : 'cards'} across {distinctTopicsCount} {distinctTopicsCount === 1 ? 'topic' : 'topics'} ready to interleave
                  </span>
                </span>
              ) : (
                <span className="text-xs text-text-muted">
                  Select 2 or more decks to enable interleaved practice.
                </span>
              )}
            </div>

            <Button
              disabled={selectedDeckIds.length < 2 || interleavedCards.length === 0 || isLoadingDecks}
              onClick={() => setSessionCards(interleavedCards)}
              className="inline-flex items-center gap-1.5"
            >
              <Play size={13} />
              <span>
                {isLoadingDecks
                  ? 'Loading cards…'
                  : `Start Interleaved Session (${interleavedCards.length})`}
              </span>
            </Button>
          </div>
        </section>
      )}
    </div>
  );
}
