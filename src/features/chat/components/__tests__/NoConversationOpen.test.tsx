import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { NoConversationOpen } from '@/features/chat/components/NoConversationOpen';

describe('NoConversationOpen', () => {
  it('starts a conversation, and waits while one starts', () => {
    const onCreate = vi.fn().mockResolvedValue(undefined);
    const { rerender } = render(<NoConversationOpen hasConversations isCreatingConversation={false} onCreate={onCreate} />);
    expect(screen.getByText('No conversation open.')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Create new conversation' }));
    expect(onCreate).toHaveBeenCalled();
    rerender(<NoConversationOpen hasConversations isCreatingConversation onCreate={onCreate} />);
    expect(screen.getByRole('button', { name: 'Create new conversation' })).toBeDisabled();
  });

  it('points at the list only when there is something in it', () => {
    const onCreate = vi.fn().mockResolvedValue(undefined);
    const { rerender } = render(<NoConversationOpen hasConversations isCreatingConversation={false} onCreate={onCreate} />);
    expect(screen.getByText(/Pick one from the list/)).toBeInTheDocument();
    rerender(<NoConversationOpen hasConversations={false} isCreatingConversation={false} onCreate={onCreate} />);
    expect(screen.queryByText(/Pick one from the list/)).toBeNull();
    expect(screen.getByText('Start one and ask your library a question.')).toBeInTheDocument();
  });
});
