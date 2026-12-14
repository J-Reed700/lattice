/**
 * Prompts & Verification sections — response claim verification and prompt templates.
 *
 * Exported both as orthogonal sections composed inside `TuningTab` and via
 * `PromptsTab` for standalone section rendering.
 */

import { useEffect, useState } from 'react';

import { PageHeader, SettingsRow, SettingsSection, Switch, Textarea } from '@/components/ui';
import { toast } from '@/stores/toastStore';
import type { LLMSettings as ApiLLMSettings } from '@/types/api/settings';

import { SWITCH_CLASS } from './shared';
import { useLlmSettings } from './useLlmSettings';
import {
  RangeStepperControl,
  SettingsNumberField,
  type NumericSettingSpec,
} from '../SettingControls';

type VerificationSettings = ApiLLMSettings['verification'];

const VERIFICATION_DEFAULTS: VerificationSettings = {
  enabled: true,
  temperature: 0,
  topP: 1,
  topK: 1,
};

type VerificationNumericKey = 'temperature' | 'topP' | 'topK';

type VerificationFieldConfig = NumericSettingSpec & {
  key: VerificationNumericKey;
  label: string;
  toastLabel: string;
  inputId: string;
  min: number;
  step: number;
};

const VERIFICATION_FIELDS: VerificationFieldConfig[] = [
  {
    key: 'temperature',
    label: 'Verification temperature',
    toastLabel: 'Temperature',
    inputId: 'verification-temperature',
    min: 0,
    max: 2,
    step: 0.05,
    decimals: 2,
  },
  {
    key: 'topP',
    label: 'Verification top P',
    toastLabel: 'Top P',
    inputId: 'verification-top-p',
    min: 0,
    max: 1,
    step: 0.05,
    decimals: 2,
  },
  {
    key: 'topK',
    label: 'Verification top K',
    toastLabel: 'Top K',
    inputId: 'verification-top-k',
    min: 0,
    step: 1,
    integer: true,
  },
];

export function VerificationSection({
  llmSettings,
  saveLlmUpdates,
}: {
  llmSettings: ApiLLMSettings;
  saveLlmUpdates: (updates: Partial<ApiLLMSettings>) => Promise<boolean>;
}) {
  const [verificationDraft, setVerificationDraft] = useState({
    temperature: llmSettings.verification?.temperature ?? VERIFICATION_DEFAULTS.temperature,
    topP: llmSettings.verification?.topP ?? VERIFICATION_DEFAULTS.topP,
    topK: llmSettings.verification?.topK ?? VERIFICATION_DEFAULTS.topK,
  });

  useEffect(() => {
    const verification = llmSettings.verification;
    setVerificationDraft({
      temperature: verification?.temperature ?? VERIFICATION_DEFAULTS.temperature,
      topP: verification?.topP ?? VERIFICATION_DEFAULTS.topP,
      topK: verification?.topK ?? VERIFICATION_DEFAULTS.topK,
    });
  }, [llmSettings.verification]);

  const verificationEnabled = llmSettings.verification?.enabled ?? true;

  const handleVerificationToggle = async (enabled: boolean) => {
    if ((llmSettings.verification?.enabled ?? true) === enabled) return;

    const ok = await saveLlmUpdates({
      verification: {
        ...(llmSettings.verification || VERIFICATION_DEFAULTS),
        enabled,
      },
    });

    if (ok) {
      toast.success(enabled ? 'Response verification enabled' : 'Response verification disabled');
    }
  };

  const saveVerificationField = async (field: VerificationFieldConfig, normalized: number) => {
    setVerificationDraft((previous) => ({ ...previous, [field.key]: normalized }));
    if (llmSettings.verification?.[field.key] === normalized) return;

    const ok = await saveLlmUpdates({
      verification: {
        ...(llmSettings.verification || VERIFICATION_DEFAULTS),
        [field.key]: normalized,
      },
    });

    if (ok) {
      toast.success(`${field.toastLabel} saved`);
    }
  };

  return (
    <SettingsSection title="Verification">
      <SettingsRow
        label="Verify responses"
        hint="Marks verified and unverified claims in assistant messages."
      >
        <Switch
          className={SWITCH_CLASS}
          checked={verificationEnabled}
          onCheckedChange={(checked) => void handleVerificationToggle(checked)}
          aria-label="Verify responses"
        />
      </SettingsRow>

      {VERIFICATION_FIELDS.map((field) => (
        <SettingsRow key={field.key} label={field.label} htmlFor={field.inputId}>
          {field.max !== undefined ? (
            <RangeStepperControl
              id={field.inputId}
              label={field.label}
              min={field.min}
              max={field.max}
              step={field.step}
              integer={field.integer}
              decimals={field.decimals}
              disabled={!verificationEnabled}
              value={verificationDraft[field.key]}
              onDraftChange={(next) =>
                setVerificationDraft((previous) => ({ ...previous, [field.key]: next }))
              }
              onCommit={(next) => void saveVerificationField(field, next)}
            />
          ) : (
            <SettingsNumberField
              id={field.inputId}
              min={field.min}
              step={field.step}
              integer={field.integer}
              decimals={field.decimals}
              disabled={!verificationEnabled}
              value={verificationDraft[field.key]}
              onDraftChange={(next) =>
                setVerificationDraft((previous) => ({
                  ...previous,
                  [field.key]: next,
                }))
              }
              onCommit={(next) => void saveVerificationField(field, next)}
            />
          )}
        </SettingsRow>
      ))}

      <p className="py-2.5 text-xs leading-relaxed text-text-muted">
        A verdict is a classification, not creative writing. Temperature 0 keeps the judge
        deterministic so the same claim against the same passage gets a consistent answer.
      </p>
    </SettingsSection>
  );
}

