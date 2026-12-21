/**
 * Read aloud settings: the two on-device downloads, which voice reads, and
 * how fast. The voice and pace are UI-only preferences, kept in the speech
 * feature's store.
 */

import { useState } from 'react';

import { useQueryClient } from '@tanstack/react-query';
import { Pause, Volume2 } from 'lucide-react';

import { Button, PageHeader, SettingsRow, SettingsSection } from '@/components/ui';
import { useApi } from '@/contexts/ApiContext';
import { DownloadFailure } from '@/features/model/components/Downloads/DownloadFailure';
import { InlineDownloadStatus } from '@/features/model/components/Downloads/InlineDownloadStatus';
import { InstalledDownload } from '@/features/model/components/Downloads/InstalledDownload';
import { useAggregatedDownloads } from '@/features/model/hooks/useAggregatedDownloads';
import { useDownloadPhase } from '@/features/model/hooks/useDownloadPhase';
import { useDownloadState } from '@/features/model/hooks/useDownloadState';
import { useRemoveDownloadedModel } from '@/features/model/hooks/useRemoveDownloadedModel';
import {
  SPEECH_STATUS_QUERY_KEY,
  stopSpeaking,
  useSpeaker,
  useSpeechPlayback,
  useSpeechStatusQuery,
} from '@/features/speech/hooks/useSpeech';
import { SPEEDS, useSpeechPrefsStore } from '@/features/speech/stores/speechPrefsStore';
import type { SpeechAccentDto } from '@/lib/bindings';
import { cn } from '@/lib/utils';
import { useToastStore } from '@/stores/toastStore';
import { formatBytes } from '@/utils/formatters';

import { ListeningModelSection } from './ListeningModelSection';
import { SettingsSelect } from './SettingControls';
import { startModelDownload } from '../hooks/startModelDownload';

const previewId = (voice: string) => `preview:${voice}`;

const ACCENTS: { accent: SpeechAccentDto; label: string }[] = [
  { accent: 'british', label: 'British English' },
  { accent: 'american', label: 'American English' },
];

interface DownloadRowProps {
  modelId: string;
  name: string;
  hint: string;
  /** What removing it frees, in bytes. */
  bytes: number;
  /** What stops working once it is removed. */
  removeConsequence: string;
  ready: boolean;
  /** The speech status has been re-read since this page opened. */
  statusFetched: boolean;
  refreshStatus: () => unknown;
}

/** One catalog entry: its download, its progress, or that it is here. */
function DownloadRow({
  modelId,
  name,
  hint,
  bytes,
  removeConsequence,
  ready,
  statusFetched,
  refreshStatus,
}: DownloadRowProps) {
  const api = useApi();
  const queryClient = useQueryClient();
  const addToast = useToastStore((state) => state.addToast);
  const { getDownloadsByModel, downloadsSettled } = useDownloadState();
  const removeModel = useRemoveDownloadedModel();
  const [starting, setStarting] = useState(false);

  const { aggregated, standalone } = useAggregatedDownloads(getDownloadsByModel(modelId));
  const download = aggregated[0] ?? standalone[0] ?? null;
  const phase = useDownloadPhase({ ready, download, poll: refreshStatus });

  const startDownload = async () => {
    setStarting(true);
    try {
      await startModelDownload(
        {
          metadata: { id: modelId, name, category: 'Speech', embedding_compatibility: null },
          addToast,
          queryClient,
        },
        api,
      );
      await queryClient.invalidateQueries({ queryKey: SPEECH_STATUS_QUERY_KEY });
    } finally {
      setStarting(false);
    }
  };

  return (
    <SettingsRow label={name} hint={hint}>
      {ready ? (
        <InstalledDownload
          name={name}
          consequence={removeConsequence}
          size={formatBytes(bytes)}
          onRemove={async () => {
            // A preview mid-sentence would fail once its files are gone.
            stopSpeaking();
            await removeModel(modelId, SPEECH_STATUS_QUERY_KEY);
          }}
        />
      ) : (phase === 'live' || phase === 'finishing') && download ? (
        <InlineDownloadStatus
          download={download}
          finishing={phase === 'finishing'}
          label={`Downloading ${name}`}
        />
      ) : (
        <div className="flex flex-col items-end gap-1">
          <Button
            type="button"
            aria-label={`Download ${name}`}
            disabled={starting || !statusFetched || !downloadsSettled}
            onClick={() => void startDownload()}
          >
            {starting ? 'Starting…' : 'Download'}
          </Button>
          <DownloadFailure download={download} />
        </div>
      )}
    </SettingsRow>
  );
}

