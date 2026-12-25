/**
 * LocalModelRow
 *
 * One hairline row per downloaded model. Its name over a single meta line on
 * the left, the roles it holds and its actions on the right. The role toggles
 * are generated from {@link ROLES}, so adding a role doesn't touch this file.
 *
 * Ollama-backed models are NOT rendered here — they live in
 * {@link OllamaMetaRow}.
 */

import { useEffect, useState } from 'react';

import { Box, Flame, PowerOff, SlidersHorizontal, Trash2 } from 'lucide-react';

import { ConfirmDialog } from '@/components/ConfirmDialog';
import { IconButton } from '@/components/ui';
import { useDownloadedModels } from '@/features/model/hooks/useDownloadedModels';
import {
  degradedReasonFor,
  loadedLocalModelFor,
  useLoadedModels,
} from '@/features/model/hooks/useLoadedModels';
import { useModelWarmupStore } from '@/features/model/stores/modelWarmupStore';
import type { RoleWarmupState, WarmupRole } from '@/features/model/stores/modelWarmupStore';
import { canModelFulfillRole, isLearningModel, isUtilityModel, roleDescriptor, ROLES } from '@/shared/settings/roleConfig';
import { toast } from '@/stores/toastStore';
import type { DownloadedModel } from '@/types/downloadedModels';
import { NO_WINDOW_FITS_WARNING, fittedLaunchWindow, modelRefForRow, tokensThatFit } from '@/utils/chatModelSelection';
import { formatFileSize, formatRelativeDate } from '@/utils/formatters';
import { handleAsyncEvent } from '@/utils/promiseHandlers';

import { LearningWindowNotice } from './LearningWindowNotice';
import { LocalModelConfigModal } from './LocalModelConfigModal';
import { LocalVisionControl } from './LocalVisionControl';
import { useModelRoles } from './ModelRolesContext';
import { ActiveRoleBadge } from './RoleButton';

interface Props {
  model: DownloadedModel;
  /** Shows the model's id under its name; otherwise it is the name's tooltip, and Configure shows it. */
  showId?: boolean;
}

