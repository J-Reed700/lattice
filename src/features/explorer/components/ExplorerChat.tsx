import { BoundChatColumn } from '@/features/chat';

import { ExplorerIndexNotice } from './ExplorerIndexNotice';
import { ExplorerSelectionChip } from './ExplorerSelectionChip';

import type { ExplorerThreads } from '../hooks/useExplorerThread';

/** The right column: this folder's threads and the ordinary chat. */
export function ExplorerChat({
  threads,
  expanded = false,
  onToggleExpand,
}: {
  threads: ExplorerThreads;
  expanded?: boolean;
  onToggleExpand?: () => void;
}) {
  return (
    <BoundChatColumn
      threads={threads}
      listHeading="Threads in this folder"
      openingLabel="Opening this folder’s thread…"
      emptyNote="Ask about this folder, or select lines in a file."
      composerNotice={<ExplorerIndexNotice />}
      composerChips={<ExplorerSelectionChip />}
      expanded={expanded}
      onToggleExpand={onToggleExpand}
    />
  );
}
