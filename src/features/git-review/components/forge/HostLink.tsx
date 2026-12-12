import type { ReactNode } from 'react';

import { openExternalUrl } from '@/utils/openExternalUrl';

import { webAddress } from '../../model/forge';

export interface HostLinkProps {
  /** An address the code host sent. Anything but http or https draws nothing. */
  href: string | null | undefined;
  className?: string;
  'aria-label'?: string;
  children: ReactNode;
}

/**
 * A link to a page on the code host. The address came from the host, so it
 * is not the page's to follow: only http and https are drawn, and the app
 * opens them in the browser (`openExternalUrl`) rather than the webview
 * going there itself.
 */
export function HostLink({ href, className, 'aria-label': label, children }: HostLinkProps) {
  const address = webAddress(href);
  if (address === null) return null;
  return (
    <a
      href={address}
      target="_blank"
      rel="noopener noreferrer"
      aria-label={label}
      className={className}
      onClick={(event) => {
        event.preventDefault();
        void openExternalUrl(address);
      }}
      // A middle click would open the address in the webview, bypassing the above.
      onAuxClick={(event) => event.preventDefault()}
    >
      {children}
    </a>
  );
}
