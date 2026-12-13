import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';
import { unwrapApiResult, type ApiError } from '@/types/api/result';

import { invalidate } from './invalidation';
import { gitReviewKeys } from './keys';

type Failure = ApiError;
const LOCAL_READ = { retry: false } as const;

/** The presets that apply to a repository: its own and the ones for every repository. */
export function usePresets(root: string | null, enabled = true) {
  const api = useApi();
  return useQuery<Wire.PresetDto[], Failure>({
    queryKey: gitReviewKeys.presets(root),
    queryFn: async () => unwrapApiResult(await api.gitReviewPresets(root)),
    enabled,
    ...LOCAL_READ,
  });
}

/** What Review keeps for a repository: its default base, its generated-file globs, the preset last applied. */
export function useRepositorySettings(root: string | null) {
  const api = useApi();
  return useQuery<Wire.RepositorySettingsDto, Failure>({
    queryKey: gitReviewKeys.repositorySettings(root ?? ''),
    queryFn: async () => unwrapApiResult(await api.gitReviewRepositorySettings(root ?? '')),
    enabled: root !== null,
    ...LOCAL_READ,
  });
}

export interface SavePresetArgs {
  /** `null` makes a new preset; an id replaces that one. */
  id: string | null;
  /** `null` keeps it available in every repository. */
  root: string | null;
  name: string;
  filter: Wire.FilterDto;
}

/**
 * Presets and their order. A preset for every repository shows in each
 * repository's list, so every list is read again, not only one root's. The
 * file list is keyed on the filter in use, so applying a preset reads it by
 * key; nothing cached under another filter changes.
 */
export function useSavePreset() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.PresetDto, Failure, SavePresetArgs>({
    mutationFn: async (preset) => unwrapApiResult(await api.gitReviewSavePreset(preset)),
    onSuccess: () => invalidate(client, [gitReviewKeys.presetsAll]),
  });
}

/** A repository whose last-applied preset is deleted forgets it, so the settings are read again too. */
export function useDeletePreset() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<void, Failure, { id: string }>({
    mutationFn: async ({ id }) => {
      unwrapApiResult(await api.gitReviewDeletePreset(id));
    },
    onSuccess: () => invalidate(client, [gitReviewKeys.presetsAll, gitReviewKeys.repositorySettingsAll]),
  });
}

/** The list in the order of `ids`; a preset they leave out keeps its place after the rest. */
function inOrder(presets: Wire.PresetDto[], ids: readonly string[]): Wire.PresetDto[] {
  const rank = (preset: Wire.PresetDto) => {
    const at = ids.indexOf(preset.id);
    return at < 0 ? ids.length : at;
  };
  return [...presets].sort((a, b) => rank(a) - rank(b));
}

/**
 * The list a repository shows, in the order of `ids`. The new order shows at
 * once, and the backend's answer replaces it; a refusal puts the old order back.
 */
export function useReorderPresets() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<void, Failure, { root: string | null; ids: string[] }, { before: Wire.PresetDto[] | undefined }>({
    mutationFn: async ({ root, ids }) => {
      unwrapApiResult(await api.gitReviewReorderPresets(root, ids));
    },
    onMutate: async ({ root, ids }) => {
      const queryKey = gitReviewKeys.presets(root);
      // A read already on its way would land over the new order.
      await client.cancelQueries({ queryKey });
      const before = client.getQueryData<Wire.PresetDto[]>(queryKey);
      client.setQueryData<Wire.PresetDto[]>(queryKey, (presets) => presets && inOrder(presets, ids));
      return { before };
    },
    onError: (_error, { root }, context) => {
      if (context?.before) client.setQueryData<Wire.PresetDto[]>(gitReviewKeys.presets(root), context.before);
    },
    onSettled: () => invalidate(client, [gitReviewKeys.presetsAll]),
  });
}

/**
 * A repository's default base and generated-file globs. Both change what a
 * repository reports (its default branch) and how its files are classed, so
 * the repository reads and every file list are read again.
 */
export function useSetRepositorySettings() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.RepositorySettingsDto, Failure, Wire.RepositorySettingsDto>({
    mutationFn: async (settings) => unwrapApiResult(await api.gitReviewSetRepositorySettings(settings)),
    onSuccess: (saved) =>
      invalidate(client, [
        gitReviewKeys.repositorySettings(saved.root),
        gitReviewKeys.repositories,
        gitReviewKeys.filesAll,
      ]),
  });
}

export interface RememberPresetArgs {
  /** The settings as they stand: everything but the preset is kept as it is. */
  settings: Wire.RepositorySettingsDto;
  presetId: string;
}

/**
 * Remembers the preset a repository's filter bar last applied, so the next
 * review there opens through it. Only that setting changes, so only the
 * settings are read again.
 */
export function useRememberPreset() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.RepositorySettingsDto, Failure, RememberPresetArgs>({
    mutationFn: async ({ settings, presetId }) =>
      unwrapApiResult(await api.gitReviewSetRepositorySettings({ ...settings, lastPresetId: presetId })),
    onSuccess: (saved) => invalidate(client, [gitReviewKeys.repositorySettings(saved.root)]),
  });
}
