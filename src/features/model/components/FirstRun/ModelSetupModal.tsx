/**
 * First-run install. The backend ranks chat models for this computer; the
 * modal lists them, the user picks one, and Install adds the embedding model.
 * Click dismisses immediately — downloads continue in the header drawer.
 * "Use an API key instead" swaps the cards for a cloud key form that sets the
 * chat and Learning model in one write, with no download.
 */
import { useEffect, useRef, useState } from 'react';

import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Cpu } from 'lucide-react';

import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { useApi } from '@/contexts/ApiContext';
import { ApiKeyForm } from '@/features/model/components/FirstRun/ApiKeyForm';
import { RecommendationCardBody } from '@/features/model/components/RecommendationCardBody';
import { DOWNLOADS_QUERY_KEY } from '@/features/model/hooks/useDownloads';
import { firstRunStatusQueryOptions, useFirstRunDownloads } from '@/features/model/hooks/useFirstRunSetup';
import { useModelCatalog } from '@/features/model/hooks/useModelCatalog';
import { useRecommendedChatModels } from '@/features/model/hooks/useRecommendedChatModels';
import { getErrorMessage } from '@/lib/errorUtils';
import { cn } from '@/lib/utils';
import { router } from '@/routes';
import { toast } from '@/stores/toastStore';
import { handleAsyncEvent } from '@/utils/promiseHandlers';
import { VISION_CAPABILITY } from '@/utils/visionGeometry';

interface ModelSetupModalProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onComplete: () => void;
  /**
   * Records that the user has been offered the bundle. Owned by the gate so
   * there is exactly one writer; it persists to the settings repository, not
   * to localStorage.
   */
  onDismiss: () => void;
}

const FOOTER_LINK =
  'rounded-sm font-medium text-text-secondary transition-colors duration-fast hover:text-text-primary hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring';

function formatGb(bytes: number): string {
  const gb = bytes / 1_073_741_824;
  if (gb >= 1) return `${gb.toFixed(1)} GB`;
  const mb = bytes / 1_048_576;
  return `${mb.toFixed(0)} MB`;
}

