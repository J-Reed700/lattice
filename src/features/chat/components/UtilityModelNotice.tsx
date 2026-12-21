import { useState } from 'react';

import { Info, X } from 'lucide-react';
import { Link } from 'react-router';

import { useDownloadedModels } from '@/features/model/hooks/useDownloadedModels';
import { useModelDownloadedQuery } from '@/features/model/hooks/useModelDownloadedQuery';
import { isUtilityModel } from '@/features/settings/components/modelRoles/roleConfig';
import { useSettingsQuery } from '@/features/settings/hooks/useSettingsQuery';

/** The dismissed notice's words, so the same one stays dismissed and a different one still shows. */
const DISMISSED_KEY = 'lattice.utilityModelNotice.dismissed';

function readDismissed(): string | null {
  try {
    return localStorage.getItem(DISMISSED_KEY);
  } catch {
    return null;
  }
}

export function UtilityModelNotice() {
  const [dismissedMessage, setDismissedMessage] = useState<string | null>(readDismissed);
  const { downloadedModels, isLoading, error } = useDownloadedModels();
  const settings = useSettingsQuery();
  const llm = settings.data?.llm;
  const utility = downloadedModels.find(model => isUtilityModel(model, llm));
  const readiness = useModelDownloadedQuery(utility?.model_id, Boolean(utility && utility.backend !== 'ollama'));

  if (isLoading || settings.isPending || llm?.utilityModel) return null;
  let message: string;
  // A failed check is worth hearing about again the next time it fails.
  let rememberDismissal = true;
  if (error || settings.error || readiness.error) {
    message = 'Utility model availability could not be checked.';
    rememberDismissal = false;
  } else if (!utility) {
    message = 'No utility model is set up, so document search uses basic query planning.';
  } else if (utility.backend === 'ollama' || readiness.data === true) {
    return null;
  } else if (readiness.isPending) {
    return null;
  } else {
    message = `${utility.model_name} is not fully downloaded or its file is missing. Document search uses basic query planning until it is ready.`;
  }

  if (dismissedMessage === message) return null;

  const dismiss = () => {
    setDismissedMessage(message);
    if (!rememberDismissal) return;
    try {
      localStorage.setItem(DISMISSED_KEY, message);
    } catch {
      // Preference only.
    }
  };

  return (
    <div
      role="status"
      className="flex items-center justify-between gap-3 border-b border-border-subtle bg-surface-sunken/60 px-3.5 py-2 text-xs text-text-secondary @md:px-6"
    >
      <div className="flex min-w-0 flex-1 items-start gap-2">
        <Info className="mt-px h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.75} aria-hidden="true" />
        <p className="min-w-0 leading-snug">
          {message}{' '}
          <Link
            to="/settings?tab=models"
            className="whitespace-nowrap font-medium text-accent underline-offset-2 transition-colors duration-fast hover:text-accent-hover hover:underline"
          >
            Open model catalog
          </Link>
        </p>
      </div>
      <button
        type="button"
        onClick={dismiss}
        aria-label="Dismiss utility model notice"
        title="Dismiss"
        className="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-md text-text-muted transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.06)] hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
      >
        <X className="h-3 w-3" strokeWidth={1.75} />
      </button>
    </div>
  );
}
