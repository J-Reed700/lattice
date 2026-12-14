import type { LearningRecallCardFormat, StudyCardDto, StudyCardFormat } from '@/lib/bindings';

/** Multiple-choice questions require at least two options to present a choice. */
export const MIN_CARD_CHOICES = 2;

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

/**
 * Only plain Q&A and multiple-choice cards can convert in place from the deck
 * view. Typed course-recall cards (cloze, reverse, code prediction,
 * reconstruction) carry format-specific fields edited in their course Recall tab.
 */
export function canSwitchStudyFormat(card: Pick<StudyCardDto, 'recallFormat'>): boolean {
  return !card.recallFormat || card.recallFormat === 'question_answer' || card.recallFormat === 'multiple_choice';
}

const RECALL_FORMAT_BADGES: Record<LearningRecallCardFormat, string> = {
  multiple_choice: 'Quiz',
  question_answer: 'Q&A',
  cloze: 'Cloze',
  reverse: 'Reverse',
  code_prediction: 'Code',
  reconstruction: 'Reconstruction',
};

export function cardFormatBadge(card: Pick<StudyCardDto, 'format' | 'recallFormat'>): string {
  if (card.recallFormat) return RECALL_FORMAT_BADGES[card.recallFormat];
  return (card.format ?? 'multiple_choice') === 'multiple_choice' ? 'Quiz' : 'Q&A';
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
  if (normalized.length < MIN_CARD_CHOICES) {
    return { ok: false, error: `Add at least ${MIN_CARD_CHOICES} answer choices.` };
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
