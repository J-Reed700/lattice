/**
 * Tuning — conversation memory, response verification, model sampling,
 * thinking, system/RAG prompt templates, and advanced router & tool templates.
 */

import { useEffect, useState } from 'react';

import { ChevronRight } from 'lucide-react';

import { PageHeader } from '@/components/ui';
import type { LLMSettings as ApiLLMSettings } from '@/types/api/settings';

import { ConversationMemorySection } from './ConversationMemorySection';
import { PromptTemplatesSection, VerificationSection } from './PromptsTab';
import { RouterTuningSection } from './RouterTuningSection';
import { RuntimeTuningSection } from './RuntimeTuningSection';
import { ThinkingSection } from './ThinkingSection';
import { ToolOutputTuningSection } from './ToolOutputTuningSection';
import { useLlmSettings } from './useLlmSettings';

export function TuningTab() {
  const { llmSettings, isLoading, saveLlmUpdates } = useLlmSettings();

  const [runtimeDraft, setRuntimeDraft] = useState({
    temperature: 0.7,
    topP: 0.8,
    topK: 20,
    repeatPenalty: 1.0,
    presencePenalty: 1.5,
    maxTokens: 128000,
    contextWindow: 131072,
    timeoutSeconds: 30,
  });
  const [routerDraft, setRouterDraft] = useState<ApiLLMSettings['router'] | null>(null);
  const [toolOutputDraft, setToolOutputDraft] = useState<ApiLLMSettings['toolOutput'] | null>(null);

  useEffect(() => {
    if (!llmSettings) return;
    setRuntimeDraft({
      temperature: llmSettings.temperature,
      topP: llmSettings.topP,
      topK: llmSettings.topK,
      repeatPenalty: llmSettings.repeatPenalty,
      presencePenalty: llmSettings.presencePenalty,
      maxTokens: llmSettings.maxTokens,
      contextWindow: llmSettings.contextWindow,
      timeoutSeconds: llmSettings.timeoutSeconds,
    });
    setRouterDraft(llmSettings.router);
    setToolOutputDraft(llmSettings.toolOutput);
  }, [llmSettings]);

  if (isLoading || !llmSettings || !routerDraft || !toolOutputDraft) {
    return (
      <>
        <PageHeader
          title="Tuning"
          description="Control conversation memory, verification, reasoning, sampling, and prompts."
        />
        <p className="text-sm text-text-muted">Loading…</p>
      </>
    );
  }

  return (
    <>
      <PageHeader
        title="Tuning"
        description="Control conversation memory, verification, reasoning, sampling, and prompts."
      />

      <ConversationMemorySection llmSettings={llmSettings} saveLlmUpdates={saveLlmUpdates} />

      <VerificationSection llmSettings={llmSettings} saveLlmUpdates={saveLlmUpdates} />

      <RuntimeTuningSection
        llmSettings={llmSettings}
        runtimeDraft={runtimeDraft}
        setRuntimeDraft={setRuntimeDraft}
        saveLlmUpdates={saveLlmUpdates}
      />

      <ThinkingSection llmSettings={llmSettings} saveLlmUpdates={saveLlmUpdates} />

      <PromptTemplatesSection llmSettings={llmSettings} saveLlmUpdates={saveLlmUpdates} />

      <details className="group mt-6 rounded-xl border border-border-subtle bg-surface/40 px-5 py-3">
        <summary className="flex cursor-pointer list-none items-center justify-between gap-3 py-1.5 text-sm font-medium text-text-primary select-none">
          <div>
            <div>Advanced routing &amp; tool templates</div>
            <p className="mt-0.5 text-xs font-normal text-text-muted">
              Follow-up router parameters and how tool results are formatted in prompts.
            </p>
          </div>
          <ChevronRight
            className="h-4 w-4 shrink-0 text-text-muted transition-transform duration-fast group-open:rotate-90"
            aria-hidden="true"
          />
        </summary>
        <div className="pt-4">
          <RouterTuningSection
            llmSettings={llmSettings}
            routerDraft={routerDraft}
            setRouterDraft={setRouterDraft}
            saveLlmUpdates={saveLlmUpdates}
          />

          <ToolOutputTuningSection
            llmSettings={llmSettings}
            toolOutputDraft={toolOutputDraft}
            setToolOutputDraft={setToolOutputDraft}
            saveLlmUpdates={saveLlmUpdates}
          />
        </div>
      </details>
    </>
  );
}
