import { describe, expect, it } from 'vitest';

import {
  canSwitchStudyFormat,
  cardFormatBadge,
  createChoiceDraft,
  initialChoicesForCard,
  isCardActive,
  isCardDue,
  supportsQuiz,
  validateCardAnswerDraft,
} from '@/features/learning/recall/flashcards/cardForm';

describe('cardForm helpers', () => {
  it('filters suspended cards out of active, due, and quiz checks', () => {
    const active = { dueAt: 100, suspended: false, format: 'multiple_choice' as const, options: ['A', 'B'] };
    const paused = { ...active, suspended: true };

    expect(isCardActive(active)).toBe(true);
    expect(isCardActive(paused)).toBe(false);
    expect(isCardDue(active, 200)).toBe(true);
    expect(isCardDue(paused, 200)).toBe(false);
    expect(supportsQuiz(active)).toBe(true);
    expect(supportsQuiz(paused)).toBe(false);
  });

  it('validates question-answer and multiple-choice answer drafts cleanly', () => {
    expect(validateCardAnswerDraft('question_answer', '  ', [], 0)).toEqual({
      ok: false,
      error: 'Enter an answer for this card.',
    });
    expect(validateCardAnswerDraft('question_answer', '  ATP  ', [], 0)).toEqual({
      ok: true,
      answer: 'ATP',
      options: [],
      correctIndex: 0,
    });

    const dupChoices = [createChoiceDraft('Alpha'), createChoiceDraft('alpha')];
    expect(validateCardAnswerDraft('multiple_choice', '', dupChoices, 0)).toEqual({
      ok: false,
      error: 'Answer choices must be distinct.',
    });

    const validChoices = [createChoiceDraft('  Alpha '), createChoiceDraft('Beta')];
    expect(validateCardAnswerDraft('multiple_choice', '', validChoices, 1)).toEqual({
      ok: true,
      answer: 'Beta',
      options: ['Alpha', 'Beta'],
      correctIndex: 1,
    });
  });

  it('seeds multiple-choice drafts from an existing Q&A answer', () => {
    const seeded = initialChoicesForCard({ answer: 'Chlorophyll', options: [], correctIndex: 0 });
    expect(seeded.correctIndex).toBe(0);
    expect(seeded.choices.map((c) => c.text)).toEqual(['Chlorophyll', '']);
  });

  it('allows more than 8 multiple-choice options and protects typed recall card formats', () => {
    const tenChoices = Array.from({ length: 10 }, (_, i) => createChoiceDraft(`Choice ${i + 1}`));
    expect(validateCardAnswerDraft('multiple_choice', '', tenChoices, 9)).toEqual({
      ok: true,
      answer: 'Choice 10',
      options: tenChoices.map((c) => c.text),
      correctIndex: 9,
    });

    expect(canSwitchStudyFormat({ recallFormat: undefined })).toBe(true);
    expect(canSwitchStudyFormat({ recallFormat: 'question_answer' })).toBe(true);
    expect(canSwitchStudyFormat({ recallFormat: 'multiple_choice' })).toBe(true);
    expect(canSwitchStudyFormat({ recallFormat: 'cloze' })).toBe(false);
    expect(canSwitchStudyFormat({ recallFormat: 'code_prediction' })).toBe(false);
    expect(cardFormatBadge({ format: 'question_answer', recallFormat: 'cloze' })).toBe('Cloze');
    expect(cardFormatBadge({ format: 'multiple_choice', recallFormat: undefined })).toBe('Quiz');
  });
});
