import { useEffect, useMemo, useRef, useState } from 'react';

import { Check, ExternalLink, RefreshCw, TriangleAlert } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Textarea } from '@/components/ui/textarea';
import type * as Wire from '@/lib/bindings';
import { clearDraft, useDraft } from '@/shared/drafts/drafts';
import { ErrorCode } from '@/types/api/errorCodes';

import { useForgeSyncState, useLinkedReview } from './ForgeReviewContext';
import { HostLink } from './HostLink';
import { useDiscussions } from '../../api/discussions';
import { useSetPublishMode, useSubmitForgeReview } from '../../api/forgePublish';
import { useRefreshReview } from '../../api/queries';
import { excerpt } from '../../model/discussions';
import { allowedVerdicts, type SubmitVerdict } from '../../model/forgeLabels';
import { plural } from '../../model/format';
import {
  canBeOnFile,
  describeOutgoing,
  describeSubmit,
  describeTarget,
  hasFailed,
  isIncomplete,
  queuedEntries,
  unplaceable,
  VERDICT_HINTS,
  type PendingEntry,
} from '../../model/publish';
import { KindChip } from '../CommentBody';

export interface SubmitReviewDialogProps {
  review: Wire.GitReviewDto;
  onClose: () => void;
}

/** Where the summary waits while the dialog is closed. */
const summaryKey = (reviewId: string): string => `git-review:submit:${reviewId}`;

const LINK =
  'inline-flex items-center gap-1 rounded-sm text-xs underline-offset-4 hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring';

interface PendingListProps {
  entries: readonly PendingEntry[];
  /** The comments that will go as comments on their files. */
  asFile: readonly string[];
  /** The host takes a comment on a file. */
  canPostAsFile: boolean;
  busy: boolean;
  onLeaveOut: (entry: PendingEntry) => void;
  onToggleAsFile: (entry: PendingEntry) => void;
}

function PendingList({ entries, asFile, canPostAsFile, busy, onLeaveOut, onToggleAsFile }: PendingListProps) {
  if (entries.length === 0) {
    return <p className="text-xs text-text-muted">No comments are waiting. The review will carry only its summary and verdict.</p>;
  }
  return (
    <ul aria-label="Comments that will be published" className="flex max-h-56 flex-col overflow-y-auto rounded-md border border-border-subtle">
      {entries.map((entry) => {
        const { comment } = entry;
        const problem = unplaceable(entry);
        const failed = hasFailed(entry);
        const onFile = asFile.includes(comment.id);
        const offerFile = canPostAsFile && canBeOnFile(entry);
        return (
          <li key={comment.id} className="flex flex-col gap-0.5 border-b border-border-subtle px-2.5 py-1.5 last:border-b-0">
            <p className="flex items-center gap-1.5 text-xs text-text-secondary">
              <KindChip kind={comment.kind} />
              <span className="min-w-0 truncate">{describeTarget(entry)}</span>
            </p>
            <p className="truncate text-ui text-text-primary">{excerpt(comment.body, 120)}</p>
            {(problem || failed) && (
              <p className={`flex flex-wrap items-center gap-x-2 text-xs ${failed && !onFile ? 'text-danger-fg' : 'text-warning-fg'}`}>
                <TriangleAlert aria-hidden="true" className="h-3 w-3 shrink-0" />
                {onFile ? (
                  <span>It will be posted as a comment on the file.</span>
                ) : failed ? (
                  <span>Didn&apos;t go: {comment.publishError ?? 'The host did not take it.'}</span>
                ) : (
                  <span>{problem} It can&apos;t be placed on the host.</span>
                )}
                {offerFile && (
                  <button type="button" disabled={busy} className={`${LINK} text-text-secondary`} onClick={() => onToggleAsFile(entry)}>
                    {onFile ? 'Undo' : 'Post as file comment'}
                  </button>
                )}
                {!onFile && (
                  <button type="button" disabled={busy} className={`${LINK} text-text-secondary`} onClick={() => onLeaveOut(entry)}>
                    Leave out
                  </button>
                )}
              </p>
            )}
          </li>
        );
      })}
    </ul>
  );
}

/**
 * Submit review (design §11.7, §12.11): a summary, a verdict the host allows,
 * and the comments gathered so far with where each will land, then one
 * publish. The list holds only comments you wrote or accepted, never a model's
 * draft you haven't. When the change request has new commits it stops first,
 * since a comment sent to the old lines would land on the wrong ones. When
 * part of it fails it says what went and what didn't, and lists each comment
 * that didn't with the host's reason: Retry sends them again with the rest,
 * unless you leave one out or post it on its file.
 */
