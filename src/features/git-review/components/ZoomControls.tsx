import { Minus, Plus } from 'lucide-react';

import { IconButton } from '@/components/ui/IconButton';
import { cn } from '@/lib/utils';

import { shortcutFor } from '../model/keymap';
import { describeCodePx, ZOOM_LABELS, ZOOM_LEVELS, type ZoomLevel } from '../model/zoom';

export interface ZoomControlsProps {
  zoom: ZoomLevel;
  onZoom: (zoom: ZoomLevel) => void;
  codePx: number;
  /** A step larger (`1`), smaller (`-1`) or back to the usual size (`0`). */
  onCodeSize: (direction: 1 | -1 | 0) => void;
  className?: string;
}

const TITLES: Readonly<Record<ZoomLevel, string>> = {
  map: 'Every file as a tile',
  strip: 'The files side by side',
  focus: 'One file, wide, with its unchanged lines open',
};

/**
 * How close the reader is, and how large the code is (design §12.12). The
 * three zoom levels are one control, and pinching or the zoom keys move along
 * it; the size of the code is separate, so a wide change can be read small
 * and a long file read large without moving between levels.
 */
export function ZoomControls({ zoom, onZoom, codePx, onCodeSize, className }: ZoomControlsProps) {
  const keys = [shortcutFor('zoomIn'), shortcutFor('zoomOut')].filter((key) => key !== undefined);
  return (
    <div className={cn('flex shrink-0 items-center gap-1.5', className)}>
      <div role="group" aria-label="Zoom" title={keys.length > 0 ? `Zoom in and out: ${keys.join(' ')}, or pinch` : 'Pinch to zoom'} className="review-zoom">
        {ZOOM_LEVELS.map((level) => (
          <button
            key={level}
            type="button"
            aria-pressed={zoom === level}
            title={TITLES[level]}
            className="review-zoom__level"
            onClick={() => onZoom(level)}
          >
            {ZOOM_LABELS[level]}
          </button>
        ))}
      </div>
      <div role="group" aria-label="Code size" className="flex shrink-0 items-center">
        <IconButton
          label="Smaller code"
          shortcut={shortcutFor('textSmaller')}
          tooltipSide="top"
          className="h-6 w-6 rounded-[5px] [&>svg]:h-3.5 [&>svg]:w-3.5"
          onClick={() => onCodeSize(-1)}
        >
          <Minus />
        </IconButton>
        <button
          type="button"
          title={`Back to the usual size (${shortcutFor('textReset') ?? ''})`}
          aria-label={`Code size ${describeCodePx(codePx)}. Reset`}
          className="review-zoom__size"
          onClick={() => onCodeSize(0)}
        >
          {describeCodePx(codePx)}
        </button>
        <IconButton
          label="Larger code"
          shortcut={shortcutFor('textLarger')}
          tooltipSide="top"
          className="h-6 w-6 rounded-[5px] [&>svg]:h-3.5 [&>svg]:w-3.5"
          onClick={() => onCodeSize(1)}
        >
          <Plus />
        </IconButton>
      </div>
    </div>
  );
}