export function LocalModelRow({ model, showId = false }: Props) {
  const { refresh, llmSettings, activeModels } = useModelRoles();
  const chatActive = roleDescriptor('chat').isActive(model, llmSettings, activeModels);
  const utilityActive = isUtilityModel(model, llmSettings);
  const learningActive = isLearningModel(model, llmSettings);
  const roles = ROLES.filter((role) => canModelFulfillRole(model, role));
  const activeRoles = roles.filter((role) => role.isActive(model, llmSettings, activeModels));
  const {
    deleteDownloadedModel,
    warmUpActiveChatModel,
    warmUpActiveUtilityModel,
    warmUpLearningModel,
    unloadLocalModel,
  } = useDownloadedModels();
  const loadedModels = useLoadedModels();
  const loadedEntry = loadedLocalModelFor(model.model_id, loadedModels);
  const inUse = loadedEntry ? loadedEntry.in_flight > 0 || loadedEntry.pinned_by.length > 0 : false;
  const offloadDisabledReason = inUse && loadedEntry
    ? `Cannot offload: in use (${loadedEntry.pinned_by.length > 0 ? loadedEntry.pinned_by.join(', ') : `${loadedEntry.in_flight} active`})`
    : null;
  const degraded = degradedReasonFor(modelRefForRow(model, llmSettings), loadedModels);
  const [showDeleteConfirm, setShowDeleteConfirm] = useState(false);
  const [showConfigModal, setShowConfigModal] = useState(false);
  const [isDeleting, setIsDeleting] = useState(false);
  const [isWarming, setIsWarming] = useState(false);
  const [isUnloading, setIsUnloading] = useState(false);
  const chatWarmup = useModelWarmupStore((state) => state.chat);
  const utilityWarmup = useModelWarmupStore((state) => state.utility);
  const learningWarmup = useModelWarmupStore((state) => state.learning);
  const claimRole = useModelWarmupStore((state) => state.claimRole);

  // Stamp this model onto the roles it holds, which drops state left by
  // whichever model held them before. A role's failure belongs to the model
  // that failed, not to the next one assigned to the slot.
  useEffect(() => {
    if (chatActive) claimRole('chat', model.id);
    if (utilityActive) claimRole('utility', model.id);
    if (learningActive) claimRole('learning', model.id);
  }, [claimRole, model.id, chatActive, utilityActive, learningActive]);

  // The backend's own reason this model didn't load for a role it holds
  // (after a download, or from the warm-up button). Chat first: it blocks more.
  const failedFor = (role: RoleWarmupState) =>
    role.phase === 'failed' && (role.modelId === null || role.modelId === model.id)
      ? role.error
      : null;
  const loadError =
    (chatActive ? failedFor(chatWarmup) : null) ??
    (utilityActive ? failedFor(utilityWarmup) : null) ??
    (learningActive ? failedFor(learningWarmup) : null);
  const isReady = [
    chatActive ? chatWarmup : null,
    utilityActive ? utilityWarmup : null,
    learningActive ? learningWarmup : null,
  ].some((role) => role?.phase === 'ready' && role.modelId === model.id);

  // Warm up whichever roles this model is currently active for. Roles that
  // share this model and its launch settings share one loaded instance, so
  // the later ones find it ready. Run sequentially -- a single GGUF can't
  // load twice in parallel without thrashing memory. A failure reports and
  // changes no assignment.
  const handleWarmUp = async () => {
    setIsWarming(true);
    try {
      const targets: Array<{ role: WarmupRole; call: () => Promise<void> }> = [];
      if (chatActive) {
        targets.push({ role: 'chat', call: warmUpActiveChatModel });
      }
      if (utilityActive) {
        targets.push({ role: 'utility', call: warmUpActiveUtilityModel });
      }
      if (learningActive) {
        targets.push({ role: 'learning', call: warmUpLearningModel });
      }
      if (targets.length === 0) {
        toast.error('Nothing to warm up', {
          message: 'Assign this model to chat, utility or learning first.',
        });
        return;
      }
      for (const target of targets) {
        try {
          await target.call();
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error);
          throw new Error(`${target.role}: ${message}`);
        }
      }
      const roleSummary = targets.map((t) => t.role).join(' + ');
      toast.success(`${model.model_name} warmed up (${roleSummary})`, {
        message: 'Loaded into memory and ready for a fast first response.',
      });
    } catch (error) {
      toast.error("Couldn't warm up the model", {
        message: error instanceof Error ? error.message : String(error),
      });
    } finally {
      setIsWarming(false);
    }
  };

  const handleOffload = async () => {
    setIsUnloading(true);
    try {
      const unloaded = await unloadLocalModel(model.model_id);
      toast.success(
        unloaded ? `${model.model_name} offloaded` : `${model.model_name} was not loaded`,
        { message: unloaded ? 'Released from memory.' : undefined },
      );
    } catch (error) {
      toast.error("Couldn't offload the model", {
        message: error instanceof Error ? error.message : String(error),
      });
    } finally {
      setIsUnloading(false);
    }
  };

  const handleDelete = async () => {
    setIsDeleting(true);
    try {
      await deleteDownloadedModel(model.id, true);
      toast.success(`${model.model_name} deleted`);
      await refresh();
    } catch (error) {
      toast.error("Couldn't delete the model", {
        message: error instanceof Error ? error.message : String(error),
      });
    } finally {
      setIsDeleting(false);
      setShowDeleteConfirm(false);
    }
  };

  const downloaded = formatRelativeDate(model.downloaded_at);
  const used = formatRelativeDate(model.last_used_at);
  const maxTokens = model.trained_context_length ?? null;
  // The window it loads with: the user's, else the largest that fits, up to its maximum.
  const savedWindow = model.configured_context_length ?? llmSettings?.localContextWindow ?? null;
  const kvCacheQuantization =
    llmSettings?.localModelConfigs?.[model.model_id]?.kvCacheQuantization ?? false;
  const fittedWindow = savedWindow === null ? fittedLaunchWindow(model, kvCacheQuantization) : null;
  const launchWindow = savedWindow ?? fittedWindow ?? maxTokens;
  const fits = launchWindow ? tokensThatFit(model, launchWindow, kvCacheQuantization) : null;
  const meta = [
    formatFileSize(model.file_size_bytes),
    maxTokens ? `Max ${maxTokens.toLocaleString('en-US')} tokens` : null,
    downloaded ? `downloaded ${downloaded}` : null,
    used ? `used ${used}` : null,
  ]
    .filter(Boolean)
    .join(' · ');

  const canWarmUp = chatActive || utilityActive || learningActive;

  return (
    <>
      <div className="downloaded-model-row group flex flex-wrap items-center gap-3 border-b border-border-subtle py-4">
        <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-surface-raised text-accent"><Box className="h-[18px] w-[18px]" aria-hidden="true" /></span>
        <div className="min-w-0 flex-1">
          <div className="truncate text-sm font-medium text-text-primary" title={model.model_id}>{model.model_name}</div>
          {showId ? <div className="truncate font-mono text-xs text-text-muted">{model.model_id}</div> : null}
          <div className="mt-0.5 text-xs leading-relaxed tabular-nums text-text-muted">{meta}</div>
          {launchWindow && fits != null ? (
            <div role="status" className="mt-0.5 text-xs text-warning-fg">
              {fits === 0
                ? NO_WINDOW_FITS_WARNING
                : `Loads at ${launchWindow.toLocaleString('en-US')} tokens, which may not fit in this machine's memory — about ${fits.toLocaleString('en-US')} tokens fit.`}
            </div>
          ) : null}
          {fittedWindow !== null ? (
            <div role="status" className="mt-0.5 text-xs text-text-muted">
              {`Loads at ${fittedWindow.toLocaleString('en-US')} tokens, the largest window that fits this machine's memory now.`}
            </div>
          ) : null}
          {model.vision ? <LocalVisionControl model={model} vision={model.vision} /> : null}
          {loadError ? (
            <div
              role="alert"
              title={loadError}
              className="mt-0.5 line-clamp-3 wrap-break-word text-xs text-danger-fg"
            >
              Didn&apos;t load: {loadError.split('\n')[0]}
            </div>
          ) : degraded ? (
            // Loaded, but on the CPU: it works, slowly, and says why.
            <div role="status" title={degraded} className="mt-0.5 line-clamp-3 wrap-break-word text-xs text-text-secondary">
              {isReady ? 'Ready' : 'Loaded'} (on CPU: {degraded}){inUse && loadedEntry ? ` · in use (${loadedEntry.pinned_by.join(', ')})` : ''}
            </div>
          ) : loadedEntry ? (
            <div role="status" className="mt-0.5 line-clamp-3 wrap-break-word text-xs text-text-secondary">
              Loaded in memory{loadedEntry.gpu_bytes ? ` · ${formatFileSize(loadedEntry.gpu_bytes)}` : ''}{inUse ? ` · in use (${loadedEntry.pinned_by.length > 0 ? loadedEntry.pinned_by.join(', ') : `${loadedEntry.in_flight} active`})` : ''}
            </div>
          ) : null}
          {learningActive ? (
            <LearningWindowNotice
              model={modelRefForRow(model, llmSettings)}
              savedWindow={model.configured_context_length ?? null}
            />
          ) : null}
        </div>

        <div className="downloaded-model-actions flex shrink-0 flex-wrap items-center gap-1.5">
          {activeRoles.map((role) => (
            <ActiveRoleBadge key={role.id} roleId={role.id} label={role.label} />
          ))}

          <div className={activeRoles.length > 0 ? 'ml-1 flex items-center gap-0.5 border-l border-border-subtle pl-1.5' : 'flex items-center gap-0.5'}>
            <IconButton
              label="Configure model"
              data-roles={roles.map((role) => role.id).join(' ')}
              onClick={() => setShowConfigModal(true)}
            >
              <SlidersHorizontal />
            </IconButton>
            {canWarmUp ? (
              <IconButton
                label={isWarming ? 'Warming up…' : 'Warm up'}
                onClick={handleAsyncEvent(handleWarmUp)}
                disabled={isWarming}
              >
                <Flame />
              </IconButton>
            ) : null}
            {loadedEntry ? (
              <IconButton
                label={
                  isUnloading
                    ? 'Offloading…'
                    : offloadDisabledReason ?? 'Offload model'
                }
                onClick={handleAsyncEvent(handleOffload)}
                disabled={isUnloading || inUse}
              >
                <PowerOff />
              </IconButton>
            ) : null}
            <IconButton
              label="Delete"
              onClick={() => setShowDeleteConfirm(true)}
              disabled={isDeleting}
              className="hover:text-danger-fg"
            >
              <Trash2 />
            </IconButton>
          </div>
        </div>
      </div>

      {showConfigModal ? (
        <LocalModelConfigModal
          isOpen={showConfigModal}
          model={model}
          onClose={() => setShowConfigModal(false)}
          onLoadModel={canWarmUp ? handleWarmUp : undefined}
        />
      ) : null}

      <ConfirmDialog
        isOpen={showDeleteConfirm}
        title="Delete model?"
        message={
          learningActive
            ? `Remove ${model.model_name} and its files? This cannot be undone. This is your Learning model. Lessons will stop until you choose another.`
            : `Remove ${model.model_name} and its files? This cannot be undone.`
        }
        confirmLabel="Delete"
        variant="danger"
        onConfirm={handleDelete}
        onCancel={() => setShowDeleteConfirm(false)}
      />
    </>
  );
}
