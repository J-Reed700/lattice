import { useEffect, useRef } from 'react';

import { SectionLoading } from '@/components/LoadingState';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import { toast } from '@/stores/toastStore';

import { useCreateReview, useDeleteReview, useRepository, useReviews } from '../api/queries';
import { repositoryPath, reviewAtPath } from '../model/paths';

export interface FlipInProps {
  /** The folder Explorer had open. */
  root: string;
  /** The file Explorer was showing, relative to the repository. */
  path: string;
  line: string | null;
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/**
 * Turns an Explorer-root-relative path into a repository-root-relative path
 * when Explorer was opened on a subdirectory of the repository.
 */
export function repoRelativePath(canonicalRoot: string, explorerRoot: string, path: string): string {
  const normCanonical = canonicalRoot.replace(/\\/g, '/').replace(/\/+$/, '');
  const normExplorer = explorerRoot.replace(/\\/g, '/').replace(/\/+$/, '');
  const cleanPath = path.replace(/\\/g, '/').replace(/^\/+/, '');
  if (!normCanonical || !normExplorer || normExplorer === normCanonical) {
    return cleanPath;
  }
  const canonicalPrefix = `${normCanonical}/`;
  const windowsCaseInsensitive = /^[a-zA-Z]:\//.test(normCanonical);
  const matches = windowsCaseInsensitive
    ? normExplorer.toLowerCase().startsWith(canonicalPrefix.toLowerCase())
    : normExplorer.startsWith(canonicalPrefix);
  if (!matches) return cleanPath;
  const subdir = normExplorer.slice(canonicalPrefix.length);
  return subdir ? `${subdir}/${cleanPath}` : cleanPath;
}

/**
 * The other half of Explorer's switch to the Reviewer (design §12.12): the
 * repository's changes, with the file Explorer was showing in focus. It opens
 * the repository's review of its uncommitted changes if it has one, and makes
 * one if not. When there is nothing to review it leaves no review behind and
 * shows the start screen with the repository chosen, which says the rest.
 */
export function FlipIn({ root, path, line }: FlipInProps) {
  const navigate = useAppNavigate();
  const repository = useRepository(root);
  const canonical = repository.data?.root ?? null;
  const reviews = useReviews(canonical);
  const { mutateAsync: create } = useCreateReview();
  const { mutateAsync: remove } = useDeleteReview();
  const started = useRef(false);

  useEffect(() => {
    if (started.current) return;
    if (repository.isError) {
      started.current = true;
      navigate(repositoryPath(root), { replace: true });
      return;
    }
    if (canonical === null || reviews.data === undefined) return;
    started.current = true;
    const targetPath = repoRelativePath(canonical, root, path);
    const open = reviews.data.find((review) => review.state === 'open' && review.comparison.mode === 'uncommitted');
    if (open) {
      navigate(reviewAtPath(open.id, targetPath, line), { replace: true });
      return;
    }
    void (async () => {
      try {
        const review = await create({ root: canonical, comparison: { mode: 'uncommitted', untracked: true } });
        if (review.filesChanged > 0) {
          navigate(reviewAtPath(review.id, targetPath, line), { replace: true });
          return;
        }
        // Nothing to look at: no empty review is kept for it.
        await remove({ reviewId: review.id, withConversations: false });
        toast.info('There are no uncommitted changes', { message: 'Pick what to compare.' });
      } catch (error) {
        toast.error("Couldn't open the changes", { message: message(error) });
      }
      navigate(repositoryPath(canonical), { replace: true });
    })();
  }, [canonical, create, line, navigate, path, remove, repository.isError, reviews.data, root]);

  return <SectionLoading message="Opening the changes…" />;
}
