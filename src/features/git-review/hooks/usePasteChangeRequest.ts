import { useEffect } from 'react';

import { useAppNavigate } from '@/hooks/useAppNavigate';
import { toast } from '@/stores/toastStore';

import { useOpenChangeRequest } from '../api/forge';
import { linkIn } from '../model/forge';
import { reviewPath } from '../model/paths';

/** A place that takes pasted text for itself: a pasted link there is a link in a field, not a request to open one. */
const TAKES_TEXT = 'input, textarea, select, [contenteditable]:not([contenteditable="false"])';

interface UsePasteChangeRequestOptions {
  /** The local clone, when the page is showing a repository. */
  root: string | null;
  /** Opening it was refused for want of a host or a token: the person can mend that. */
  onNeedsHost: () => void;
}

/**
 * Pasting a link to a change request anywhere on the page opens it (design
 * §11.8). A link pasted into a field is that field's, and a text that is not a
 * single link is left alone.
 */
export function usePasteChangeRequest({ root, onNeedsHost }: UsePasteChangeRequestOptions): void {
  const navigate = useAppNavigate();
  const { mutate } = useOpenChangeRequest();

  useEffect(() => {
    const onPaste = (event: ClipboardEvent) => {
      if (event.defaultPrevented) return;
      if (event.target instanceof Element && event.target.closest(TAKES_TEXT)) return;
      const link = linkIn(event.clipboardData?.getData('text/plain') ?? '');
      if (link === null) return;
      event.preventDefault();
      mutate(
        { target: { url: link }, root },
        {
          onSuccess: (review) => navigate(reviewPath(review.id)),
          onError: (error) =>
            toast.error("Couldn't open that link", {
              message: error.message,
              action: { label: 'Code hosts…', onClick: onNeedsHost },
            }),
        },
      );
    };
    window.addEventListener('paste', onPaste);
    return () => window.removeEventListener('paste', onPaste);
  }, [mutate, navigate, onNeedsHost, root]);
}
