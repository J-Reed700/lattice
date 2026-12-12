import { useMemo } from 'react';

import { FolderOpen, GitCompareArrows } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { PageHeader, SectionHeading } from '@/components/ui/PageHeader';
import { useExplorerFolders } from '@/features/explorer';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { RecentReviews } from './RecentReviews';
import { RepositoryRow } from './RepositoryRow';
import { useRepositories, useReviews } from '../api/queries';
import { useChooseRepository } from '../hooks/useChooseRepository';
import { baseName } from '../model/comparison';
import { reviewPath } from '../model/paths';

export interface ReviewStartProps {
  /** A repository asked for by path (`?root=`): shown first, with its comparison picker open. */
  root: string | null;
}

interface Listed {
  repository: Wire.GitRepositoryDto;
  asked: boolean;
}

/**
 * Review with no review open: the repositories among the folders Explorer
 * knows (each asked whether it is one, and left out quietly when it isn't),
 * one click to review either uncommitted changes or the branch, and the
 * reviews already made.
 */
export function ReviewStart({ root }: ReviewStartProps) {
  const navigate = useAppNavigate();
  const folders = useExplorerFolders();
  const reviews = useReviews(null);
  const { choose, choosing } = useChooseRepository();

  const candidates = useMemo(() => {
    const picked = (folders.folders ?? []).filter((folder) => folder.exists).map((folder) => folder.root);
    return [...new Set(root ? [root, ...picked] : picked)];
  }, [folders.folders, root]);
  const probes = useRepositories(candidates);

  // Folders inside one repository are one repository; the one asked for comes first.
  const repositories: Listed[] = [];
  candidates.forEach((path, at) => {
    const repository = probes[at]?.data;
    if (!repository || repositories.some((listed) => listed.repository.root === repository.root)) return;
    const listed = { repository, asked: root !== null && (path === root || repository.root === root) };
    if (listed.asked) repositories.unshift(listed);
    else repositories.push(listed);
  });

  const looking = reviews.isPending || probes.some((probe) => probe.isPending);
  const unopened = root !== null ? probes[candidates.indexOf(root)] : undefined;
  const recent = reviews.data ?? [];
  const empty = !looking && repositories.length === 0 && recent.length === 0;

  // The page's own height, so a long list scrolls here (as the Dashboard does) and is not clipped by the window.
  return (
    <div
      aria-busy={looking || undefined}
      className={cn(
        'flex h-full min-h-0 justify-center overflow-y-auto bg-bg px-6 py-10',
        empty ? 'items-center' : 'items-start',
      )}
    >
      <div className={cn('w-full', empty ? 'max-w-[640px]' : 'max-w-[960px]')}>
        <PageHeader
          title="Review"
          description="Read a repository's changes the way a wide screen allows: one column per file, side by side. Lattice only reads the repository and never changes it."
          actions={
            <Button type="button" disabled={choosing} onClick={() => void choose()}>
              <FolderOpen aria-hidden="true" />
              {choosing ? 'Opening…' : 'Choose a folder…'}
            </Button>
          }
        />

        {unopened?.isError && root !== null && (
          <p role="alert" className="mb-4 text-sm text-danger-fg">
            {baseName(root)}: {unopened.error.message}
          </p>
        )}

        {empty && (
          <div className="rounded-xl border border-border-subtle bg-surface p-6 shadow-sm">
            <div className="flex items-start gap-4">
              <span className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-accent-muted text-accent ring-1 ring-inset ring-accent/12">
                <GitCompareArrows className="h-5 w-5" strokeWidth={1.65} aria-hidden="true" />
              </span>
              <div className="min-w-0 flex-1">
                <h2 className="font-sans text-[15px] font-semibold tracking-[-0.02em] text-text-primary">
                  Pick a repository to review
                </h2>
                <p className="mt-1.5 text-sm leading-relaxed text-text-secondary">
                  Choose a folder that is a git repository, or one inside it. Folders you have opened in Explorer show here when they
                  are repositories.
                </p>
              </div>
            </div>
          </div>
        )}

        {repositories.length > 0 && (
          <section aria-label="Repositories">
            <SectionHeading>Repositories</SectionHeading>
            <ul className="border-t border-border-subtle">
              {repositories.map(({ repository, asked }) => (
                // Asked for by name, a repository opens afresh, with its picker showing.
                <RepositoryRow key={`${repository.root}:${asked}`} repository={repository} expanded={asked} />
              ))}
            </ul>
          </section>
        )}

        {reviews.isError && (
          <p role="alert" className="mt-6 text-xs text-danger-fg">
            Your reviews couldn&apos;t be listed: {reviews.error.message}
          </p>
        )}
        {recent.length > 0 && (
          <section aria-label="Recent reviews" className="mt-8">
            <SectionHeading>Recent reviews</SectionHeading>
            <RecentReviews reviews={recent} onOpen={(reviewId) => navigate(reviewPath(reviewId))} />
          </section>
        )}
      </div>
    </div>
  );
}
