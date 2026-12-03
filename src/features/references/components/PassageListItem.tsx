import { ArrowUpRight, Copy, Quote, Trash2 } from 'lucide-react';

import { IconButton } from '@/components/ui/IconButton';
import { formatInboxTime, InboxRow } from '@/features/references/components/InboxRow';
import { PASSAGE_ORIGIN, passagePreview, passageTitle } from '@/features/references/model/inboxItems';
import type { PassageReferenceDto } from '@/types/api/references';

interface PassageListItemProps {
  passage: PassageReferenceDto;
  isActive: boolean;
  onSelect: () => void;
  onOpenSource: () => void;
  onCopy: () => void;
  onDelete: () => void;
}

/** Single saved-passage row in the References inbox. */
export function PassageListItem({
  passage,
  isActive,
  onSelect,
  onOpenSource,
  onCopy,
  onDelete,
}: PassageListItemProps) {
  const displayTitle = passageTitle(passage);
  const preview = passagePreview(passage);
  // Say it once: when the row's title is already the file name, the meta line
  // does not repeat it.
  const place = passage.locator?.trim() || (displayTitle === passage.fileName ? '' : passage.fileName);
  const metaLine = [PASSAGE_ORIGIN, place, formatInboxTime(passage.createdAt)]
    .filter(Boolean)
    .join(' · ');

  return (
    <InboxRow
      icon={
        <Quote
          className={`h-3 w-3 shrink-0 ${isActive ? 'text-accent' : 'text-text-muted'}`}
          strokeWidth={1.75}
          aria-hidden="true"
        />
      }
      title={displayTitle}
      titleClassName={`text-text-primary${isActive ? ' font-semibold' : ' font-medium'}`}
      metaLine={metaLine}
      preview={preview}
      isActive={isActive}
      onSelect={onSelect}
      renderActions={(showActions) => (
        <>
          <IconButton label="Open source" tabIndex={showActions ? 0 : -1} onClick={onOpenSource}>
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
