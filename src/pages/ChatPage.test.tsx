import { render } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type { CreateFlashcardsAction } from '@/features/chat/components/sidebar/ConversationList';

import { ChatPage } from './ChatPage';

const h = vi.hoisted(() => ({
  action: null as unknown,
  deck: { mutate: vi.fn(), isPending: false, variables: undefined as { conversationId: string } | undefined },
  toast: { error: vi.fn() },
}));

vi.mock('@/features/chat', () => ({
  ChatView: ({ createFlashcards }: { createFlashcards: unknown }) => { h.action = createFlashcards; return null; },
}));
vi.mock('@/features/learning/recall/flashcards/useFlashcards', () => ({ useGenerateConversationFlashcardDeck: () => h.deck }));
vi.mock('@/stores/toastStore', () => ({ toast: h.toast }));

const renderedAction = () => {
  render(<ChatPage />);
  return h.action as CreateFlashcardsAction;
};

describe('ChatPage', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    h.deck = { mutate: vi.fn(), isPending: false, variables: undefined };
  });

  it('creates flashcards titled after the conversation and reports a failure', () => {
    const action = renderedAction();
    expect(action.runningFor).toBeNull();
    action.run({ id: 'a', title: 'Volcanoes' });
    expect(h.deck.mutate).toHaveBeenCalledWith(
      { conversationId: 'a', title: 'Volcanoes · Verified claims' },
      expect.objectContaining({ onError: expect.any(Function) }),
    );
    const { onError } = h.deck.mutate.mock.calls[0][1];
    onError(new Error('no verified claims'));
    expect(h.toast.error).toHaveBeenCalledWith("Couldn't create flashcards", { message: 'no verified claims' });
  });

  it('says which conversation is being turned into cards', () => {
    h.deck = { mutate: vi.fn(), isPending: true, variables: { conversationId: 'a' } };
    expect(renderedAction().runningFor).toBe('a');
  });
});
