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
          ? 'Key facts and preferences will be remembered in replies.'
          : 'Saved items won’t be used in replies.',
      });
    }
  };

  return (
    <SettingsSection title="Memory">
      <SettingsRow
        label="Remember requirements in a conversation"
        hint="Saves key constraints, decisions, and goals for future replies."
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
