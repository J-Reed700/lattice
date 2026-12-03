import { spaceGlyphColor } from '@/features/spaces/model/spaces';
import { cn } from '@/lib/utils';

export interface SpaceGlyphProps {
  space: { id: string; icon?: string | null; accentColor?: string | null };
  isActive?: boolean;
  size?: 'sm' | 'md';
  iconClassName?: string;
  dotClassName?: string;
}

/**
 * Canonical space glyph: renders the trimmed emoji/icon when present,
 * otherwise a deterministic coloured dot independent of list position.
 */
export function SpaceGlyph({
  space,
  isActive = false,
  size = 'sm',
  iconClassName,
  dotClassName,
}: SpaceGlyphProps) {
  const icon = space.icon?.trim();
  if (icon) {
    return (
      <span
        aria-hidden="true"
        className={cn(
          'relative flex shrink-0 items-center justify-center leading-none',
          size === 'sm' ? 'h-4 w-4 text-[13px]' : 'h-6 w-6 text-sm',
          iconClassName,
        )}
      >
        {icon}
      </span>
    );
  }

  return (
    <span
      aria-hidden="true"
      className={cn(
        'relative shrink-0 rounded-full transition-transform duration-fast',
        size === 'sm' ? 'h-2 w-2' : 'h-2.5 w-2.5',
        isActive && 'scale-110 ring-2 ring-accent/35 ring-offset-1 ring-offset-chrome',
        dotClassName,
      )}
      style={{ backgroundColor: spaceGlyphColor(space) }}
    />
  );
}
