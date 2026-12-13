import { useEffect, useState } from 'react';

import { ArrowLeft, PencilLine, Plus } from 'lucide-react';
import { useSearchParams } from 'react-router';

import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog';
import { PageHeader, SectionHeading } from '@/components/ui/PageHeader';
import { CardAuthorDialog } from '@/features/learning/recall/flashcards/CardAuthorDialog';
import { isCardActive, isCardDue, supportsQuiz } from '@/features/learning/recall/flashcards/cardForm';
import { CardFormatDialog } from '@/features/learning/recall/flashcards/CardFormatDialog';
import { CardLifecycleDialogs, type CardTarget } from '@/features/learning/recall/flashcards/CardLifecycleDialogs';
import { DeckTarget } from '@/features/learning/recall/flashcards/DeckTarget';
import { FlashcardCardRow } from '@/features/learning/recall/flashcards/FlashcardCardRow';
import { FlashcardSession, type FlashcardMode } from '@/features/learning/recall/flashcards/FlashcardSession';
import { NewFlashcardDeck } from '@/features/learning/recall/flashcards/NewFlashcardDeck';
import { fromNow, interleaveByTopic } from '@/features/learning/recall/flashcards/retrieval';
import {
  useDeleteFlashcardDeck,
  useFlashcardDeck,
  useSetFlashcardSuspended,
} from '@/features/learning/recall/flashcards/useFlashcards';
import type { StudyCardDto } from '@/lib/bindings';
import { Editable } from '@/shared/edits/Editable';
import { openEditor } from '@/shared/edits/editorStore';

interface Session { id: string; cards: StudyCardDto[]; mode: FlashcardMode }

function shuffled<T>(items: T[]): T[] {
  const result = [...items];
  for (let i = result.length - 1; i > 0; i--) {
    const j = Math.floor(Math.random() * (i + 1));
    [result[i], result[j]] = [result[j], result[i]];
  }
  return result;
}

/**
 * One flashcard deck inside Studio, addressed by `/studio?deck=<id>` so a
 * link from a conversation opens it directly. `?newDeck=1` shows the form
 * that generates one from library documents or starts a blank deck.
 */
