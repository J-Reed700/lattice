import { useState } from 'react';

import { X } from 'lucide-react';

import { PlainError } from '@/components/PlainError';

/** An error under a tab's content, which the learner can dismiss; a different error shows again. */
export function InlineErrorBanner({ error, visible }: { error: Error | undefined; visible: boolean }) {
  const [dismissed, setDismissed] = useState<Error | null>(null);
  if (!error || error === dismissed || !visible) return null;
  return (
    <div className="mt-3 flex items-start justify-between gap-2 rounded-xl border border-danger-muted bg-danger-muted/30 px-3.5 py-2.5">
      <PlainError error={error} className="min-w-0 flex-1" />
      <button
        type="button"
        onClick={() => setDismissed(error)}
        aria-label="Dismiss error"
        title="Dismiss"
        className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-text-muted transition-colors hover:bg-surface hover:text-text-primary"
      >
        <X size={13} aria-hidden="true" />
      </button>
    </div>
  );
}
