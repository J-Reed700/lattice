import type { FormEvent, KeyboardEvent } from 'react';

import { Button } from '@/components/ui/button';
import { useDraft } from '@/shared/drafts/drafts';

import { useLinkedReview } from './ForgeReviewContext';
import { usePostTimelineComment } from '../../api/forgePublish';

const FIELD =
  'w-full resize-y rounded-md border border-border-default bg-surface px-2 py-1.5 text-ui text-text-primary placeholder:text-text-muted focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-60';

/**
 * A comment on the change request as a whole (design §11.7, §12.11), at the
 * end of its conversation. It posts at once: it belongs to no line, so there
 * is no review to gather it into. Offered only where the host can be written to.
 */
export function TimelineComposer({ reviewId }: { reviewId: string }) {
  const linked = useLinkedReview();
  const post = usePostTimelineComment();
  const [body, setBody] = useDraft(`git-review:timeline:${reviewId}`);
  if (!linked?.capabilities || linked.capabilities.readOnly) return null;

  const submit = () => {
    if (body.trim() === '' || post.isPending) return;
    post.mutate({ reviewId, body }, { onSuccess: () => setBody('') });
  };
  const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === 'Enter' && (event.metaKey || event.ctrlKey)) {
      event.preventDefault();
      submit();
    }
  };

  return (
    <form
      aria-label={`Comment on this ${linked.labels.noun}`}
      className="flex flex-col gap-1.5 px-3 pb-3 pt-1"
      onSubmit={(event: FormEvent) => {
        event.preventDefault();
        submit();
      }}
    >
      <textarea
        aria-label={`Comment on this ${linked.labels.noun}`}
        rows={3}
        value={body}
        disabled={post.isPending}
        placeholder={`Comment on this ${linked.labels.noun}…`}
        className={FIELD}
        onChange={(event) => setBody(event.target.value)}
        onKeyDown={onKeyDown}
      />
      {post.error && (
        <p role="alert" className="text-xs text-danger-fg">
          {post.error.message}
        </p>
      )}
      <Button type="submit" size="sm" className="self-end" disabled={post.isPending || body.trim() === ''}>
        {post.isPending ? 'Posting…' : 'Comment'}
      </Button>
    </form>
  );
}
