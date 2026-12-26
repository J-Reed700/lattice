import { useCallback, useRef, useState, type ComponentType } from 'react';

import { useQueryClient } from '@tanstack/react-query';
import { MessageSquarePlus, Trash2 } from 'lucide-react';

import { CodeExcerpt } from '@/components/CodeExcerpt';
import { ConfirmDialog } from '@/components/ConfirmDialog';
import { IconButton } from '@/components/ui/IconButton';
import type { ChatPanelProps } from '@/features/chat/components/ChatPanel';
import { usePromoteTangentMutation } from '@/features/chat/hooks/useConversationTangents';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import type { CodeAnchorDto, ConversationTangentDto } from '@/lib/bindings';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import { toast } from '@/stores/toastStore';
import { describeLineRange, quotedLines, shortRevision } from '@/utils/codeRange';

import { TangentConversation } from './TangentConversation';

const STARTERS_NOTE = 'Ask about this passage. You can return to the main conversation whenever you’re ready.';
const CODE_STARTERS_NOTE = 'Ask about these lines. You can return to the code whenever you’re ready.';

/** The lines a tangent on code is about, as they read when it was asked, under the file and where in it they are. */
function CodeStart({ code }: { code: CodeAnchorDto }) {
  return (
    <div>
      <p className="mb-1.5 truncate font-mono text-xs text-text-secondary" title={code.path}>
        {code.path}
        <span className="text-text-muted"> · {describeLineRange(code.startLine, code.lineCount)}{code.revision ? ` · commit ${shortRevision(code.revision)}` : ''}</span>
      </p>
      <CodeExcerpt path={code.path} text={quotedLines(code.excerpt)} startLine={code.startLine} className="max-h-40 overflow-y-auto" />
    </div>
  );
}

export function TangentPanel({ tangent, chat: Chat, onDeleted }: {
  tangent: ConversationTangentDto;
  /** The shared chat, which the tangent shows in place of a composer of its own. */
  chat: ComponentType<ChatPanelProps>;
  onDeleted: () => void;
}) {
  const id = tangent.conversationId;
  const isSending = useConversationsStore((state) => state.inFlightGenerations.has(id));
  const selectConversation = useConversationsStore((state) => state.selectConversation);
  const deleteConversation = useConversationsStore((state) => state.deleteConversation);
  const queryClient = useQueryClient();
  const { mutateAsync: promoteTangent } = usePromoteTangentMutation();
  const [mutating, setMutating] = useState(false);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const mutationPending = useRef(false);
  const refreshTangents = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: conversationKeys.tangents(tangent.parentConversationId) });
  }, [queryClient, tangent.parentConversationId]);

  const finish = async (action: 'promote' | 'delete') => {
    if (mutationPending.current || isSending) return;
    mutationPending.current = true;
    setMutating(true);
    try {
      if (action === 'promote') {
        const created = await promoteTangent(tangent);
        toast.success('Copied tangent to a new conversation', {
          action: { label: 'Open conversation', onClick: () => { void selectConversation(created.id); } },
        });
        return;
      }
      // The shared delete action also cancels listeners and evicts caches.
      // The tangent is mounted here, so its failure is filed under it. The global error is someone else's.
      if (!await deleteConversation(id)) throw new Error(conversationUiStore.getState().scopedErrors.get(id) ?? 'Please try again.');
      queryClient.setQueryData<ConversationTangentDto[]>(conversationKeys.tangents(tangent.parentConversationId), current => current?.filter(item => item.conversationId !== id));
      onDeleted();
    } catch (error) {
      toast.error(action === 'promote' ? "Couldn't copy the tangent to a new conversation" : "Couldn't delete the tangent", { message: error instanceof Error ? error.message : String(error) });
    } finally {
      mutationPending.current = false;
      setMutating(false);
    }
  };

  const requestDelete = () => {
    if (mutationPending.current || isSending) return;
    setConfirmingDelete(true);
  };

  return <>
    <div className="shrink-0 border-b border-border-subtle p-4">
      <p className="mb-2 text-xxs font-medium uppercase tracking-wide text-text-muted">Starting point</p>
      {tangent.code
        ? <CodeStart code={tangent.code} />
        : <blockquote className="max-h-32 overflow-y-auto whitespace-pre-wrap wrap-break-word border-l-2 border-accent pl-3 font-serif text-sm leading-relaxed text-text-secondary">{tangent.selectedText}</blockquote>}
      <div className="mt-3 flex items-center justify-between gap-2">
        <button type="button" onClick={() => void finish('promote')} disabled={isSending || mutating}
          className="inline-flex items-center gap-1.5 rounded px-1 py-1 text-xs text-text-secondary hover:text-accent disabled:opacity-50 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring">
          <MessageSquarePlus className="h-3.5 w-3.5" aria-hidden="true" />Copy to new conversation
        </button>
        <IconButton label="Delete tangent" disabled={isSending || mutating} onClick={requestDelete}><Trash2 /></IconButton>
      </div>
    </div>
    <TangentConversation conversationId={id} inheritedCount={tangent.contextMessageCount} onTurnEnd={refreshTangents}>
      <Chat embedded showErrorBanner autoFocus startersNote={tangent.code ? CODE_STARTERS_NOTE : STARTERS_NOTE} />
    </TangentConversation>
    <ConfirmDialog
      isOpen={confirmingDelete}
      variant="danger"
      title="Delete tangent?"
      message="Delete this tangent and its messages? This can’t be undone."
      confirmLabel="Delete"
      confirmDisabled={isSending}
      onConfirm={() => finish('delete')}
      onCancel={() => setConfirmingDelete(false)}
    />
  </>;
}
