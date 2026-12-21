import type { ReactNode } from 'react';

/**
 * The quiet line under a lesson section that holds its actions: go deeper,
 * check an answer, start a tangent. A section draws exactly one. The section's
 * own rule separates it from the next, so the footer adds none. A footer whose
 * children all render nothing collapses entirely, margin included.
 */
export function SectionFooter({ children, trailing }: { children?: ReactNode; trailing?: ReactNode }) {
  return (
    <div
      role="group"
      aria-label="Section actions"
      className="-ml-2.5 mt-3 flex flex-wrap items-center gap-2 text-xs text-text-muted empty:hidden [&:not(:has(>:not(:empty)))]:hidden"
    >
      {children}
      {trailing && (
        <div className="ml-auto flex flex-wrap items-center gap-1.5 empty:hidden">
          {trailing}
        </div>
      )}
    </div>
  );
}
