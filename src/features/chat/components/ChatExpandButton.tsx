import { Columns2, Maximize2, Minimize2 } from 'lucide-react';

import { IconButton } from '@/components/ui/IconButton';

import { chatExpandActionLabel, isChatExpanded, type ChatExpandStage } from '../model/chatExpand';

export interface ChatExpandButtonProps {
  stage: ChatExpandStage;
  onCycle: () => void;
}

/**
 * Shared 3-stage chat expansion button (`compact -> half -> wide -> compact`)
 * with distinct next-action tooltip/aria-label and icon for each stage.
 */
export function ChatExpandButton({ stage, onCycle }: ChatExpandButtonProps) {
  return (
    <IconButton
      label={chatExpandActionLabel(stage)}
      active={isChatExpanded(stage)}
      data-expand-stage={stage}
      onClick={onCycle}
    >
      {stage === 'compact' ? <Columns2 /> : stage === 'half' ? <Maximize2 /> : <Minimize2 />}
    </IconButton>
  );
}
