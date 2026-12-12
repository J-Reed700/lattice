import { useCallback } from 'react';

import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import { usePresets, useRememberPreset, useRepositorySettings } from '../api/queries';
import { EMPTY_FILTER, type Filter } from '../model/filter';

/**
 * The filter a repository's reviews open with, and the memory of which preset
 * was applied last. `root` is `undefined` while the review that names it is
 * still being read.
 *
 * `starting` is `undefined` until it is known, so the file list is not read
 * through one filter and then another; it is the last preset's filter while
 * that preset exists, and no filter otherwise.
 */
export function useRepositoryFilter(root: string | null | undefined): {
  starting: Filter | undefined;
  remember: (preset: Wire.PresetDto) => void;
} {
  const known = root !== undefined && root !== null;
  const settings = useRepositorySettings(known ? root : null);
  const presets = usePresets(known ? root : null, known);
  const { mutate } = useRememberPreset();

  // Saving the settings checks all of them again, so a default base that no
  // longer resolves refuses the preset too: that is said, not swallowed.
  const remember = useCallback(
    (preset: Wire.PresetDto) => {
      if (!settings.data) return;
      mutate(
        { settings: settings.data, presetId: preset.id },
        { onError: (error) => toast.error("Couldn't remember that preset for this repository", { message: error.message }) },
      );
    },
    [mutate, settings.data],
  );

  if (root === undefined) return { starting: undefined, remember };
  // Without a repository there is nothing to remember a preset for.
  if (root === null) return { starting: EMPTY_FILTER, remember };
  if (settings.isPending || presets.isPending) return { starting: undefined, remember };
  const last = presets.data?.find((preset) => preset.id === settings.data?.lastPresetId);
  return { starting: last?.filter ?? EMPTY_FILTER, remember };
}