export function ReadAloudTab() {
  const { voice, speed, setVoice, setSpeed } = useSpeechPrefsStore();
  const speak = useSpeaker();
  const playback = useSpeechPlayback();
  const { data: speech, isError, refetch, isFetchedAfterMount } = useSpeechStatusQuery({
    refetchOnMount: 'always',
  });

  const preview = (id: string, name: string) => {
    if (playback.sourceId === previewId(id)) return;
    void speak(previewId(id), [`Hello, I'm ${name}. I can read your answers and lessons aloud.`], id);
  };

  return (
    <>
      <PageHeader
        title="Voice"
        description="On-device speech synthesis for reading aloud and Whisper transcription for voice input."
      />

      <SettingsSection title="Voice model">
        {isError ? (
          <p role="alert" className="py-3 text-sm text-danger-fg">
            Couldn&apos;t check the voice model.{' '}
            <button type="button" className="underline" onClick={() => void refetch()}>
              Try again
            </button>
          </p>
        ) : speech ? (
          <>
            <DownloadRow
              modelId={speech.modelId}
              name={speech.modelName}
              ready={speech.modelReady}
              statusFetched={isFetchedAfterMount}
              refreshStatus={refetch}
              bytes={speech.downloadBytes}
              removeConsequence="Read aloud stops working until you download this voice model again. The expanded voice pack also depends on it."
              hint={`${formatBytes(speech.downloadBytes)} download, runs offline. ${speech.license} license.`}
            />
            <DownloadRow
              modelId={speech.voicePack.modelId}
              name={speech.voicePack.modelName}
              ready={speech.voicePack.ready}
              statusFetched={isFetchedAfterMount}
              refreshStatus={refetch}
              bytes={speech.voicePack.downloadBytes}
              removeConsequence="Removes American English and British male voices; the default British female voices remain."
              hint={`Adds American English and British male voices (${formatBytes(speech.voicePack.downloadBytes)} additional download; ${speech.modelName} is reused).`}
            />
          </>
        ) : (
          <SettingsRow label="Kokoro" hint="Checking on-device speech model availability.">
            <span className="text-xs text-text-muted">Checking…</span>
          </SettingsRow>
        )}
      </SettingsSection>

      <SettingsSection
        title="Speaking voice"
        description="Quality grades (A–F) reflect the amount and clarity of each voice's training audio."
      >
        <div role="radiogroup" aria-label="Voice">
          {speech &&
            ACCENTS.map(({ accent, label }) => (
              <div key={accent} role="group" aria-label={label} className="mb-4 last:mb-0">
                <h4 className="pt-3 pb-1 text-xs font-medium text-text-secondary">{label}</h4>
                {speech.voices
                  .filter((option) => option.accent === accent)
                  .map((option) => {
                    const previewing =
                      playback.sourceId === previewId(option.id) && playback.status !== 'idle';
                    const isSelected = voice === option.id;
                    return (
                      <div
                        key={option.id}
                        className={cn(
                          'flex items-center justify-between gap-4 border-b border-border-subtle py-2.5 transition-colors duration-fast',
                          isSelected && 'bg-[hsl(var(--accent)/0.04)]',
                        )}
                      >
                        <label
                          className={cn(
                            'flex min-w-0 flex-1 items-center gap-3 text-sm',
                            // Muted rather than faded: the row still has to say why it can't be picked.
                            option.downloaded ? 'cursor-pointer text-text-primary' : 'cursor-not-allowed text-text-muted',
                          )}
                        >
                          <span className="relative flex h-4 w-4 shrink-0 items-center justify-center">
                            <input
                              type="radio"
                              name="speech-voice"
                              value={option.id}
                              checked={isSelected}
                              disabled={!option.downloaded}
                              onChange={() => setVoice(option.id)}
                              className="peer sr-only"
                            />
                            <span
                              aria-hidden="true"
                              className={cn(
                                'flex h-4 w-4 items-center justify-center rounded-full border transition-colors duration-fast',
                                'peer-focus-visible:ring-2 peer-focus-visible:ring-ring peer-focus-visible:ring-offset-2 peer-focus-visible:ring-offset-bg',
                                isSelected
                                  ? 'border-accent bg-accent/10'
                                  : 'border-border-strong bg-surface',
                                !option.downloaded && 'opacity-50',
                              )}
                            >
                              {isSelected ? (
                                <span className="h-2 w-2 rounded-full bg-accent" />
                              ) : null}
                            </span>
                          </span>
                          <span className="truncate font-medium">
                            {option.name}{' '}
                            <span className="font-normal text-xs text-text-muted">
                              {option.gender === 'female' ? 'Female' : 'Male'} · grade{' '}
                              {option.grade}
                              {option.id === speech.defaultVoice ? ' · default' : ''}
                              {option.downloaded ? '' : ' · not downloaded'}
                            </span>
                          </span>
                        </label>
                        <Button
                          type="button"
                          variant="ghost"
                          size="sm"
                          disabled={!option.downloaded}
                          aria-label={
                            previewing
                              ? `Stop the ${option.name} preview`
                              : `Preview ${option.name}`
                          }
                          onClick={() =>
                            previewing
                              ? stopSpeaking(previewId(option.id))
                              : preview(option.id, option.name)
                          }
                        >
                          {previewing ? (
                            <Pause className="h-3.5 w-3.5" aria-hidden="true" />
                          ) : (
                            <Volume2 className="h-3.5 w-3.5" aria-hidden="true" />
                          )}
                          {previewing ? 'Stop' : 'Preview'}
                        </Button>
                      </div>
                    );
                  })}
              </div>
            ))}
        </div>
      </SettingsSection>

      <SettingsSection title="Pace">
        <SettingsRow
          label="Speed"
          hint="How fast the voice reads. 1× is its natural pace."
          htmlFor="speech-speed"
        >
          <div className="w-32">
            <SettingsSelect
              id="speech-speed"
              value={String(speed)}
              onValueChange={(next) => setSpeed(Number(next))}
              options={SPEEDS.map((option) => ({
                value: String(option),
                label: `${option}×`,
              }))}
            />
          </div>
        </SettingsRow>
      </SettingsSection>

      <ListeningModelSection />
    </>
  );
}