export function SubmitReviewDialog({ review, onClose }: SubmitReviewDialogProps) {
  const linked = useLinkedReview();
  const sync = useForgeSyncState();
  const discussions = useDiscussions(review.id);
  const submit = useSubmitForgeReview();
  const setMode = useSetPublishMode();
  const refresh = useRefreshReview();
  const [summary, setSummary] = useDraft(summaryKey(review.id));
  const [verdict, setVerdict] = useState<SubmitVerdict>('comment');
  /** The comments whose lines are gone that the reader chose to post on their files. */
  const [asFile, setAsFile] = useState<string[]>([]);
  /** What the review held when it was sent, so the result can name what posted after the list has moved on. */
  const [sent, setSent] = useState<PendingEntry[] | null>(null);
  const { reset: resetSubmit } = submit;
  const previousSnapshotId = useRef(review.snapshot.id);

  // When the review advances to a new round (from Refresh here or outside),
  // clear any stale CONCURRENT_MODIFICATION error and pre-refresh snapshot list.
  useEffect(() => {
    if (previousSnapshotId.current === review.snapshot.id) return;
    previousSnapshotId.current = review.snapshot.id;
    resetSubmit();
    setSent(null);
  }, [resetSubmit, review.snapshot.id]);

  const waiting = useMemo(() => queuedEntries(discussions.data ?? []), [discussions.data]);
  if (!linked?.capabilities) return null;
  // Read as a property, not destructured: only a property read keeps what the guard above learned of it.
  const capabilities = linked.capabilities;
  const { labels, summary: change } = linked;
  const verdicts = allowedVerdicts(capabilities);
  const outcome = submit.data;
  const entries = sent ?? waiting;
  // Only the change request moving on is a reason to refresh; other refusals (another review in the way, a
  // conflict on the host) are told as they are and leave Submit as it was.
  const headMoved = submit.error?.code === ErrorCode.CONCURRENT_MODIFICATION;
  const moved = sync?.headMoved === true || headMoved;
  const nothing = waiting.length === 0 && summary.trim() === '' && verdict === 'comment';
  const finished = outcome !== undefined && !isIncomplete(outcome);
  const retrying = outcome !== undefined || waiting.some(hasFailed);
  // A comment left out of the review since it was chosen has nothing to be posted as a file comment.
  const fileIds = asFile.filter((id) => waiting.some((entry) => entry.comment.id === id));

  const send = () => {
    setSent(waiting);
    submit.mutate(
      { reviewId: review.id, body: summary, verdict, fileCommentIds: fileIds },
      {
        onSuccess: (done) => {
          // The summary was said: it is not the start of the next review's.
          if (!isIncomplete(done)) clearDraft(summaryKey(review.id));
        },
      },
    );
  };

  const close = () => {
    if (!submit.isPending) onClose();
  };

  const refreshNow = () =>
    refresh.mutate(
      { reviewId: review.id },
      {
        onSuccess: () => {
          resetSubmit();
          setSent(null);
          void sync?.syncNow();
        },
      },
    );

  const toggleAsFile = (entry: PendingEntry) =>
    setAsFile((chosen) =>
      chosen.includes(entry.comment.id) ? chosen.filter((id) => id !== entry.comment.id) : [...chosen, entry.comment.id],
    );

  const failedCount = outcome?.failed.length ?? 0;
  const nameOf = (commentId: string) => {
    const entry = entries.find((candidate) => candidate.comment.id === commentId);
    return entry ? describeTarget(entry) : 'A comment';
  };

  return (
    <Dialog open onOpenChange={(open) => !open && close()}>
      <DialogContent
        className="max-h-[88vh] overflow-y-auto sm:max-w-xl"
        // ⌘↵ sends, wherever in the dialog the reader is.
        onKeyDown={(event) => {
          if (event.key !== 'Enter' || !(event.metaKey || event.ctrlKey) || finished || submit.isPending || moved || nothing) return;
          event.preventDefault();
          send();
        }}
      >
        <DialogHeader>
          <DialogTitle>Submit review</DialogTitle>
          <DialogDescription>
            Publishes your comments as one review of {labels.noun} {change.reference} on {labels.host}. Nothing goes until you submit.
          </DialogDescription>
        </DialogHeader>

        {moved && (
          <div role="alert" className="flex flex-wrap items-center gap-2 rounded-md bg-warning-muted/40 px-3 py-2 text-ui text-text-primary">
            <span className="font-medium">New commits since this round</span>
            <span className="text-xs text-text-secondary">Refresh, then submit: comments would land on the old lines.</span>
            <span className="flex-1" />
            <Button type="button" size="sm" disabled={refresh.isPending} onClick={refreshNow}>
              <RefreshCw aria-hidden="true" className={refresh.isPending ? 'animate-spin' : undefined} />
              {refresh.isPending ? 'Refreshing…' : 'Refresh'}
            </Button>
          </div>
        )}

        {finished ? (
          <div role="status" className="flex flex-col gap-2">
            <p className="flex items-center gap-2 text-ui font-medium text-text-primary">
              <span className="flex h-5 w-5 items-center justify-center rounded-full bg-success-muted text-success-fg">
                <Check aria-hidden="true" className="h-3 w-3" strokeWidth={2.5} />
              </span>
              {describeSubmit(outcome, labels)}
            </p>
            {outcome.verdictError && (
              <p role="alert" className="text-xs text-danger-fg">
                Your verdict didn&apos;t go: {outcome.verdictError}
              </p>
            )}
            {outcome.resolveErrors.length > 0 && (
              <ul className="flex flex-col gap-1 text-xs text-danger-fg">
                {outcome.resolveErrors.map((problem) => (
                  <li key={problem.commentId}>
                    {nameOf(problem.commentId)} posted, but its thread wasn&apos;t resolved: {problem.error}
                  </li>
                ))}
              </ul>
            )}
            {outcome.webUrl && (
              <HostLink href={outcome.webUrl} className={`${LINK} self-start text-text-secondary`}>
                Open on {labels.host}
                <ExternalLink aria-hidden="true" className="h-3 w-3" />
              </HostLink>
            )}
          </div>
        ) : (
          <>
            <Textarea
              label="Summary"
              value={summary}
              rows={3}
              disabled={submit.isPending}
              placeholder="What you made of this change, in a few words. Optional."
              onChange={(event) => setSummary(event.target.value)}
            />
            <fieldset className="flex flex-col gap-1.5" disabled={submit.isPending}>
              <legend className="mb-1 text-xs font-medium text-text-secondary">Verdict</legend>
              <div className="flex flex-wrap gap-x-4 gap-y-1">
                {verdicts.map((option) => (
                  <label key={option} className="flex items-center gap-1.5 text-ui text-text-primary">
                    <input
                      type="radio"
                      name={`verdict-${review.id}`}
                      value={option}
                      checked={verdict === option}
                      onChange={() => setVerdict(option)}
                    />
                    {labels.verdicts[option]}
                  </label>
                ))}
              </div>
              <p className="text-xs text-text-muted">{VERDICT_HINTS[verdict]}</p>
            </fieldset>
            <section aria-label="What will be published" className="flex flex-col gap-1.5">
              <h3 className="text-xs font-medium text-text-secondary">
                {plural(waiting.length, 'comment', 'comments')} will be published
              </h3>
              <p className="text-xs text-text-muted">{describeOutgoing(waiting, labels.verdicts[verdict])}</p>
              <PendingList
                entries={waiting}
                asFile={fileIds}
                canPostAsFile={capabilities.fileComments}
                busy={setMode.isPending || submit.isPending}
                onLeaveOut={(entry) => setMode.mutate({ reviewId: review.id, commentIds: [entry.comment.id], mode: 'local' })}
                onToggleAsFile={toggleAsFile}
              />
              {setMode.error && (
                <p role="alert" className="text-xs text-danger-fg">
                  {setMode.error.message}
                </p>
              )}
              {capabilities.pendingReviews &&
                !labels.privateUntilSent &&
                waiting.some((entry) => entry.discussion.comments[0]?.id !== entry.comment.id) && (
                  <p className="text-xs text-text-muted">Replies post first, one by one, and then the review with the rest.</p>
                )}
            </section>
          </>
        )}

        {submit.isPending && (
          <p role="status" className="text-xs text-text-muted">
            Publishing {plural(entries.length, 'comment', 'comments')}…
          </p>
        )}

        {outcome && isIncomplete(outcome) && (
          <div role="alert" className="flex flex-col gap-1.5 rounded-md border border-danger/40 px-3 py-2">
            <p className="text-ui font-medium text-text-primary">{describeSubmit(outcome, labels)}</p>
            {outcome.summaryError && (
              <p className="text-xs text-danger-fg">Your summary didn&apos;t go: {outcome.summaryError}</p>
            )}
            {failedCount > 0 && <p className="text-xs text-text-secondary">Each comment that didn&apos;t go is listed above, with why.</p>}
            <p className="text-xs text-text-muted">
              {labels.privateUntilSent ? 'What is saved stays saved.' : 'What posted stays posted.'} Retry sends the rest again.
            </p>
          </div>
        )}

        {submit.error && !headMoved && (
          <p role="alert" className="text-xs text-danger-fg">
            {submit.error.message}
          </p>
        )}

        <DialogFooter>
          <Button type="button" variant="outline" disabled={submit.isPending} onClick={close}>
            {finished ? 'Done' : 'Cancel'}
          </Button>
          {!finished && (
            <Button type="button" disabled={submit.isPending || moved || nothing} onClick={send}>
              {submit.isPending ? 'Publishing…' : retrying ? 'Retry' : 'Submit review'}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
