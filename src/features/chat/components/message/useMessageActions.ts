import { useCallback, useContext, useState } from 'react';

import { QueryClientContext } from '@tanstack/react-query';

import { useActiveModels } from '@/features/model/hooks/useActiveModels';
import { useCloudModelCatalogs } from '@/features/model/hooks/useCloudModels';
import { useDownloadedModels } from '@/features/model/hooks/useDownloadedModels';
import { useSettingsQuery } from '@/features/settings/hooks/useSettingsQuery';
import type { ChatModelChoice } from '@/lib/bindings';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import type { GenerationOutcome } from '@/shared/conversations/conversationsStore.types';
import { toast } from '@/stores/toastStore';
import type { ConversationMessage, DisplayMessage } from '@/types/conversation';
import {
  buildChatModelOptions,
  isUnavailableChatModel,
  resolveEffectiveChatOption,
  sameModelRef,
} from '@/utils/chatModelSelection';
import { createDefaultConversationTitle } from '@/utils/conversationTitles';
import { plainTextOf } from '@/utils/replyPieces';

/**
 * What to say about a regenerate that failed.
 *
 * A cancelled turn is not a failure and never reaches here — only `'failed'`
 * hands the question back through the composer, so only `'failed'` may say so.
 */
const DEFAULT_CHOICE: ChatModelChoice = { kind: 'default' };

function regenerateFailureMessage(
  outcome: Exclude<GenerationOutcome, 'answered' | 'cancelled'>,
  restoredInThread = false
): string {
  if (outcome === 'busy') return 'This conversation is still answering.';
  if (restoredInThread) return 'Your question stayed in the thread. Check the error below it to try again.';
  return 'Your question is back in the composer.';
}

