import { useState, type FormEvent } from 'react';

import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog';
import { settingsFieldClass } from '@/components/ui/SettingsSection';
import {
  initialChoicesForCard,
  validateCardAnswerDraft,
  type ChoiceDraft,
} from '@/features/learning/recall/flashcards/cardForm';
import { MultipleChoiceEditor } from '@/features/learning/recall/flashcards/MultipleChoiceEditor';
import { useSetFlashcardFormat } from '@/features/learning/recall/flashcards/useFlashcards';
import type { StudyCardDto, StudyCardFormat } from '@/lib/bindings';

export interface CardFormatDialogProps {
  card: StudyCardDto | null;
  onClose: () => void;
}

function CardFormatForm({ card, onClose }: { card: StudyCardDto; onClose: () => void }) {
  const setCardFormat = useSetFlashcardFormat();
  const targetFormat: StudyCardFormat =
    (card.format ?? 'multiple_choice') === 'multiple_choice' ? 'question_answer' : 'multiple_choice';
  const [answer, setAnswer] = useState(card.answer);
  const initial = initialChoicesForCard(card);
  const [choices, setChoices] = useState<ChoiceDraft[]>(initial.choices);
  const [correctIndex, setCorrectIndex] = useState(initial.correctIndex);
  const [validationError, setValidationError] = useState<string | null>(null);

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault();
    const validated = validateCardAnswerDraft(targetFormat, answer, choices, correctIndex);
    if (!validated.ok) {
      setValidationError(validated.error);
      return;
    }
    setValidationError(null);
    setCardFormat.mutate(
      {
        cardId: card.id,
        format: targetFormat,
        answer: validated.answer,
        options: validated.options,
        correctIndex: validated.correctIndex,
      },
      { onSuccess: onClose },
    );
  };

  return (
    <form className="mt-4 space-y-4" onSubmit={handleSubmit}>
      {targetFormat === 'question_answer' ? (
        <div>
          <label htmlFor="switch-format-answer" className="mb-1.5 block text-sm font-medium text-text-primary">
            Answer
          </label>
          <textarea
            id="switch-format-answer"
            rows={3}
            required
            disabled={setCardFormat.isPending}
            value={answer}
            onChange={(event) => setAnswer(event.target.value)}
            className={`${settingsFieldClass} w-full resize-y py-2`}
          />
        </div>
      ) : (
        <MultipleChoiceEditor
          choices={choices}
          correctIndex={correctIndex}
          disabled={setCardFormat.isPending}
          groupName={`switch-format-${card.id}`}
          onChange={(nextChoices, nextIndex) => {
            setChoices(nextChoices);
            setCorrectIndex(nextIndex);
          }}
        />
      )}

      {(validationError || setCardFormat.isError) && (
        <p role="alert" className="text-sm text-danger-fg">
          {validationError ?? setCardFormat.error?.message}
        </p>
      )}

      <div className="flex justify-end gap-2 pt-2">
        <Button type="button" variant="ghost" disabled={setCardFormat.isPending} onClick={onClose}>
          Cancel
        </Button>
        <Button type="submit" disabled={setCardFormat.isPending}>
          {setCardFormat.isPending
            ? 'Switching…'
            : targetFormat === 'multiple_choice'
              ? 'Switch to multiple choice'
              : 'Switch to Q&A'}
        </Button>
      </div>
    </form>
  );
}

/** Dialog to convert an existing card between Q&A and multiple-choice while preserving its schedule. */
export function CardFormatDialog({ card, onClose }: CardFormatDialogProps) {
  const targetLabel =
    card && (card.format ?? 'multiple_choice') === 'multiple_choice'
      ? 'question & answer'
      : 'multiple choice';

  return (
    <Dialog open={card !== null} onOpenChange={(open) => { if (!open) onClose(); }}>
      <DialogContent className="max-h-[85vh] overflow-y-auto sm:max-w-lg">
        <DialogTitle>Switch to {targetLabel}</DialogTitle>
        <DialogDescription>
          {card && (card.format ?? 'multiple_choice') === 'multiple_choice'
            ? 'Your review schedule and citations stay intact. Switching to Q&A keeps the right answer and removes the extra multiple-choice options.'
            : 'Your review schedule and citations stay intact when you change a card’s format.'}
        </DialogDescription>
        {card && <CardFormatForm key={card.id} card={card} onClose={onClose} />}
      </DialogContent>
    </Dialog>
  );
}
