import { BoundChatColumn, DEFAULT_CHAT_EXPAND_STAGE, type ChatExpandStage } from '@/features/chat';

import { ExplorerIndexNotice } from './ExplorerIndexNotice';
import { ExplorerSelectionChip } from './ExplorerSelectionChip';

import type { ExplorerThreads } from '../hooks/useExplorerThread';

/** The right column: this folder's threads and the ordinary chat. */
export function ExplorerChat({
  threads,
  expandStage = DEFAULT_CHAT_EXPAND_STAGE,
  onCycleExpand,
}: {
  threads: ExplorerThreads;
  expandStage?: ChatExpandStage;
  onCycleExpand?: () => void;
}) {
  return (
    <BoundChatColumn
      threads={threads}
      listHeading="Threads in this folder"
      openingLabel="Opening this folder’s thread…"
      composerNotice={<ExplorerIndexNotice />}
      composerChips={<ExplorerSelectionChip />}
      expandStage={expandStage}
      onCycleExpand={onCycleExpand}
    />
  );
}