export function PromptTemplatesSection({
  llmSettings,
  saveLlmUpdates,
}: {
  llmSettings: ApiLLMSettings;
  saveLlmUpdates: (updates: Partial<ApiLLMSettings>) => Promise<boolean>;
}) {
  const [systemPromptDraft, setSystemPromptDraft] = useState(
    llmSettings.prompts?.systemPrompt || '',
  );
  const [greetingPromptDraft, setGreetingPromptDraft] = useState(
    llmSettings.prompts?.greetingPromptTemplate || '',
  );
  const [ragPromptDraft, setRagPromptDraft] = useState(
    llmSettings.prompts?.ragPromptTemplate || '',
  );
  const [noContextPromptDraft, setNoContextPromptDraft] = useState(
    llmSettings.prompts?.noContextPromptTemplate || '',
  );

  useEffect(() => {
    if (!llmSettings.prompts) return;
    setSystemPromptDraft(llmSettings.prompts.systemPrompt || '');
    setGreetingPromptDraft(llmSettings.prompts.greetingPromptTemplate || '');
    setRagPromptDraft(llmSettings.prompts.ragPromptTemplate || '');
    setNoContextPromptDraft(llmSettings.prompts.noContextPromptTemplate || '');
  }, [llmSettings.prompts]);

  if (!llmSettings.prompts) return null;

  const savePromptField = async (key: keyof ApiLLMSettings['prompts'], value: string) => {
    const trimmed = value.trim();
    if (trimmed === llmSettings.prompts[key]) return;
    await saveLlmUpdates({
      prompts: {
        ...llmSettings.prompts,
        [key]: trimmed,
      },
    });
  };

  const templates: Array<{
    key: keyof ApiLLMSettings['prompts'];
    label: string;
    value: string;
    setValue: (next: string) => void;
    rows: number;
  }> = [
    {
      key: 'systemPrompt',
      label: 'System prompt',
      value: systemPromptDraft,
      setValue: setSystemPromptDraft,
      rows: 4,
    },
    {
      key: 'greetingPromptTemplate',
      label: 'Greeting',
      value: greetingPromptDraft,
      setValue: setGreetingPromptDraft,
      rows: 3,
    },
    {
      key: 'ragPromptTemplate',
      label: 'With documents',
      value: ragPromptDraft,
      setValue: setRagPromptDraft,
      rows: 6,
    },
    {
      key: 'noContextPromptTemplate',
      label: 'Without documents',
      value: noContextPromptDraft,
      setValue: setNoContextPromptDraft,
      rows: 4,
    },
  ];

  return (
    <SettingsSection title="Prompt templates">
      {templates.map((template) => {
        const inputId = `prompt-${String(template.key)}`;
        return (
          <SettingsRow key={template.key} label={template.label} htmlFor={inputId} stacked>
            <Textarea
              id={inputId}
              value={template.value}
              onChange={(e) => template.setValue(e.target.value)}
              onBlur={() => void savePromptField(template.key, template.value)}
              rows={template.rows}
              className="font-mono text-xs"
            />
          </SettingsRow>
        );
      })}
    </SettingsSection>
  );
}

export function PromptsTab() {
  const { llmSettings, isLoading, saveLlmUpdates } = useLlmSettings();

  if (isLoading || !llmSettings) {
    return (
      <>
        <PageHeader
          title="Prompts"
          description="Guide how Lattice responds and checks its answers."
        />
        <p className="text-sm text-text-muted">Loading…</p>
      </>
    );
  }

  return (
    <>
      <PageHeader
        title="Prompts"
        description="Guide how Lattice responds and checks its answers."
      />
      <VerificationSection llmSettings={llmSettings} saveLlmUpdates={saveLlmUpdates} />
      <PromptTemplatesSection llmSettings={llmSettings} saveLlmUpdates={saveLlmUpdates} />
    </>
  );
}
