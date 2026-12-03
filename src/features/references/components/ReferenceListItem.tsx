import { ArrowUpRight, Bookmark, Check, Copy, Trash2 } from 'lucide-react';

import { IconButton } from '@/components/ui/IconButton';
import { formatInboxTime, InboxRow } from '@/features/references/components/InboxRow';
import { bookmarkOrigin, bookmarkPreview, bookmarkTitle } from '@/features/references/model/inboxItems';
import type { ConversationMessageBookmarkDto } from '@/types';

interface ReferenceListItemProps {
  bookmark: ConversationMessageBookmarkDto;
  isActive: boolean;
  isCaptured: boolean;
  isJournalOrigin: boolean;
  onSelect: () => void;
  onOpenInOrigin: () => void;
  onCopy: () => void;
  onDelete: () => void;
}

/** Single saved-reference row in the References inbox. */
export function ReferenceListItem({
  bookmark,
  isActive,
  isCaptured,
  isJournalOrigin,
  onSelect,
  onOpenInOrigin,
  onCopy,
  onDelete,
}: ReferenceListItemProps) {
  const originLabel = bookmarkOrigin(isJournalOrigin);
  const { title: displayTitle, hasTitle } = bookmarkTitle(bookmark);
  const preview = bookmarkPreview(bookmark);
  const metaLine = [originLabel, formatInboxTime(bookmark.createdAt)].filter(Boolean).join(' · ');

  return (
    <InboxRow
      icon={
        isCaptured ? (
          <Check
            className="h-3 w-3 shrink-0 text-accent"
            strokeWidth={2}
            aria-label="Captured"
          />
        ) : (
          <Bookmark
            className={`h-3 w-3 shrink-0 ${isActive ? 'text-accent' : 'text-text-muted'}`}
            strokeWidth={1.75}
            aria-hidden="true"
          />
        )
      }
      title={displayTitle}
      titleClassName={
        hasTitle
          ? `text-text-primary${isActive ? ' font-semibold' : ' font-medium'}`
          : 'italic text-text-muted'
      }
      metaLine={metaLine}
      preview={preview}
      isActive={isActive}
      onSelect={onSelect}
      renderActions={(showActions) => (
        <>
          <IconButton label="Open in origin" tabIndex={showActions ? 0 : -1} onClick={onOpenInOrigin}>
            <ArrowUpRight />
          </IconButton>
          <IconButton label="Copy reference" tabIndex={showActions ? 0 : -1} onClick={onCopy}>
            <Copy />
          </IconButton>
          <IconButton
            label="Delete reference"
            tabIndex={showActions ? 0 : -1}
            className="hover:text-danger-fg"
            onClick={onDelete}
          >
            <Trash2 />
          </IconButton>
        </>
      )}
    />
  );
}
