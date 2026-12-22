import { type TypeBucket } from '@/features/files/hooks/useCorpusIdentity';

interface TypeFacetsProps {
  buckets: TypeBucket[];
  /** The active `filterByType` from the store, or null. */
  activeType: string | null;
  onSelect: (_type: string | null) => void;
}

/**
 * What the vault is made of, as one muted line you can click.
 *
 * Counts come from the unfiltered document list, so they do not move while a
 * facet is active — the line stays a readout of the whole library.
 */
export function TypeFacets({ buckets, activeType, onSelect }: TypeFacetsProps) {
  if (buckets.length === 0) return null;

  return (
    <div
      role="tablist"
      aria-label="Filter by type"
      className="-ml-2 -mt-1 flex flex-wrap items-center gap-1 pb-3"
    >
      {buckets.map((bucket) => {
        const isActive = activeType === bucket.label;
        return (
          <button
            key={bucket.label}
            type="button"
            role="tab"
            aria-selected={isActive}
            onClick={() => onSelect(isActive ? null : bucket.label)}
            className={`h-6 rounded-md px-2 text-xs tabular-nums transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring ${
              isActive
                ? 'bg-accent-muted text-accent'
                : 'text-text-tertiary hover:bg-[hsl(var(--text-primary)/0.06)] hover:text-text-primary'
            }`}
          >
            {bucket.count.toLocaleString()} {bucket.label}
          </button>
        );
      })}
      {activeType ? (
        <button
          type="button"
          onClick={() => onSelect(null)}
          className="h-6 rounded-md px-2 text-xs text-text-tertiary transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.06)] hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
        >
          Clear
        </button>
      ) : null}
    </div>
  );
}
