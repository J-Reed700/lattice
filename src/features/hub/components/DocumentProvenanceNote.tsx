import { Share2, ShieldAlert } from 'lucide-react';

import { useHubDocumentProvenanceQuery } from '@/features/hub/api/queries';

/**
 * Where a document came from, when the Memory Hub brought it in. A document added
 * on this device has no origin record, so nothing is shown for it.
 */
export function DocumentProvenanceNote({ documentId }: { documentId: string }) {
  const { data: origin } = useHubDocumentProvenanceQuery(documentId);
  if (!origin) return null;

  const isUntrusted = origin.trust === 'untrusted';
  const Icon = isUntrusted ? ShieldAlert : Share2;
  const observed = new Date(origin.observedAt);
  return (
    <section aria-label="Document origin" className="text-xs text-text-muted">
      <p className="flex items-start gap-1.5">
        <Icon className="mt-0.5 h-3.5 w-3.5 shrink-0" strokeWidth={1.75} aria-hidden="true" />
        <span className="min-w-0 break-words">
          {origin.clientName ? `Added by ${origin.clientName}` : 'Added through the Memory Hub'}
          {Number.isNaN(observed.getTime()) ? '' : ` on ${observed.toLocaleDateString()}`}
          {isUntrusted && (
            <span className="block text-[hsl(var(--warning-fg))]">From an untrusted source</span>
          )}
        </span>
      </p>
    </section>
  );
}