export function FlashcardDeckView() {
  const [params, setParams] = useSearchParams();
  const id = params.get('deck');
  const creating = params.get('newDeck') === '1';
  const deck = useFlashcardDeck(id);
  const removeDeck = useDeleteFlashcardDeck();
  const toggleSuspended = useSetFlashcardSuspended();
  const [session, setSession] = useState<Session | null>(null);
  const [confirmDeleteDeck, setConfirmDeleteDeck] = useState(false);
  const [addingCard, setAddingCard] = useState(false);
  const [formatCard, setFormatCard] = useState<StudyCardDto | null>(null);
  const [resetCard, setResetCard] = useState<CardTarget | null>(null);
  const [deleteCard, setDeleteCard] = useState<CardTarget | null>(null);
  const [now, setNow] = useState(Date.now);

  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => window.clearInterval(timer);
  }, []);

  const current = deck.data;
  const activeCards = current?.cards.filter(isCardActive) ?? [];
  const pausedCount = (current?.cards.length ?? 0) - activeCards.length;
  const due = activeCards.filter((card) => isCardDue(card, now)).sort((a, b) => a.dueAt - b.dueAt);
  const quizCards = activeCards.filter(supportsQuiz);
  const weakCards = activeCards.filter((card) => card.lapses > 0).sort((a, b) => b.lapses - a.lapses);
  const weakQuizCards = weakCards.filter(supportsQuiz);
  const weakTopics = [...new Set(weakCards.map((card) => card.topic).filter(Boolean))].slice(0, 5);
  const start = (cards: StudyCardDto[], mode: FlashcardMode) => setSession({ id: crypto.randomUUID(), cards, mode });
  const back = () => { setSession(null); setParams({}); };
  const backButton = <Button variant="ghost" className="mb-5 -ml-3 gap-2" onClick={back}><ArrowLeft className="h-4 w-4" />Studio</Button>;
  const cardMutationError = toggleSuspended.error?.message;
  const cardActionBusy = toggleSuspended.isPending;

  let content;
  if (creating) {
    content = <NewFlashcardDeck onCreated={(deckId) => setParams({ deck: deckId })} onCancel={back} />;
  } else if (session && current) {
    content = <FlashcardSession key={session.id} title={current.title} cards={session.cards} mode={session.mode} targetAt={current.targetAt} onClose={() => setSession(null)} />;
  } else {
    content = <>
      {backButton}
      {deck.isPending && <p role="status" className="text-sm text-text-muted">Loading deck…</p>}
      {deck.isError && <div role="alert"><p className="text-sm text-danger-fg">{deck.error.message}</p><Button variant="secondary" className="mt-4" onClick={() => void deck.refetch()}>Retry</Button></div>}
      {current && <>
        <Editable content={{ kind: 'study.deck', key: current.id }} label={`deck: ${current.title}`}>
          <PageHeader
            title={current.title}
            meta={`${current.cards.length} ${current.cards.length === 1 ? 'card' : 'cards'} · ${due.length} due${pausedCount > 0 ? ` · ${pausedCount} paused` : ''}${current.focus ? ` · ${current.focus}` : ''}${current.targetAt && current.targetAt > now ? ` · target ${fromNow(current.targetAt, now)}` : ''}`}
            actions={
              <Button
                variant="ghost"
                size="sm"
                className="gap-1.5"
                onClick={(event) =>
                  openEditor(
                    { content: { kind: 'study.deck', key: current.id }, path: null, fragment: null },
                    { returnFocusTo: event.currentTarget },
                  )
                }
              >
                <PencilLine className="h-3.5 w-3.5" />
                Edit deck
              </Button>
            }
          />
          {current.studyGoal && <p className="mb-6 text-sm text-text-secondary">Learning goal · {current.studyGoal}</p>}
        </Editable>
        <div className="mb-8 flex flex-wrap gap-2">
          <Button disabled={due.length === 0} onClick={() => start(interleaveByTopic(due), 'flashcard')}>Review due{due.length > 0 ? ` (${due.length})` : ''}</Button>
          <Button variant="secondary" disabled={!quizCards.length} title={quizCards.length ? undefined : 'This deck has no active multiple-choice cards'} onClick={() => start(shuffled(quizCards), 'quiz')}>Practice quiz</Button>
          <Button variant="ghost" disabled={!activeCards.length} onClick={() => start(interleaveByTopic(activeCards), 'flashcard')}>Study all</Button>
        </div>
        <DeckTarget deck={current} now={now} />
        {due.length === 0 && activeCards.length > 0 && (
          <p className="mb-8 text-sm text-text-muted">
            Next review {new Date(Math.min(...activeCards.map((card) => card.dueAt))).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })}.
          </p>
        )}
        {weakTopics.length > 0 && (
          <section className="mb-8">
            <SectionHeading>Topics to revisit</SectionHeading>
            <p className="text-sm leading-relaxed text-text-secondary">{weakTopics.join(' · ')}</p>
            <div className="mt-3 flex flex-wrap gap-2">
              <Button variant="ghost" size="sm" className="-ml-3" onClick={() => start(shuffled(weakCards), 'flashcard')}>Review missed cards</Button>
              {weakQuizCards.length > 0 && <Button variant="ghost" size="sm" onClick={() => start(shuffled(weakQuizCards), 'quiz')}>Practice missed quiz cards</Button>}
            </div>
          </section>
        )}
        <div className="mb-3 flex items-center justify-between gap-3">
          <SectionHeading className="mb-0">Cards</SectionHeading>
          <Button variant="secondary" size="sm" className="gap-1.5" onClick={() => setAddingCard(true)}>
            <Plus className="h-3.5 w-3.5" />
            Add card
          </Button>
        </div>
        {cardMutationError && <p role="alert" className="mb-3 text-sm text-danger-fg">{cardMutationError}</p>}
        {current.cards.length > 0 ? (
          <div className="border-t border-border-subtle">
            {current.cards.map((card, index) => (
              <FlashcardCardRow
                key={card.id}
                card={card}
                index={index}
                busy={cardActionBusy}
                onSwitchFormat={setFormatCard}
                onToggleSuspended={(target) =>
                  toggleSuspended.mutate({ cardId: target.id, suspended: !target.suspended })
                }
                onRequestReset={(target) => setResetCard({ id: target.id, prompt: target.question })}
                onRequestDelete={(target) => setDeleteCard({ id: target.id, prompt: target.question })}
              />
            ))}
          </div>
        ) : (
          <div className="rounded-xl border border-dashed border-border-default p-6 text-center">
            <p className="text-sm text-text-secondary">No cards in this deck yet.</p>
            <Button variant="secondary" size="sm" className="mt-3 gap-1.5" onClick={() => setAddingCard(true)}>
              <Plus className="h-3.5 w-3.5" />
              Add your first card
            </Button>
          </div>
        )}
        <div className="mt-8 flex items-center justify-between gap-4">
          <p className="text-xs text-text-muted">
            {current.modelName === 'manual' ? 'Manually created' : `Generated with ${current.modelName}`}
          </p>
          <Button variant="ghost" size="sm" onClick={() => setConfirmDeleteDeck(true)}>Delete deck</Button>
        </div>
      </>}
    </>;
  }

  return <main className="h-full overflow-y-auto bg-bg"><div className="mx-auto w-full max-w-[800px] px-6 pb-16 pt-10">
    {content}

    {current && (
      <CardAuthorDialog
        deckId={current.id}
        defaultTopic={current.focus}
        open={addingCard}
        onOpenChange={setAddingCard}
      />
    )}

    <CardFormatDialog card={formatCard} onClose={() => setFormatCard(null)} />

    <CardLifecycleDialogs
      resetTarget={resetCard}
      deleteTarget={deleteCard}
      onCloseReset={() => setResetCard(null)}
      onCloseDelete={() => setDeleteCard(null)}
    />

    <Dialog open={confirmDeleteDeck} onOpenChange={(open) => { if (!removeDeck.isPending) setConfirmDeleteDeck(open); }}>
      <DialogContent>
        <DialogTitle>Delete {current?.title}?</DialogTitle>
        <DialogDescription>This removes the deck, its cards, and its review history. Your source documents stay in the library.</DialogDescription>
        {removeDeck.isError && <p role="alert" className="text-sm text-danger-fg">{removeDeck.error.message}</p>}
        <div className="flex justify-end gap-2">
          <Button variant="ghost" disabled={removeDeck.isPending} onClick={() => setConfirmDeleteDeck(false)}>Cancel</Button>
          <Button variant="destructive" disabled={removeDeck.isPending} onClick={() => { if (id) removeDeck.mutate(id, { onSuccess: () => { setConfirmDeleteDeck(false); back(); } }); }}>
            {removeDeck.isPending ? 'Deleting…' : 'Delete deck'}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  </div></main>;
}
