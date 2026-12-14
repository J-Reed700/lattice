import { Pause, Play, RotateCcw, Shuffle, Trash2 } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { CardText, cardPreview } from '@/features/learning/recall/CardText';
import { canSwitchStudyFormat, cardFormatBadge } from '@/features/learning/recall/flashcards/cardForm';
import { FlashcardSource } from '@/features/learning/recall/flashcards/FlashcardSource';
import type { StudyCardDto } from '@/lib/bindings';
import { cn } from '@/lib/utils';
import { Editable } from '@/shared/edits/Editable';
import { openEditor } from '@/shared/edits/editorStore';

export interface FlashcardCardRowProps {
  card: StudyCardDto;
  index: number;
  busy?: boolean;
  onSwitchFormat: (card: StudyCardDto) => void;
  onToggleSuspended: (card: StudyCardDto) => void;
  onRequestReset: (card: StudyCardDto) => void;
  onRequestDelete: (card: StudyCardDto) => void;
}

/** One expandable card row inside a flashcard deck with full edit, format, schedule, and delete controls. */
export function FlashcardCardRow({
  card,
  index,
  busy = false,
  onSwitchFormat,
  onToggleSuspended,
  onRequestReset,
  onRequestDelete,
}: FlashcardCardRowProps) {
  const isMultipleChoice = (card.format ?? 'multiple_choice') === 'multiple_choice';
  const canSwitchFormat = canSwitchStudyFormat(card);
  const formatLabel = cardFormatBadge(card);
  const isPaused = Boolean(card.suspended);
  const hasProgress = card.reviewCount > 0 || card.lapses > 0;

  return (
    <details className="border-b border-border-subtle py-4">
      <summary className="flex cursor-pointer items-baseline gap-2 text-sm leading-relaxed text-text-primary">
        <span className="shrink-0 text-text-muted">{index + 1}.</span>
        <span className={cn('min-w-0 flex-1', isPaused && 'text-text-muted line-through decoration-border-strong')}>
          {cardPreview(card.question)}
        </span>
        <span className="flex shrink-0 items-center gap-1.5 text-xxs text-text-muted">
          {card.topic && (
            <span className="rounded-full bg-surface-sunken px-2 py-0.5 text-text-secondary">
              {card.topic}
            </span>
          )}
          <span className="rounded-full border border-border-subtle px-2 py-0.5">
            {formatLabel}
          </span>
          {isPaused && (
            <span className="rounded-full bg-warning-muted px-2 py-0.5 font-medium text-warning-fg">
              Paused
            </span>
          )}
        </span>
      </summary>
      <div className="ml-6 mt-4">
        <Editable content={{ kind: 'study.card', key: card.id }} label={`card: ${card.question.split('\n')[0]}`}>
          {card.question.trim() !== cardPreview(card.question) && (
            <CardText className="mb-3 text-sm text-text-primary" text={card.question} />
          )}
          <CardText className="mb-3 text-sm font-medium text-text-primary" text={card.answer} />
          {isMultipleChoice && card.options.length > 0 && (
            <ol className="mb-3 space-y-1 text-xs text-text-secondary">
              {card.options.map((option, optionIndex) => (
                <li
                  key={`${card.id}:opt:${optionIndex}`}
                  className={cn(optionIndex === card.correctIndex && 'font-medium text-text-primary')}
                >
                  {String.fromCharCode(65 + optionIndex)}. {option}
                </li>
              ))}
            </ol>
          )}
          {card.explanation && (
            <CardText className="text-sm leading-relaxed text-text-secondary" text={card.explanation} />
          )}
        </Editable>
        <FlashcardSource sources={card.citations?.length ? card.citations : [card.source]} />
        <div className="mt-4 flex flex-wrap items-center justify-between gap-2">
          <span className="text-xs text-text-muted">
            {card.reviewCount} {card.reviewCount === 1 ? 'review' : 'reviews'}
            {card.lapses > 0 ? ` · ${card.lapses} missed` : ''}
            {isPaused ? ' · paused' : ''}
          </span>
          <div className="flex flex-wrap items-center gap-1">
            <Button
              variant="ghost"
              size="sm"
              disabled={busy}
              onClick={(event) =>
                openEditor(
                  { content: { kind: 'study.card', key: card.id }, path: null, fragment: null },
                  { returnFocusTo: event.currentTarget },
                )
              }
            >
              Edit card
            </Button>
            {canSwitchFormat && (
              <Button
                variant="ghost"
                size="sm"
                className="gap-1.5"
                disabled={busy}
                onClick={() => onSwitchFormat(card)}
              >
                <Shuffle className="h-3.5 w-3.5" />
                {isMultipleChoice ? 'To Q&A' : 'To quiz'}
              </Button>
            )}
            <Button
              variant="ghost"
              size="sm"
              className="gap-1.5"
              disabled={busy}
              onClick={() => onToggleSuspended(card)}
            >
              {isPaused ? <Play className="h-3.5 w-3.5" /> : <Pause className="h-3.5 w-3.5" />}
              {isPaused ? 'Resume' : 'Pause'}
            </Button>
            {hasProgress && (
              <Button
                variant="ghost"
                size="sm"
                className="gap-1.5"
                disabled={busy}
                onClick={() => onRequestReset(card)}
              >
                <RotateCcw className="h-3.5 w-3.5" />
                Reset
              </Button>
            )}
            <Button
              variant="ghost"
              size="sm"
              className="gap-1.5 text-danger-fg hover:text-danger-fg"
              disabled={busy}
              onClick={() => onRequestDelete(card)}
            >
              <Trash2 className="h-3.5 w-3.5" />
              Delete
            </Button>
          </div>
        </div>
      </div>
    </details>
  );
}
