import { useMemo } from 'react';

import { FolderOpen, GitBranch, GitCompareArrows, PanelTop, Pencil } from 'lucide-react';

import { useRegisterPaletteCommands } from '@/features/palette/hooks/useRegisterPaletteCommands';
import type { PaletteCommand } from '@/features/palette/stores/paletteCommandsStore';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import { useStartReview } from './useStartReview';
import { useReviews } from '../api/queries';
import { baseName } from '../model/comparison';
import { repositoryPath, REVIEW_START_PATH } from '../model/paths';
import { useEditViewStore } from '../stores/editViewStore';

const GROUP = 'Review';
/** Repositories offered by name, most recently reviewed first. */
const RECENT_REPOSITORIES = 5;

/** The repositories of `reviews` (newest first), each once. */
function recentRoots(reviews: readonly Wire.GitReviewSummaryDto[]): string[] {
  const roots: string[] = [];
  for (const { root } of reviews) {
    if (root !== null && !roots.includes(root)) roots.push(root);
  }
  return roots.slice(0, RECENT_REPOSITORIES);
}

interface UseReviewPaletteCommandsOptions {
  /** The open review's repository; `null` on the start screen. */
  root: string | null;
  reviewOpen: boolean;
  onToggleToolbar: () => void;
}

/**
 * Review's entries in the command palette. They are there while the Review
 * page is mounted: a review of each recently reviewed repository, a way to
 * pick a branch or another review, and the toolbar.
 */
export function useReviewPaletteCommands({ root, reviewOpen, onToggleToolbar }: UseReviewPaletteCommandsOptions): void {
  const navigate = useAppNavigate();
  const reviews = useReviews(null);
  const { start } = useStartReview();
  const recent = useMemo(() => recentRoots(reviews.data ?? []), [reviews.data]);
  const branchRoot = root ?? recent[0] ?? null;

  const commands = useMemo<PaletteCommand[]>(
    () => [
      ...recent.map(
        (repository): PaletteCommand => ({
          id: `review.uncommitted.${repository}`,
          label: `Review uncommitted changes in ${baseName(repository)}`,
          group: GROUP,
          icon: GitCompareArrows,
          keywords: ['git', 'diff', 'working tree', repository],
          run: async () => {
            try {
              await start(repository, { mode: 'uncommitted', untracked: true });
            } catch (error) {
              toast.error("Couldn't start the review", { message: error instanceof Error ? error.message : String(error) });
            }
          },
        }),
      ),
      {
        id: 'review.branch',
        label: 'Review branch…',
        group: GROUP,
        icon: GitBranch,
        keywords: ['git', 'diff', 'pull request', 'compare'],
        run: () => navigate(branchRoot ? repositoryPath(branchRoot) : REVIEW_START_PATH),
      },
      {
        id: 'review.open',
        label: 'Open review…',
        group: GROUP,
        icon: FolderOpen,
        keywords: ['git', 'diff', 'recent'],
        run: () => navigate(REVIEW_START_PATH),
      },
      {
        id: 'review.toolbar',
        label: 'Toggle review toolbar',
        group: GROUP,
        icon: PanelTop,
        shortcut: '⌘\\',
        enabled: reviewOpen,
        run: onToggleToolbar,
      },
      {
        id: 'review.edit',
        label: 'Toggle Edit mode',
        group: GROUP,
        icon: Pencil,
        keywords: ['edit', 'type', 'save', 'files'],
        shortcut: '⌘E',
        enabled: reviewOpen,
        // The page that is open has the toggle; the palette is mounted above it.
        run: () => useEditViewStore.getState().toggler?.(),
      },
    ],
    [branchRoot, navigate, onToggleToolbar, recent, reviewOpen, start],
  );
  useRegisterPaletteCommands(commands);
}
