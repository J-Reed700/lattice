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
import { useAddFlashcard } from '@/features/learning/recall/flashcards/useFlashcards';
import type { StudyCardFormat } from '@/lib/bindings';

export interface CardAuthorDialogProps {
  deckId: string;
  defaultTopic?: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

function CardAuthorForm({
  deckId,
  defaultTopic,
  onClose,
}: {
  deckId: string;
  defaultTopic: string;
  onClose: () => void;
}) {
  const addCard = useAddFlashcard();
  const [format, setFormat] = useState<StudyCardFormat>('question_answer');
  const [question, setQuestion] = useState('');
  const [answer, setAnswer] = useState('');
  const [choices, setChoices] = useState<ChoiceDraft[]>(() => initialChoicesForCard().choices);
  const [correctIndex, setCorrectIndex] = useState(0);
  const [explanation, setExplanation] = useState('');
  const [topic, setTopic] = useState(defaultTopic);
  const [validationError, setValidationError] = useState<string | null>(null);

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault();
    const trimmedQuestion = question.trim();
    if (!trimmedQuestion) {
      setValidationError('Enter a question for this card.');
      return;
    }
    const validated = validateCardAnswerDraft(format, answer, choices, correctIndex);
    if (!validated.ok) {
      setValidationError(validated.error);
      return;
    }
    setValidationError(null);
    addCard.mutate(
      {
        deckId,
        format,
        question: trimmedQuestion,
        answer: validated.answer,
        options: validated.options,
        correctIndex: validated.correctIndex,
        explanation: explanation.trim(),
        topic: topic.trim(),
      },
      { onSuccess: onClose },
    );
  };

  return (
    <form className="mt-4 space-y-4" onSubmit={handleSubmit}>
      <div>
        <label htmlFor="new-card-format" className="mb-1.5 block text-sm font-medium text-text-primary">
          Card format
        </label>
        <select
          id="new-card-format"
          value={format}
          disabled={addCard.isPending}
          onChange={(event) => {
            setFormat(event.target.value as StudyCardFormat);
            setValidationError(null);
          }}
          className={`${settingsFieldClass} w-full`}
        >
          <option value="question_answer">Question &amp; answer</option>
          <option value="multiple_choice">Multiple choice</option>
        </select>
      </div>

      <div>
        <label htmlFor="new-card-question" className="mb-1.5 block text-sm font-medium text-text-primary">
          Question
        </label>
        <textarea
          id="new-card-question"
          rows={3}
          required
          disabled={addCard.isPending}
          value={question}
          onChange={(event) => setQuestion(event.target.value)}
          placeholder="What do you want to recall?"
          className={`${settingsFieldClass} w-full resize-y py-2`}
        />
      </div>

      {format === 'question_answer' ? (
        <div>
          <label htmlFor="new-card-answer" className="mb-1.5 block text-sm font-medium text-text-primary">
            Answer
          </label>
          <textarea
            id="new-card-answer"
            rows={3}
            required
            disabled={addCard.isPending}
            value={answer}
            onChange={(event) => setAnswer(event.target.value)}
            placeholder="Write the answer…"
            className={`${settingsFieldClass} w-full resize-y py-2`}
          />
        </div>
      ) : (
        <MultipleChoiceEditor
          choices={choices}
          correctIndex={correctIndex}
          disabled={addCard.isPending}
          groupName="add-card-correct-choice"
          onChange={(nextChoices, nextIndex) => {
            setChoices(nextChoices);
            setCorrectIndex(nextIndex);
          }}
        />
      )}

      <div>
        <label htmlFor="new-card-explanation" className="mb-1.5 block text-sm font-medium text-text-primary">
          Explanation <span className="font-normal text-text-muted">· optional</span>
        </label>
        <textarea
          id="new-card-explanation"
          rows={2}
          disabled={addCard.isPending}
          value={explanation}
          onChange={(event) => setExplanation(event.target.value)}
          placeholder="Why this answer is right, or a helpful hint"
          className={`${settingsFieldClass} w-full resize-y py-2`}
        />
      </div>

      <div>
        <label htmlFor="new-card-topic" className="mb-1.5 block text-sm font-medium text-text-primary">
          Topic <span className="font-normal text-text-muted">· optional</span>
        </label>
        <input
          id="new-card-topic"
          type="text"
          disabled={addCard.isPending}
          value={topic}
          onChange={(event) => setTopic(event.target.value)}
          placeholder="Used to group and interleave reviews"
          className={`${settingsFieldClass} w-full`}
        />
      </div>

      {(validationError || addCard.isError) && (
        <p role="alert" className="text-sm text-danger-fg">
          {validationError ?? addCard.error?.message}
        </p>
      )}

      <div className="flex justify-end gap-2 pt-2">
        <Button type="button" variant="ghost" disabled={addCard.isPending} onClick={onClose}>
          Cancel
        </Button>
        <Button type="submit" disabled={addCard.isPending}>
          {addCard.isPending ? 'Adding…' : 'Add card'}
        </Button>
      </div>
    </form>
  );
}

/** Dialog to author and add a new flashcard directly into an existing deck. */
export function CardAuthorDialog({
  deckId,
  defaultTopic = '',
  open,
  onOpenChange,
}: CardAuthorDialogProps) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[85vh] overflow-y-auto sm:max-w-lg">
        <DialogTitle>Add card</DialogTitle>
        <DialogDescription>
          Write a new card for this deck. It starts due right away on its own FSRS schedule.
        </DialogDescription>
        {open && (
          <CardAuthorForm
            key={`${deckId}:${defaultTopic}`}
            deckId={deckId}
            defaultTopic={defaultTopic}
            onClose={() => onOpenChange(false)}
          />
        )}
      </DialogContent>
    </Dialog>
  );
}