export function ModelSetupModal({
  open,
  onOpenChange,
  onComplete,
  onDismiss,
}: ModelSetupModalProps) {
  const api = useApi();
  const queryClient = useQueryClient();
  // Read again on every opening; what was read last stays up meanwhile.
  const statusQuery = useQuery({ ...firstRunStatusQueryOptions(api), enabled: open });
  const status = statusQuery.data ?? null;
  const recommendationsQuery = useRecommendedChatModels(open);
  const loading = statusQuery.isFetching || recommendationsQuery.isFetching;
  const error = statusQuery.isError
    ? getErrorMessage(statusQuery.error)
    : recommendationsQuery.isError ? getErrorMessage(recommendationsQuery.error) : null;
  // A chat model is offered only while the machine still needs one.
  const recommendations = status?.chat_model ? recommendationsQuery.data ?? [] : [];
  const [useKey, setUseKey] = useState(false);
  const [chosenId, setChosenId] = useState<string | null>(null);
  const selected = recommendations.find((entry) => entry.modelId === chosenId) ?? recommendations[0] ?? null;
  const chatModelId = selected?.modelId ?? status?.chat_model?.model_id ?? null;
  const { downloadEmbeddingModel, downloadChatModel } = useFirstRunDownloads();
  // The catalog says which of the listed models can see.
  const { systemCapabilities, compatibleModels } = useModelCatalog({
    autoLoadCapabilities: true,
    autoLoadModels: open,
  });
  const seesImages = (modelId: string) => compatibleModels.some(
    (entry) => entry.model.id === modelId && entry.model.capabilities.includes(VISION_CAPABILITY),
  );
  const embeddingBytes = status?.embedding_model?.estimated_size_bytes ?? 0;
  const totalSize = selected
    ? selected.downloadBytes + embeddingBytes
    : status?.total_estimated_size_bytes ?? embeddingBytes;

  // The choice of model is what the dialog opens for, so focus belongs on it.
  // It arrives after the dialog does; until then the dialog itself holds focus. Coming back from the key form, whose
  // button is gone, nothing does.
  const contentRef = useRef<HTMLDivElement>(null);
  const chosenRef = useRef<HTMLInputElement>(null);
  const showsModels = open && !useKey && !loading && selected !== null;
  useEffect(() => {
    const holder = document.activeElement;
    if (showsModels && (holder === contentRef.current || holder === document.body)) chosenRef.current?.focus();
  }, [showsModels]);

  const handleSkip = () => {
    onDismiss();
    onOpenChange(false);
    onComplete();
  };

  const handleKeyDone = () => {
    onDismiss();
    onOpenChange(false);
    onComplete();
  };

  /** Hand setup over to a Settings tab; dismissing keeps the modal from reopening there. */
  const openSettingsTab = (tab: 'chat' | 'models') => {
    onDismiss();
    onOpenChange(false);
    // Mounted outside RouterProvider, so useNavigate() is unavailable here.
    void router.navigate(`/settings?tab=${tab}`);
    onComplete();
  };

  const handleInstall = async () => {
    if (!status?.embedding_model && !status?.chat_model) return;

    // Embedding uses its first-run dedicated command; chat uses the
    // generic download path. Both are fire-and-forget.
    const tasks: Array<Promise<unknown>> = [];

    if (status.embedding_model) {
      tasks.push(
        downloadEmbeddingModel().then((result) => {
          if (!result.ok) {
            console.error('embedding download failed:', result.error);
            toast.error('Embedding model download failed', { message: result.error });
          } else {
            void queryClient.invalidateQueries({ queryKey: DOWNLOADS_QUERY_KEY });
          }
        }),
      );
    }

    if (chatModelId) {
      tasks.push(
        downloadChatModel(chatModelId).then((result) => {
          if (!result.ok) {
            console.error('chat download failed:', result.error);
            toast.error('Chat model download failed', { message: result.error });
          } else {
            void queryClient.invalidateQueries({ queryKey: DOWNLOADS_QUERY_KEY });
          }
        }),
      );
    }

    const sizeNote = totalSize ? ` · ${formatGb(totalSize)}` : '';
    toast.success(`Installing models${sizeNote}`, {
      message: 'Downloading in the background.',
    });

    onOpenChange(false);
    onComplete();
    void Promise.allSettled(tasks);
  };

  if (!open || !status?.needs_setup) return null;

  const sizeLabel = totalSize > 0 ? formatGb(totalSize) : '~5 GB';

  // The backend already judged every card against the machine's memory, so a
  // memory verdict here would restate its own decision. Disk is the one thing
  // it does not check, and the one thing that makes the install fail halfway.
  const totalGb = totalSize / 1_073_741_824;
  const freeGb = systemCapabilities?.available_disk_gb ?? null;
  const notEnoughDisk = freeGb != null && freeGb > 0 && totalGb > freeGb;

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        ref={contentRef}
        className="flex max-h-[85vh] flex-col gap-5 sm:max-w-[560px]"
        onOpenAutoFocus={(event) => {
          event.preventDefault();
          (chosenRef.current ?? contentRef.current)?.focus();
        }}
      >
        <DialogHeader className="shrink-0 space-y-2">
          <div className="mb-1 flex h-10 w-10 items-center justify-center rounded-xl bg-accent-muted text-accent">
            <Cpu className="h-5 w-5" strokeWidth={1.6} />
          </div>
          <DialogTitle>Set up AI</DialogTitle>
          <DialogDescription>
            {useKey
              ? 'Use your own API key — nothing is downloaded.'
              : 'Pick a local chat model for this computer. A search model is included.'}
          </DialogDescription>
        </DialogHeader>

        {useKey ? <ApiKeyForm onBack={() => setUseKey(false)} onDone={handleKeyDone} /> : <>
        <div className="-m-1 min-h-0 space-y-3 overflow-y-auto p-1">
          {loading && <p className="text-sm text-text-muted">Checking your hardware…</p>}

          {!loading && selected && (
            <div role="radiogroup" aria-label="Recommended for this computer" className="space-y-2">
              {recommendations.map((entry) => {
                const checked = entry.modelId === selected.modelId;
                return (
                  <label
                    key={entry.modelId}
                    className={cn(
                      'flex cursor-pointer items-start gap-3 rounded-lg border px-3.5 py-3 transition-colors duration-fast has-[:focus-visible]:ring-2 has-[:focus-visible]:ring-ring',
                      checked
                        ? 'border-accent bg-accent-muted/40'
                        : 'border-border-subtle hover:border-border-default hover:bg-surface-raised/60',
                    )}
                  >
                    <input
                      ref={checked ? chosenRef : undefined}
                      type="radio"
                      name="first-run-chat-model"
                      className="mt-1 accent-[hsl(var(--accent))] focus-visible:outline-hidden"
                      checked={checked}
                      onChange={() => setChosenId(entry.modelId)}
                    />
                    <RecommendationCardBody recommendation={entry} seesImages={seesImages(entry.modelId)} />
                  </label>
                );
              })}
            </div>
          )}

          {!loading && !status.chat_model && !error && (
            <p className="rounded-lg border border-border-subtle bg-[hsl(var(--text-primary)/0.025)] px-3.5 py-3 text-sm text-text-secondary">
              No local chat model fits this computer&apos;s memory. You can still install the embedding model for local search and connect a cloud API key or remote server for chat.
            </p>
          )}

          {!loading && status.embedding_model && (
            <div className="rounded-lg border border-border-subtle bg-[hsl(var(--text-primary)/0.025)] px-3.5">
              <BundleRow
                label="Embedding"
                name={status.embedding_model.display_name}
                bytes={status.embedding_model.estimated_size_bytes}
              />
            </div>
          )}

          {!loading && notEnoughDisk && freeGb != null && (
            <p className="text-sm text-danger-fg">
              Not enough free disk. Needs {totalGb.toFixed(1)} GB, {freeGb.toFixed(1)} GB free.
            </p>
          )}

          {error && (
            <p className="text-sm text-danger-fg">
              Couldn&apos;t prepare a recommendation. {error}
            </p>
          )}
        </div>

        <div className="flex shrink-0 flex-wrap items-center gap-x-4 gap-y-1 text-xs text-text-secondary">
          <button
            type="button"
            onClick={() => setUseKey(true)}
            className={FOOTER_LINK}
          >
            Use an API key instead
          </button>
          <button
            type="button"
            onClick={() => openSettingsTab('chat')}
            className={FOOTER_LINK}
          >
            Connect local server
          </button>
          <button
            type="button"
            onClick={() => openSettingsTab('models')}
            className={FOOTER_LINK}
          >
            See all models
          </button>
        </div>

        <DialogFooter className="shrink-0 border-t border-border-subtle pt-4">
          <div className="flex items-center justify-end gap-2">
            {/* Skipping never depends on the status, so a re-read never blocks
                it; only Install waits for the fresh recommendation. */}
            <Button type="button" variant="ghost" onClick={handleSkip}>
              Not now
            </Button>
            <Button
              type="button"
              onClick={handleAsyncEvent(handleInstall)}
              disabled={loading || !status.embedding_model || notEnoughDisk}
            >
              Install · {sizeLabel}
            </Button>
          </div>
        </DialogFooter>
        </>}
      </DialogContent>
    </Dialog>
  );
}

interface BundleRowProps {
  label: string;
  name: string;
  bytes: number;
}

function BundleRow({ label, name, bytes }: BundleRowProps) {
  return (
    <div className="flex items-baseline justify-between gap-3 border-b border-border-subtle py-2.5 last:border-b-0">
      <span className="w-20 shrink-0 text-xs text-text-muted">{label}</span>
      <span className="min-w-0 flex-1 truncate text-sm text-text-primary">{name}</span>
      <span className="shrink-0 whitespace-nowrap text-xs tabular-nums text-text-secondary">
        {formatGb(bytes)}
      </span>
    </div>
  );
}
