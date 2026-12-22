import { ChatView } from '@/features/chat';
import { useGenerateConversationFlashcardDeck } from '@/features/learning/recall/flashcards/useFlashcards';
import { toast } from '@/stores/toastStore';

/**
 * Chat with the one action it borrows from Learning. Learning is built on Chat,
 * so Chat cannot import it; this page sits above both and passes the action in.
 */
export function ChatPage() {
  const deck = useGenerateConversationFlashcardDeck();
  return (
    <ChatView
      createFlashcards={{
        runningFor: deck.isPending ? deck.variables.conversationId : null,
        run: ({ id, title }) => deck.mutate(
          { conversationId: id, title: `${title} · Verified claims` },
          { onError: (error) => toast.error("Couldn't create flashcards", { message: error.message }) },
        ),
      }}
    />
  );
}
