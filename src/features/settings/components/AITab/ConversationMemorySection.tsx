import { SettingsRow, SettingsSection, Switch } from '@/components/ui';
import { toast } from '@/stores/toastStore';
import type { LLMSettings as ApiLLMSettings } from '@/types/api/settings';

import { SWITCH_CLASS } from './shared';

export function ConversationMemorySection({
  llmSettings,
  saveLlmUpdates,
}: {
  llmSettings: ApiLLMSettings;
  saveLlmUpdates: (updates: Partial<ApiLLMSettings>) => Promise<boolean>;
}) {
  const boundedMemoryEnabled = llmSettings.boundedConversationMemory ?? true;

  const handleToggle = async (enabled: boolean) => {
    if (boundedMemoryEnabled === enabled) return;
    const ok = await saveLlmUpdates({ boundedConversationMemory: enabled });
    if (ok) {
      toast.success(enabled ? 'Conversation memory on' : 'Conversation memory off', {
        message: enabled
          ? 'New messages will be scanned for requirements, each kept with its source quotation.'
          : 'Nothing new will be recorded, and nothing recorded is added to prompts.',
      });
    }
  };

  return (
    <SettingsSection title="Memory">
      <SettingsRow
        label="Remember requirements in a conversation"
        hint="Records constraints, decisions, and goals with the quotation they came from, and adds active requirements to each prompt."
      >
        <Switch
          className={SWITCH_CLASS}
          checked={boundedMemoryEnabled}
          onCheckedChange={(checked) => void handleToggle(checked)}
          aria-label="Remember requirements in a conversation"
        />
      </SettingsRow>
    </SettingsSection>
  );
}
