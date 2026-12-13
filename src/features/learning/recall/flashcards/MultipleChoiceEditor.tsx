import { Plus, Trash2 } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { settingsFieldClass } from '@/components/ui/SettingsSection';
import {
  createChoiceDraft,
  MAX_CARD_CHOICES,
  MIN_CARD_CHOICES,
  type ChoiceDraft,
} from '@/features/learning/recall/flashcards/cardForm';

export interface MultipleChoiceEditorProps {
  choices: readonly ChoiceDraft[];
  correctIndex: number;
  disabled?: boolean;
  groupName: string;
  onChange: (choices: ChoiceDraft[], correctIndex: number) => void;
}

/** Controlled editor for 2–8 multiple-choice options with one exclusive right answer. */
export function MultipleChoiceEditor({
  choices,
  correctIndex,
  disabled = false,
  groupName,
  onChange,
}: MultipleChoiceEditorProps) {
  const updateText = (index: number, text: string) => {
    onChange(
      choices.map((item, idx) => (idx === index ? { ...item, text } : item)),
      correctIndex,
    );
  };

  const removeChoice = (index: number) => {
    if (choices.length <= MIN_CARD_CHOICES) return;
    const next = choices.filter((_, idx) => idx !== index);
    const nextCorrect =
      correctIndex === index
        ? 0
        : correctIndex > index
          ? correctIndex - 1
          : correctIndex;
    onChange(next, Math.min(nextCorrect, next.length - 1));
  };

  const addChoice = () => {
    if (choices.length >= MAX_CARD_CHOICES) return;
    onChange([...choices, createChoiceDraft('')], correctIndex);
  };

  return (
    <fieldset disabled={disabled} className="space-y-2.5">
      <div className="flex items-center justify-between gap-2">
        <legend className="text-sm font-medium text-text-primary">Answer choices</legend>
        <span className="text-xs text-text-muted">Select the right answer</span>
      </div>
      <div className="space-y-2">
        {choices.map((choice, index) => (
          <div key={choice.id} className="flex items-center gap-2">
            <input
              type="radio"
              name={groupName}
              aria-label={`Mark choice ${index + 1} as right answer`}
              checked={correctIndex === index}
              onChange={() => onChange([...choices], index)}
              className="h-4 w-4 shrink-0 accent-accent"
            />
            <input
              type="text"
              aria-label={`Choice ${index + 1}`}
              placeholder={`Option ${index + 1}`}
              value={choice.text}
              onChange={(event) => updateText(index, event.target.value)}
              className={`${settingsFieldClass} min-w-0 flex-1`}
            />
            <Button
              type="button"
              variant="ghost"
              size="icon"
              disabled={disabled || choices.length <= MIN_CARD_CHOICES}
              aria-label={`Remove choice ${index + 1}`}
              onClick={() => removeChoice(index)}
            >
              <Trash2 className="h-3.5 w-3.5" />
            </Button>
          </div>
        ))}
      </div>
      {choices.length < MAX_CARD_CHOICES && (
        <Button type="button" variant="ghost" size="sm" className="-ml-2 gap-1.5" onClick={addChoice}>
          <Plus className="h-3.5 w-3.5" />
          Add choice
        </Button>
      )}
    </fieldset>
  );
}
