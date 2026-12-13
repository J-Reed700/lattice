import { describe, expect, it } from 'vitest';

import {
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
});