/** What a message's actions do, and whether it is being edited: copy, reference, delete, regenerate, branch and edit. */
export function useMessageActions({
  message,
  messageId,
  conversationId,
  conversationSpaceId,
  previousMessageId,
  activeConversationId,
  isMessageBookmarked,
  normalizedMarkdownContent,
}: {
  message: DisplayMessage;
  messageId: string | undefined;
  conversationId: string | undefined;
  conversationSpaceId: string | null;
  previousMessageId: string | undefined;
  activeConversationId: string | null;
  isMessageBookmarked: boolean;
  normalizedMarkdownContent: string;
}) {
  const queryClient = useContext(QueryClientContext);
  const [isEditing, setIsEditing] = useState(false);
  const [isDeleteDialogOpen, setIsDeleteDialogOpen] = useState(false);
  const bookmarkMessage = useConversationsStore((s) => s.bookmarkMessage);
  const unbookmarkMessage = useConversationsStore((s) => s.unbookmarkMessage);
  const deleteMessage = useConversationsStore((s) => s.deleteMessage);
  const regenerateResponse = useConversationsStore((s) => s.regenerateResponse);
  const truncateAfter = useConversationsStore((s) => s.truncateAfter);
  const forkConversation = useConversationsStore((s) => s.forkConversation);
  const sendMessage = useConversationsStore((s) => s.sendMessage);
  const createConversation = useConversationsStore((s) => s.createConversation);
  const setConversationModelChoice = useConversationsStore((s) => s.setConversationModelChoice);
  const conversationMessages = useConversationsStore(
    (s) => s.conversations.find((conversation) => conversation.id === conversationId)?.messages
  );
  const modelChoice = useConversationsStore(
    (s) => s.conversations.find((conversation) => conversation.id === conversationId)?.modelChoice
  );

  const isFailedUserInThread = useCallback(
    (targetId: string) => {
      const latest =
        queryClient?.getQueryData<ConversationMessage[]>(conversationKeys.messages(targetId)) ??
        conversationMessages;
      const last = latest?.[latest.length - 1];
      return last?.role === 'user' && last.status === 'failed';
    },
    [conversationMessages, queryClient]
  );

  const { downloadedModels } = useDownloadedModels();
  const { activeModels } = useActiveModels();
  const { catalogs } = useCloudModelCatalogs(false);
  const { data: settings } = useSettingsQuery();

  const handleCopy = async () => {
    await navigator.clipboard.writeText(normalizedMarkdownContent);
  };

  const handleBookmarkToggle = async () => {
    if (!activeConversationId || !messageId) return;

    if (isMessageBookmarked) {
      await unbookmarkMessage(activeConversationId, messageId);
      return;
    }

    const compact = plainTextOf(message).replace(/\s+/g, ' ').trim();
    const title = compact.length > 80 ? `${compact.slice(0, 80)}...` : compact;
    if (!(await bookmarkMessage(activeConversationId, messageId, title || null, null))) return;
    // Say where it went and what it is for; a silent save teaches nothing.
    toast.success('Saved', { message: 'Lattice will use this in future answers.' });
  };

  const handleRegenerate = useCallback(async () => {
    if (!conversationId) return;
    const outcome = await regenerateResponse(conversationId);
    if (outcome === 'answered' || outcome === 'cancelled') return;
    // Only put-back failures copy text into the composer; when the failed
    // bubble remained in the thread, point the reader there instead.
    toast.error("Couldn't regenerate", {
      message: regenerateFailureMessage(outcome, isFailedUserInThread(conversationId)),
    });
  }, [conversationId, isFailedUserInThread, regenerateResponse]);

  /**
   * Answer this question again with another model, once. Nothing is switched:
   * the chat keeps its own model and Settings keeps the default, so there is
   * nothing to switch back. A good answer can become the chat's model in one
   * click.
   */
  const handleTryWithModel = useCallback(
    async (modelId: string, modelLabel: string) => {
      if (!conversationId) return;
      const option = buildChatModelOptions(settings?.llm, downloadedModels, catalogs, activeModels).find((o) => o.id === modelId);
      if (!option) {
        toast.error("Couldn't regenerate", {
          message: `${modelLabel} is no longer available. Pick another model.`,
        });
        return;
      }

      const outcome = await regenerateResponse(conversationId, { model: option.ref });
      if (outcome === 'cancelled') {
        // You stopped it. That is not an error, and it is not an answer.
        toast.info(`Stopped ${modelLabel}`, {
          message: "You stopped the answer. This chat's model is unchanged.",
        });
        return;
      }
      if (outcome !== 'answered') {
        toast.error("Couldn't regenerate", {
          message: regenerateFailureMessage(outcome, isFailedUserInThread(conversationId)),
        });
        return;
      }

      // Offer to keep it only when it is not what this chat already uses.
      const current = resolveEffectiveChatOption(modelChoice ?? DEFAULT_CHOICE, settings?.llm, downloadedModels, catalogs, activeModels);
      const isChatsModel = current !== null && !isUnavailableChatModel(current) && sameModelRef(current.ref, option.ref);
      toast.success(
        `Answered with ${modelLabel}`,
        isChatsModel
          ? undefined
          : {
              action: {
                label: `Use ${modelLabel} for this chat`,
                onClick: () => {
                  void setConversationModelChoice(conversationId, { kind: 'explicit', model: option.ref })
                    .then(() => toast.success(`This chat now uses ${modelLabel}`))
                    .catch((error: unknown) =>
                      toast.error("Couldn't change this chat's model", {
                        message: error instanceof Error ? error.message : String(error),
                      })
                    );
                },
              },
            }
      );
    },
    [conversationId, downloadedModels, catalogs, activeModels, isFailedUserInThread, modelChoice, regenerateResponse, setConversationModelChoice, settings?.llm]
  );

  const handleBranch = useCallback(async () => {
    if (!conversationId || !messageId) return;
    const newId = await forkConversation(conversationId, messageId);
    if (newId) {
      toast.success('Branched', { message: "You're in the new conversation." });
    }
  }, [conversationId, messageId, forkConversation]);

  const handleEditSend = useCallback(
    async (value: string) => {
      if (!conversationId || !messageId) return;
      setIsEditing(false);
      const truncated = await truncateAfter(conversationId, messageId, true);
      if (!truncated) return;
      await sendMessage(value, conversationId);
    },
    [conversationId, messageId, truncateAfter, sendMessage]
  );

  const handleEditSendAsBranch = useCallback(
    async (value: string) => {
      if (!conversationId) return;
      setIsEditing(false);
      // No previous message means this is the first turn: a fork of nothing is
      // a new conversation, so make one rather than copying the whole thread.
      // Either way the branch stays in this conversation's space. A fork copies
      // it; a new conversation would otherwise take whatever the sidebar has
      // selected, and the branch would then search a different library.
      const branchId = previousMessageId
        ? await forkConversation(conversationId, previousMessageId)
        : await createConversation(createDefaultConversationTitle(), conversationSpaceId);
      if (!branchId) return;
      await sendMessage(value, branchId);
      toast.success('Branched', { message: "You're in the new conversation." });
    },
    [conversationId, conversationSpaceId, previousMessageId, forkConversation, createConversation, sendMessage]
  );

  const requestDeleteMessage = useCallback(() => {
    if (!messageId || !('conversationId' in message)) return;
    setIsDeleteDialogOpen(true);
  }, [message, messageId]);

  const cancelDeleteMessage = useCallback(() => {
    setIsDeleteDialogOpen(false);
  }, []);

  const confirmDeleteMessage = useCallback(async () => {
    if (!messageId || !('conversationId' in message)) return;
    await deleteMessage(message.conversationId, messageId);
  }, [deleteMessage, message, messageId]);

  return {
    isEditing,
    setIsEditing,
    isDeleteDialogOpen,
    modelChoice: modelChoice ?? DEFAULT_CHOICE,
    handleCopy,
    handleBookmarkToggle,
    handleRegenerate,
    handleTryWithModel,
    handleBranch,
    handleEditSend,
    handleEditSendAsBranch,
    requestDeleteMessage,
    cancelDeleteMessage,
    confirmDeleteMessage,
  };
}
