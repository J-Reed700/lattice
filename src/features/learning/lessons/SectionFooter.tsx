import type { ReactNode } from 'react';

/**
 * The hairline strip under a lesson section that holds its actions: go deeper,
 * check an answer, start a tangent. A section draws exactly one. A footer whose
 * children all render nothing collapses entirely, margin and rule included.
 */
export function SectionFooter({ children, trailing }: { children?: ReactNode; trailing?: ReactNode }) {
  return (
    <div
      role="group"
      aria-label="Section actions"
      className="mt-4 flex flex-wrap items-center gap-2 border-t border-border-subtle/70 pt-2.5 text-xs text-text-muted empty:hidden [&:not(:has(>:not(:empty)))]:hidden"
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
