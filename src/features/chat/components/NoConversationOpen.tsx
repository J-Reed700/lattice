import { MessageCircle } from 'lucide-react';

import { EmptyState } from '@/components/EmptyState/EmptyState';

/** What the chat shows with no conversation open: a way to start one. */
export function NoConversationOpen({
  hasConversations,
  isCreatingConversation,
  onCreate,
}: {
  /** Whether the list beside this has any to pick from. */
  hasConversations: boolean;
  isCreatingConversation: boolean;
  onCreate: () => Promise<void>;
}) {
  return (
    <div className="flex h-full min-h-0 min-w-0 flex-1 items-center justify-center bg-bg">
      <EmptyState
        icon={<MessageCircle strokeWidth={1.6} />}
        title="No conversation open."
        description={hasConversations
          ? 'Pick one from the list, or start a new one and ask your library a question.'
          : 'Start one and ask your library a question.'}
        asPageHeading
        action={{
          label: 'New conversation',
          ariaLabel: 'Create new conversation',
          shortcut: '⌘N',
          disabled: isCreatingConversation,
          onClick: () => { void onCreate(); },
        }}
      />
    </div>
  );
}
