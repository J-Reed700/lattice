import { useEffect, useState } from 'react';

import { Checkbox, SettingsRow } from '@/components/ui';
import {
  useSettingsQuery,
  useUpdateSettingsMutation,
} from '@/features/settings/hooks/useSettingsQuery';
import { toast } from '@/stores/toastStore';
import type { DownloadedModel } from '@/types/downloadedModels';

import { SettingsNullableNumberField } from '../SettingControls';

const MIN_WINDOW = 1;

/** The window every model on this computer loads with, unless it sets its own. */
export function LocalContextWindowRow({ models }: { models: DownloadedModel[] }) {
  const ceiling = Math.max(0, ...models.map((model) => model.trained_context_length ?? 0)) || null;
  const { data: settings } = useSettingsQuery();
  const { mutateAsync: updateSettings } = useUpdateSettingsMutation();
  // True between unticking "Fit each model to this machine" and the user
  // leaving the field: leaving it empty keeps no default so each model fits.
  const [pendingEmpty, setPendingEmpty] = useState(false);
  const saved = settings?.llm?.localContextWindow ?? null;
  const [shown, setShown] = useState<number | null>(saved);
  useEffect(() => {
    setShown(saved);
  }, [saved]);
  const usesDefault = shown === null && !pendingEmpty;

  const save = async (localContextWindow: number | null) => {
    setShown(localContextWindow);
    try {
      await updateSettings({ category: 'llm', updates: { localContextWindow } });
    } catch (error) {
      setShown(saved);
      toast.error('Failed to save the context window', {
        message: error instanceof Error ? error.message : String(error),
      });
    }
  };

  return (
    <SettingsRow
      label="Default context window"
      hint="Fitted, each model loads with the largest window this machine's memory allows, up to the one it was trained for. A window you set may be too large to load here, and one past the model's training costs quality."
      htmlFor="local-context-window"
    >
      <div className="flex flex-wrap items-center justify-end gap-3">
        <Checkbox
          label="Fit each model to this machine"
          checked={usesDefault}
          onCheckedChange={(checked) => {
            if (!checked) {
              setPendingEmpty(true);
              return;
            }
            setPendingEmpty(false);
            if (shown !== null) void save(null);
          }}
        />
        <div className="w-28 shrink-0">
          <SettingsNullableNumberField
            id="local-context-window"
            min={MIN_WINDOW}
            max={ceiling ?? undefined}
            step={1}
            integer
            disabled={usesDefault}
            pendingEmpty={pendingEmpty}
            placeholder={usesDefault ? 'Automatic' : 'Tokens'}
            value={shown}
            onCommit={(next) => {
              setPendingEmpty(false);
              if (next !== shown) void save(next);
            }}
          />
        </div>
      </div>
    </SettingsRow>
  );
}
