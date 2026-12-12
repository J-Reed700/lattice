import { useCallback, useMemo, useRef, useState } from 'react';

import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import type * as Wire from '@/lib/bindings';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import { conversationDraftKey, readDraft, setDraft } from '@/shared/drafts/drafts';
import { toast } from '@/stores/toastStore';

import { useHandoffTracker } from './useHandoffTracker';
import { useComposeAiPass, useComposeHandoff, useMarkSent } from '../api/chat';
import { selectionOf, type AskFocus } from '../model/chatFocus';
import { withHandoff, withPending, type HandoffScope, type PendingHandoff } from '../model/handoff';
import { useReviewViewStore } from '../stores/reviewViewStore';

import type { ReviewChatActions } from './useReviewChatActions';
import type { ReviewThreads } from './useReviewThread';

export interface UseReviewChatOptions {
  review: Wire.GitReviewDto | undefined;
  /** The filter in force: "Review with AI" covers the files it shows. */
  filter: Wire.FilterDto;
  threads: ReviewThreads;
}

const message = (cause: unknown) => (cause instanceof Error ? cause.message : String(cause));

/**
 * What the page does with its chat (design §10.8, §10.9): sends the comments
 * into the composer and notes them sent when the message goes, starts the AI
 * pass, and answers the strip's ask. The chat column itself only shows the
 * thread; everything that composes or sends lives here, so the controls that
 * trigger it (the review menu, the toolbar, a discussion) need no chat of their own.
 */
export function useReviewChat({ review, filter, threads }: UseReviewChatOptions): {
  actions: ReviewChatActions;
  /** Counts up each time the composer should take focus; the chat column acts on a change. */
  focusRequest: number;
} {
  const reviewId = review?.id ?? null;
  const sendMessage = useConversationsStore((state) => state.sendMessage);
  const { mutateAsync: composeHandoff, isPending: composingHandoff } = useComposeHandoff();
  const { mutateAsync: composeAiPass, isPending: composingPass } = useComposeAiPass();
  const { mutate: markSent } = useMarkSent();
  // Each handoff waits for its own message: a second placed before the first went must not make it forgotten.
  const [pending, setPending] = useState<PendingHandoff[]>([]);
  const preparingPass = useRef(false);
  const [focusRequest, setFocusRequest] = useState(0);
  const { ensureActive } = threads;

  useHandoffTracker(pending, (sent) => {
    setPending((waiting) => waiting.filter((item) => item !== sent));
    if (reviewId === null) return;
    markSent(
      { reviewId, commentIds: sent.commentIds },
      { onError: (error) => toast.error("Couldn't mark the comments as sent", { message: error.message }) },
    );
  });

  const sendToChat = useCallback(
    async (scope: HandoffScope) => {
      if (reviewId === null) return;
      let handoff: Wire.HandoffDto;
      try {
        handoff = await composeHandoff({ reviewId, scope });
      } catch (cause) {
        toast.error("Couldn't prepare the comments", { message: message(cause) });
        return;
      }
      if (handoff.commentIds.length === 0 || handoff.text.trim() === '') {
        toast.info('No comments to send', {
          message: scope === 'unsent' ? 'Every comment has already gone to a chat.' : 'This review has no comments yet.',
        });
        return;
      }
      useReviewViewStore.getState().setChatOpen(true);
      const conversationId = await ensureActive();
      if (conversationId === null) {
        toast.error("Couldn't open a chat for this review");
        return;
      }
      // The reader's own words stay; the handoff joins them, so nothing typed is lost.
      const key = conversationDraftKey(conversationId);
      setDraft(key, withHandoff(readDraft(key), handoff.text));
      setPending((waiting) =>
        withPending(waiting, { conversationId, text: handoff.text, commentIds: handoff.commentIds, since: Date.now() }),
      );
      setFocusRequest((count) => count + 1);
    },
    [composeHandoff, ensureActive, reviewId],
  );

  const reviewWithAi = useCallback(async () => {
    // A second request while the first is being prepared would only duplicate it.
    if (reviewId === null || preparingPass.current) return;
    preparingPass.current = true;
    try {
      let text: string;
      try {
        text = await composeAiPass({ reviewId, filter });
      } catch (cause) {
        toast.error("Couldn't prepare the review", { message: message(cause) });
        return;
      }
      const conversationId = await ensureActive();
      if (conversationId === null) {
        toast.error("Couldn't open a chat for this review");
        return;
      }
      // The chat opens once there is something to show in it, not before the review could be prepared.
      useReviewViewStore.getState().setChatOpen(true);
      // A second turn on a thread that is answering would be refused; say so rather than drop it.
      if (conversationUiStore.getState().inFlightGenerations.has(conversationId)) {
        toast.info('The chat is still answering', { message: 'Ask for the review again when it has finished.' });
        return;
      }
      // The chat shows the turn, its drafts as they are written, and any failure.
      void sendMessage(text, conversationId);
    } finally {
      preparingPass.current = false;
    }
  }, [composeAiPass, ensureActive, filter, reviewId, sendMessage]);

  const askChat = useCallback((focus: AskFocus) => {
    const view = useReviewViewStore.getState();
    view.setFocusedPath(focus.path);
    view.setSelection(selectionOf(focus));
    view.setChatOpen(true);
    setFocusRequest((count) => count + 1);
  }, []);

  const actions = useMemo<ReviewChatActions>(
    () => ({ sendToChat, reviewWithAi, askChat, busy: composingHandoff || composingPass }),
    [askChat, composingHandoff, composingPass, reviewWithAi, sendToChat],
  );
  return { actions, focusRequest };
}
