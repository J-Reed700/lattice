import { useMemo, useState } from 'react';

import { ArrowRight, FileText, FolderOpen, GitCompareArrows, Map, MessageSquarePlus, Pencil, Table2 } from 'lucide-react';

import { PageHeader, SectionHeading } from '@/components/ui/PageHeader';
import { isMacOS } from '@/config/shortcuts';
import { useExplorerFolders } from '@/features/explorer';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import type * as Wire from '@/lib/bindings';

import { DocumentReviewDialog } from './DocumentReviewDialog';
import { FolderReviewDialog } from './FolderReviewDialog';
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

type StartDialog = 'document' | 'folder' | null;

/**
 * Domain-agnostic Review start screen: launch a document/draft review or
 * redline, a Git-less folder review, or a Git repository review; resume recent
 * reviews across every source kind; and open Explorer's Git repositories when
 * any are present.
 */
export function ReviewStart({ root }: ReviewStartProps) {
  const navigate = useAppNavigate();
  const folders = useExplorerFolders();
  const reviews = useReviews(null);
  const { choose, choosing } = useChooseRepository();
  const [dialog, setDialog] = useState<StartDialog>(null);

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
  const editShortcut = isMacOS() ? '⌘E' : 'Ctrl+E';

  return (
    <div
      aria-busy={looking || undefined}
      className="flex h-full min-h-0 items-start justify-center overflow-y-auto bg-bg px-6 py-10"
    >
      <div className="w-full max-w-[960px]">
        <PageHeader
          title="Review"
          description="Read, redline, and annotate documents, folders, or code changes side by side."
        />

        {unopened?.isError && root !== null && (
          <p role="alert" className="mb-4 text-sm text-danger-fg">
            {baseName(root)}: {unopened.error.message}
          </p>
        )}

        <section aria-label="Start a review">
          <div className="grid gap-3 sm:grid-cols-3">
            <button
              type="button"
              onClick={() => setDialog('document')}
              className="group flex flex-col items-start rounded-xl border border-border-subtle bg-surface p-5 text-left transition-colors duration-fast hover:border-border-strong hover:bg-surface-raised/60 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            >
              <span className="flex h-9 w-9 items-center justify-center rounded-lg bg-accent-muted text-accent ring-1 ring-inset ring-accent/12">
                <FileText className="h-4.5 w-4.5" strokeWidth={1.7} aria-hidden="true" />
              </span>
              <span className="mt-3.5 font-sans text-md font-semibold tracking-[-0.015em] text-text-primary">
                Document or Draft
              </span>{' '}
              <span className="mt-1 text-xs leading-relaxed text-text-secondary">
                Read and annotate a single document, or redline two versions from disk or your Library.
              </span>
            </button>

            <button
              type="button"
              onClick={() => setDialog('folder')}
              className="group flex flex-col items-start rounded-xl border border-border-subtle bg-surface p-5 text-left transition-colors duration-fast hover:border-border-strong hover:bg-surface-raised/60 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            >
              <span className="flex h-9 w-9 items-center justify-center rounded-lg bg-accent-muted text-accent ring-1 ring-inset ring-accent/12">
                <FolderOpen className="h-4.5 w-4.5" strokeWidth={1.7} aria-hidden="true" />
              </span>
              <span className="mt-3.5 font-sans text-md font-semibold tracking-[-0.015em] text-text-primary">
                Folder
              </span>{' '}
              <span className="mt-1 text-xs leading-relaxed text-text-secondary">
                Snapshot a folder to track edits across rounds without Git, or compare two folders.
              </span>
            </button>

            <button
              type="button"
              disabled={choosing}
              onClick={() => void choose()}
              className="group flex flex-col items-start rounded-xl border border-border-subtle bg-surface p-5 text-left transition-colors duration-fast hover:border-border-strong hover:bg-surface-raised/60 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-60"
            >
              <span className="flex h-9 w-9 items-center justify-center rounded-lg bg-accent-muted text-accent ring-1 ring-inset ring-accent/12">
                <GitCompareArrows className="h-4.5 w-4.5" strokeWidth={1.7} aria-hidden="true" />
              </span>
              <span className="mt-3.5 font-sans text-md font-semibold tracking-[-0.015em] text-text-primary">
                {choosing ? 'Opening…' : 'Choose a repository…'}
              </span>{' '}
              <span className="mt-1 text-xs leading-relaxed text-text-secondary">
                Open a local repository to inspect diffs, branches, commits, or linked change requests.
              </span>
            </button>
          </div>

          <div className="mt-3 flex justify-end">
            <button
              type="button"
              onClick={() => navigate('/compare')}
              className="inline-flex items-center gap-1.5 rounded-sm px-1 py-0.5 text-xs text-text-muted transition-colors hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Table2 className="h-3.5 w-3.5" aria-hidden="true" />
              Compare documents in a table
              <ArrowRight className="h-3 w-3" aria-hidden="true" />
            </button>
          </div>
        </section>

        {repositories.length > 0 && (
          <section aria-label="Repositories" className="mt-8">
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

        <div
          aria-label="Review workflow tips"
          className="mt-8 grid grid-cols-1 gap-4 border-t border-border-subtle pt-5 sm:grid-cols-3"
        >
          <div className="flex items-start gap-2.5 text-xs leading-relaxed text-text-muted">
            <Map className="mt-0.5 h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.6} aria-hidden="true" />
            <p className="min-w-0">
              <kbd className="kbd">Z</kbd>{' '}
              Zoom out to a change map of every file, then jump straight into any column.
            </p>
          </div>
          <div className="flex items-start gap-2.5 text-xs leading-relaxed text-text-muted">
            <Pencil className="mt-0.5 h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.6} aria-hidden="true" />
            <p className="min-w-0">
              <kbd className="kbd">{editShortcut}</kbd>{' '}
              Switch to inline Edit mode to fix files directly on disk while reviewing.
            </p>
          </div>
          <div className="flex items-start gap-2.5 text-xs leading-relaxed text-text-muted">
            <MessageSquarePlus className="mt-0.5 h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.6} aria-hidden="true" />
            <p className="min-w-0">
              Highlight lines, then press <kbd className="kbd">C</kbd> to comment or <kbd className="kbd">T</kbd> for a tangent.
            </p>
          </div>
        </div>
      </div>

      {dialog === 'document' && <DocumentReviewDialog onClose={() => setDialog(null)} />}
      {dialog === 'folder' && <FolderReviewDialog onClose={() => setDialog(null)} />}
    </div>
  );
}
