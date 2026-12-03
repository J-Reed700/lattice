import { SpaceGlyph } from '@/features/spaces/components/SpaceGlyph';
import { cn } from '@/lib/utils';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import type { ConversationSpaceDto } from '@/types';

const MAX_HOME_SPACES = 6;

export interface ActiveSpacesSectionProps {
  spaces: readonly ConversationSpaceDto[];
  error?: Error | null;
  onRetry?: () => void;
  onNavigate: (path: string) => void;
}

export function ActiveSpacesSection({
  spaces,
  error,
  onRetry,
  onNavigate,
}: ActiveSpacesSectionProps) {
  const selectedSpaceId = useConversationsStore((state) => state.selectedSpaceId);
  const setSelectedSpace = useConversationsStore((state) => state.setSelectedSpace);

  if (spaces.length === 0 && !error) return null;

  const visible = spaces.slice(0, MAX_HOME_SPACES);

  const openSpace = (spaceId: string | null) => {
    setSelectedSpace(spaceId);
    onNavigate('/chat');
  };

  return (
    <section>
      <div className="mb-2.5 flex items-baseline justify-between px-0.5">
        <h2 className="text-ui font-medium tracking-[-0.01em] text-text-secondary">Spaces</h2>
        {spaces.length > 0 ? (
          <button
            type="button"
            onClick={() => openSpace(null)}
            className="text-xs font-medium text-text-muted transition-colors duration-fast hover:text-accent focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          >
            All spaces
          </button>
        ) : null}
      </div>

      {error && spaces.length === 0 ? (
        <div
          role="alert"
          className="flex items-center justify-between gap-3 rounded-xl border border-border-subtle bg-surface px-3.5 py-2.5 text-xs text-text-secondary shadow-sm"
        >
          <span className="truncate">Couldn&rsquo;t load spaces: {error.message}</span>
          {onRetry ? (
            <button
              type="button"
              onClick={onRetry}
              className="shrink-0 font-medium text-accent hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            >
              Retry
            </button>
          ) : null}
        </div>
      ) : (
        <div className="flex flex-wrap gap-2">
          {visible.map((space) => {
            const isActive = selectedSpaceId === space.id;
            return (
              <button
                key={space.id}
                type="button"
                onClick={() => openSpace(space.id)}
                className={cn(
                  'pressable inline-flex h-7 max-w-full items-center gap-2 rounded-full border px-3 text-xs transition-[transform,background-color,border-color,color,box-shadow,scale] duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
                  isActive
                    ? 'border-accent/35 bg-accent-muted font-semibold text-text-primary shadow-xs'
                    : 'border-border-subtle bg-surface font-medium text-text-secondary shadow-xs hover:-translate-y-px hover:border-border-default hover:text-text-primary hover:shadow-sm',
                )}
              >
                <SpaceGlyph space={space} size="sm" />
                <span className="truncate">{space.name}</span>
              </button>
            );
          })}
          {spaces.length > MAX_HOME_SPACES ? (
            <button
              type="button"
              onClick={() => openSpace(null)}
              className="inline-flex h-7 items-center rounded-full border border-dashed border-border-default bg-surface/60 px-3 text-xs font-medium tabular-nums text-text-muted transition-colors duration-fast hover:border-border-strong hover:bg-surface hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            >
              +{spaces.length - MAX_HOME_SPACES} more
            </button>
          ) : null}
        </div>
      )}
    </section>
  );
}
