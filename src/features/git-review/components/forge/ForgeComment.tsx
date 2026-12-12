import { useMemo } from 'react';

import { ExternalLink } from 'lucide-react';

import type * as Wire from '@/lib/bindings';

import { ForgeAvatar } from './ForgeAvatar';
import { useLinkedReview } from './ForgeReviewContext';
import { authorLabel } from '../../model/discussions';
import { displayName } from '../../model/forge';
import { forgeLabels } from '../../model/forgeLabels';
import { prepareMarkdown } from '../../model/forgeMarkdown';
import { whenAgo } from '../../model/format';
import { CommentBody } from '../CommentBody';

/**
 * One comment someone wrote on the code host (design §12.11): their picture
 * or initials, their name, when, a link to it there, and its words with the
 * change it suggests. It is read-only: the host owns it, and the next sync
 * brings whatever became of it.
 */
export function ForgeComment({ comment }: { comment: Wire.CommentDto }) {
  const linked = useLinkedReview();
  const words = linked?.labels ?? forgeLabels(null);
  const webUrl = linked?.changeRequest?.webUrl ?? null;
  const { forgeAuthor: author } = comment;
  // Forge text is untrusted: its pictures become links, and its links are checked.
  const body = useMemo(() => prepareMarkdown(comment.body, webUrl, 'links').text, [comment.body, webUrl]);
  return (
    <div data-comment={comment.id} className="flex flex-col gap-1">
      <p className="flex min-w-0 items-center gap-1.5 text-xs text-text-secondary">
        {author && <ForgeAvatar user={author} />}
        <span className="min-w-0 truncate font-medium text-text-primary">{author ? displayName(author) : authorLabel(comment.author)}</span>
        {author?.name && <span className="min-w-0 truncate text-text-muted">@{author.login}</span>}
        <span className="shrink-0 text-text-muted">
          {whenAgo(comment.createdAt)}
          {comment.editedAt !== null && ' · edited'}
        </span>
        {comment.forgeUrl && (
          <a
            href={comment.forgeUrl}
            target="_blank"
            rel="noopener noreferrer"
            className="ml-auto inline-flex shrink-0 items-center gap-1 rounded-sm text-text-secondary underline-offset-4 hover:text-text-primary hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          >
            on {words.host}
            <ExternalLink aria-hidden="true" className="h-3 w-3" />
          </a>
        )}
      </p>
      <CommentBody body={body} suggestion={comment.suggestion} />
    </div>
  );
}
