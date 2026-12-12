import { useEffect, useRef, type RefObject } from 'react';

/** How long a request waits for a composer that is still opening before it gives up. */
const WAIT_MS = 10_000;

const COMPOSER = 'textarea[aria-label="Message composer"]';

/**
 * Puts the cursor in the chat's composer each time `request` counts up. The
 * composer may not exist yet (the column was collapsed, or its thread is still
 * opening), so a request that finds none waits for it to appear.
 */
export function useComposerFocus(host: RefObject<HTMLElement | null>, request: number): void {
  const handled = useRef(0);

  useEffect(() => {
    const element = host.current;
    if (!element || request === handled.current) return;
    const take = (): boolean => {
      const composer = element.querySelector<HTMLTextAreaElement>(COMPOSER);
      if (!composer) return false;
      composer.focus();
      handled.current = request;
      return true;
    };
    if (take()) return;
    const observer = new MutationObserver(() => {
      if (take()) observer.disconnect();
    });
    observer.observe(element, { childList: true, subtree: true });
    const giveUp = setTimeout(() => observer.disconnect(), WAIT_MS);
    return () => {
      observer.disconnect();
      clearTimeout(giveUp);
    };
  }, [host, request]);
}
