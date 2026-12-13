import type { StudyCardDto, StudyCardFormat } from '@/lib/bindings';

/** Bounds match the `study_cards` `CHECK(correct_index BETWEEN 0 AND 7)` and recall domain rules. */
export const MIN_CARD_CHOICES = 2;
export const MAX_CARD_CHOICES = 8;

export interface ChoiceDraft {
  id: string;
  text: string;
}

export type AnswerValidation =
  | { ok: true; answer: string; options: string[]; correctIndex: number }
  | { ok: false; error: string };

export function isCardActive(card: Pick<StudyCardDto, 'suspended'>): boolean {
  return !card.suspended;
}

export function isCardDue(card: Pick<StudyCardDto, 'dueAt' | 'suspended'>, now: number): boolean {
  return !card.suspended && card.dueAt <= now;
}

export function supportsQuiz(card: Pick<StudyCardDto, 'format' | 'options' | 'suspended'>): boolean {
  return !card.suspended && (card.format ?? 'multiple_choice') === 'multiple_choice' && card.options.length > 0;
}

export function createChoiceDraft(text = ''): ChoiceDraft {
  return { id: crypto.randomUUID(), text };
}

export function initialChoicesForCard(card?: Pick<StudyCardDto, 'answer' | 'options' | 'correctIndex'>): {
  choices: ChoiceDraft[];
  correctIndex: number;
} {
  if (card && card.options.length >= MIN_CARD_CHOICES) {
    return {
      choices: card.options.map((text) => createChoiceDraft(text)),
      correctIndex: Math.min(card.correctIndex, card.options.length - 1),
    };
  }
  const first = card?.answer.trim() ?? '';
  return {
    choices: [createChoiceDraft(first), createChoiceDraft('')],
    correctIndex: 0,
  };
}

/** Single-source-of-truth validation for Q&A and multiple-choice answer drafts. */
export function validateCardAnswerDraft(
  format: StudyCardFormat,
  answer: string,
  choices: readonly ChoiceDraft[],
  correctIndex: number,
): AnswerValidation {
  if (format === 'question_answer') {
    const trimmed = answer.trim();
    if (!trimmed) return { ok: false, error: 'Enter an answer for this card.' };
    return { ok: true, answer: trimmed, options: [], correctIndex: 0 };
  }

  const normalized = choices.map((choice) => choice.text.trim());
  if (normalized.length < MIN_CARD_CHOICES || normalized.length > MAX_CARD_CHOICES) {
    return { ok: false, error: `Add between ${MIN_CARD_CHOICES} and ${MAX_CARD_CHOICES} answer choices.` };
  }
  if (normalized.some((text) => !text)) {
    return { ok: false, error: 'Fill in every answer choice or remove blank rows.' };
  }
  const unique = new Set(normalized.map((text) => text.toLocaleLowerCase()));
  if (unique.size !== normalized.length) {
    return { ok: false, error: 'Answer choices must be distinct.' };
  }
  if (correctIndex < 0 || correctIndex >= normalized.length) {
    return { ok: false, error: 'Select the right answer choice.' };
  }
  return {
    ok: true,
    answer: normalized[correctIndex],
    options: normalized,
    correctIndex,
  };
}
