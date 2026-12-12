import { useMemo } from 'react';

import { ExternalLink, GitCommitVertical, MessageSquare } from 'lucide-react';

import { ForgeAvatar } from './ForgeAvatar';
import { describeEvent, displayName, oldestFirst, reviewVerb, type TimelineItem } from '../../model/forge';
import { prepareMarkdown } from '../../model/forgeMarkdown';
import { whenAgo } from '../../model/format';
import { CommentBody } from '../CommentBody';

import type { ForgeLabels } from '../../model/forgeLabels';

type Comment = Extract<TimelineItem, { kind: 'comment' }>;
type Review = Extract<TimelineItem, { kind: 'review' }>;

export interface ForgeTimelineProps {
  items: readonly TimelineItem[];
  /** The host held more than Lattice reads, so the newest entries are missing. */
  truncated?: boolean;
  labels: ForgeLabels;
  /** The change request's address, which relative links in a comment resolve against. */
  webUrl: string;
}

function TimelineComment({ item, webUrl, labels }: { item: Comment | Review; webUrl: string; labels: ForgeLabels }) {
  const body = useMemo(() => prepareMarkdown(item.bodyMd, webUrl, 'links').text, [item.bodyMd, webUrl]);
  const link = item.kind === 'comment' ? item.webUrl : null;
  const heading = item.kind === 'review' ? reviewVerb(item.verdict) : null;
  return (
    <li className="flex flex-col gap-1">
      <p className="flex min-w-0 items-center gap-1.5 text-xs text-text-secondary">
        <ForgeAvatar user={item.author} />
        <span className="min-w-0 truncate font-medium text-text-primary">{displayName(item.author)}</span>
        {heading && <span>{heading}</span>}
        <span className="shrink-0 text-text-muted">{whenAgo(item.at)}</span>
        {link && (
          <a
            href={link}
            target="_blank"
            rel="noopener noreferrer"
            aria-label={`Open the comment on ${labels.host}`}
            className="ml-auto rounded-sm text-text-muted hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          >
            <ExternalLink aria-hidden="true" className="h-3 w-3" />
          </a>
        )}
      </p>
      {body !== '' && <CommentBody body={body} suggestion={null} />}
    </li>
  );
}

/**
 * The conversation, oldest first (design §12.11): comments, review verdicts
 * with their summaries, commits pushed and changes of state. What the host
 * says happened, as it says it.
 */
export function ForgeTimeline({ items, truncated = false, labels, webUrl }: ForgeTimelineProps) {
  const ordered = useMemo(() => oldestFirst(items), [items]);
  if (ordered.length === 0) return <p className="px-3 py-2 text-xs text-text-muted">Nothing has been said here yet.</p>;
  return (
    <>
      <ol aria-label="Conversation" className="flex flex-col gap-3 px-3 py-2">
        {ordered.map((item, at) => {
          if (item.kind === 'comment' || (item.kind === 'review' && item.bodyMd.trim() !== '')) {
            return <TimelineComment key={`${item.kind}-${item.at}-${at}`} item={item} webUrl={webUrl} labels={labels} />;
          }
          return (
            <li key={`${item.kind}-${item.at}-${at}`} className="flex items-center gap-1.5 text-xs text-text-muted">
              {item.kind === 'commits' ? (
                <GitCommitVertical aria-hidden="true" className="h-3.5 w-3.5" />
              ) : (
                <MessageSquare aria-hidden="true" className="h-3.5 w-3.5" />
              )}
              <span className="min-w-0 truncate">{describeEvent(item, labels)}</span>
              <span className="shrink-0">· {whenAgo(item.at)}</span>
            </li>
          );
        })}
      </ol>
      {truncated && (
        <p className="px-3 pb-2 text-xs text-text-muted">
          The conversation is longer than Lattice reads. The newest entries are on {labels.host}.
        </p>
      )}
    </>
  );
}
