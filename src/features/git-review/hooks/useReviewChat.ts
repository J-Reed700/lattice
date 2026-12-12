import { useCallback, useMemo, useRef, useState } from 'react';

import { useQueryClient } from '@tanstack/react-query';

import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { isJobFinished, useJobStatus } from '@/features/jobs/api';
import type * as Wire from '@/lib/bindings';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import { conversationDraftKey, readDraft, setDraft } from '@/shared/drafts/drafts';
import { toast } from '@/stores/toastStore';

import { useHandoffTracker } from './useHandoffTracker';
import { useComposeAiPass, useComposeHandoff, useMarkSent } from '../api/chat';
import { discussionKeys } from '../api/discussions';
import { PASS_JOB_KIND, useCancelAiPass, useStartAiPass } from '../api/pass';
import { gitReviewKeys } from '../api/queries';
import { selectionOf, type AskFocus } from '../model/chatFocus';
import { withHandoff, type HandoffScope, type PendingHandoff } from '../model/handoff';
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
 * review, and answers the strip's ask. The chat column itself only shows the
 * thread; everything that composes or sends lives here, so the controls that
 * trigger it (the review menu, the toolbar, a discussion) need no chat of their own.
 *
 * A review with AI of a change that fits one turn is a message in the chat. One
 * that does not is read by a background pass, which the backend starts: its
 * drafts come into the columns as they are written, and this hook says when it
 * has ended and how.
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
  const { mutateAsync: startAiPass, isPending: startingPass } = useStartAiPass();
  const { mutate: cancelAiPass } = useCancelAiPass();
  const { mutate: markSent } = useMarkSent();
  const client = useQueryClient();
  /** The background reviews this page started and has not seen end: how one ended is for this page to say. */
  const passes = useRef(new Set<string>());
  const [pending, setPending] = useState<PendingHandoff | null>(null);
  const [focusRequest, setFocusRequest] = useState(0);
  const { ensureActive } = threads;

  useHandoffTracker(pending, (sent) => {
    setPending(null);
    if (reviewId === null) return;
    markSent(
      { reviewId, commentIds: sent.commentIds },
      { onError: (error) => toast.error("Couldn't mark the comments as sent", { message: error.message }) },
    );
  });

  useJobStatus((job) => {
    if (job.kind !== PASS_JOB_KIND || !passes.current.has(job.id) || !isJobFinished(job)) return;
    passes.current.delete(job.id);
    if (reviewId !== null) {
      // The drafts told the columns one by one; the counts in the review's own record are read again once.
      void Promise.all(
        [discussionKeys.of(reviewId), gitReviewKeys.review(reviewId), gitReviewKeys.reviewLists].map((queryKey) =>
          client.invalidateQueries({ queryKey }),
        ),
      );
    }
    if (job.status === 'completed') {
      toast.success('Review with AI finished', { message: job.progressMessage });
    } else if (job.status !== 'cancelled') {
      toast.error('Review with AI stopped', { message: job.error ?? job.progressMessage });
    }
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
      setPending({ conversationId, text: handoff.text, commentIds: handoff.commentIds, since: Date.now() });
      setFocusRequest((count) => count + 1);
    },
    [composeHandoff, ensureActive, reviewId],
  );

  const reviewWithAi = useCallback(async () => {
    if (reviewId === null) return;
    useReviewViewStore.getState().setChatOpen(true);
    // The chat comes first: a background review writes its drafts for it.
    const conversationId = await ensureActive();
    if (conversationId === null) {
      toast.error("Couldn't open a chat for this review");
      return;
    }
    let text: string;
    try {
      const started = await startAiPass({ reviewId, filter, conversationId });
      if (started.mode === 'job' && started.jobId !== null) {
        const jobId = started.jobId;
        passes.current.add(jobId);
        const files = started.files === 1 ? '1 file' : `${started.files} files`;
        const left = started.notCovered > 0 ? ` ${started.notCovered} more are binary, generated or past the limit, and are not read.` : '';
        toast.info(`Reading ${files} with AI`, {
          message: `The change is too large for one chat turn, so it is read in the background. Drafts appear in the columns as they are written.${left}`,
          duration: 8000,
          action: {
            label: 'Cancel',
            onClick: () =>
              cancelAiPass(jobId, { onError: (error) => toast.error("Couldn't cancel the review", { message: error.message }) }),
          },
        });
        return;
      }
      text = await composeAiPass({ reviewId, filter });
    } catch (cause) {
      toast.error("Couldn't prepare the review", { message: message(cause) });
      return;
    }
    // A second turn on a thread that is answering would be refused; say so rather than drop it.
    if (conversationUiStore.getState().inFlightGenerations.has(conversationId)) {
      toast.info('The chat is still answering', { message: 'Ask for the review again when it has finished.' });
      return;
    }
    // The chat shows the turn, its drafts as they are written, and any failure.
    void sendMessage(text, conversationId);
  }, [cancelAiPass, composeAiPass, ensureActive, filter, reviewId, sendMessage, startAiPass]);

  const askChat = useCallback((focus: AskFocus) => {
    const view = useReviewViewStore.getState();
    view.setFocusedPath(focus.path);
    view.setSelection(selectionOf(focus));
    view.setChatOpen(true);
    setFocusRequest((count) => count + 1);
  }, []);

  const actions = useMemo<ReviewChatActions>(
    () => ({ sendToChat, reviewWithAi, askChat, busy: composingHandoff || composingPass || startingPass }),
    [askChat, composingHandoff, composingPass, reviewWithAi, sendToChat, startingPass],
  );
  return { actions, focusRequest };
}
