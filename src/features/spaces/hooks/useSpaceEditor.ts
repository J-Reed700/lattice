import { useEffect, useState } from 'react';

import { useSpaceMutations } from '@/features/spaces/api/queries';
import { useCreateSpace } from '@/features/spaces/hooks/useCreateSpace';
import {
  buildSpaceToolPreferencesJson,
  GENERAL_SPACE_ID,
  normalizeHexColor,
  parseSpaceToolPreferences,
} from '@/features/spaces/model/spaces';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import { toast } from '@/stores/toastStore';

const errorMessage = (error: unknown) => (error instanceof Error ? error.message : String(error));

/**
 * Creates spaces and edits the one selected in Chat: its name, look, prompt
 * and tools, and whether it is archived. A space has no model of its own: a
 * chat answers with its own choice or the Settings default. The drafts follow
 * the selected space; saving writes them all at once.
 */
export function useSpaceEditor() {
  const spaces = useConversationsStore((state) => state.spaces);
  const selectedSpaceId = useConversationsStore((state) => state.selectedSpaceId);
  const setSelectedSpace = useConversationsStore((state) => state.setSelectedSpace);
  const loadConversations = useConversationsStore((state) => state.loadConversations);
  const selectedSpace = spaces.find(space => space.id === selectedSpaceId) ?? null;
  const mutations = useSpaceMutations();
  const { createSpace: createSpaceRecord, isCreatingSpace } = useCreateSpace(spaces);
  const [isSpaceEditorOpen, setIsSpaceEditorOpen] = useState(false);
  const [spaceNameDraft, setSpaceNameDraft] = useState('');
  const [spaceDescriptionDraft, setSpaceDescriptionDraft] = useState('');
  const [spaceIconDraft, setSpaceIconDraft] = useState('');
  const [spaceAccentDraft, setSpaceAccentDraft] = useState('');
  const [spacePromptDraft, setSpacePromptDraft] = useState('');
  const [spaceKbDefault, setSpaceKbDefault] = useState(false);
  const [spaceStrictSourcesDefault, setSpaceStrictSourcesDefault] = useState(false);
  const [spaceWebDefault, setSpaceWebDefault] = useState(false);
  const [spaceDeepResearchDefault, setSpaceDeepResearchDefault] = useState(false);
  useEffect(() => {
    if (!selectedSpace) {
      setSpaceNameDraft('');
      setSpaceDescriptionDraft('');
      setSpaceIconDraft('');
      setSpaceAccentDraft('');
      setSpacePromptDraft('');
      setSpaceKbDefault(false);
      setSpaceStrictSourcesDefault(false);
      setSpaceWebDefault(false);
      setSpaceDeepResearchDefault(false);
      return;
    }

    const defaults = parseSpaceToolPreferences(selectedSpace.toolPreferencesJson);
    setSpaceNameDraft(selectedSpace.name);
    setSpaceDescriptionDraft(selectedSpace.description ?? '');
    setSpaceIconDraft(selectedSpace.icon ?? '');
    setSpaceAccentDraft(selectedSpace.accentColor ?? '');
    setSpacePromptDraft(selectedSpace.spacePrompt ?? '');
    setSpaceKbDefault(defaults.knowledgeBase);
    setSpaceStrictSourcesDefault(defaults.strictSources);
    setSpaceWebDefault(defaults.webSearch);
    setSpaceDeepResearchDefault(defaults.deepResearchMode);
  }, [selectedSpace]);

  /**
   * Creates a space named `requestedName` (made unique; blank picks "Space N"),
   * selects it and opens its editor. Resolves `true` once created.
   */
  const createSpace = async (requestedName: string): Promise<boolean> => {
    const created = await createSpaceRecord(requestedName);
    if (!created) return false;
    setSelectedSpace(created.id);
    await loadConversations({ spaceId: created.id });
    setIsSpaceEditorOpen(true);
    return true;
  };

  const saveSpaceEnvironment = async () => {
    if (!selectedSpace) return;
    const description = spaceDescriptionDraft.trim() || null;
    const icon = spaceIconDraft.trim() || null;
    const accentColor = normalizeHexColor(spaceAccentDraft);
    const spacePrompt = spacePromptDraft.trim() || null;
    try {
      await mutations.update.mutateAsync({
        spaceId: selectedSpace.id,
        name: spaceNameDraft.trim() || selectedSpace.name,
        description,
        icon,
        accentColor,
        spacePrompt,
        clearDescription: description === null,
        clearIcon: icon === null,
        // A colour that does not parse keeps the saved one; only a blank clears it.
        clearAccentColor: !spaceAccentDraft.trim(),
        clearSpacePrompt: spacePrompt === null,
        toolPreferencesJson: buildSpaceToolPreferencesJson({
          knowledgeBase: spaceKbDefault,
          strictSources: spaceStrictSourcesDefault,
          webSearch: spaceWebDefault,
          deepResearchMode: spaceDeepResearchDefault,
        }),
        isArchived: null,
        sortOrder: null,
      });
    } catch (error) {
      toast.error('Could not update space', { message: errorMessage(error) });
    }
  };

  const setSelectedSpaceArchived = async (archived: boolean) => {
    if (!selectedSpace || selectedSpace.id === GENERAL_SPACE_ID) return;
    try {
      await mutations.archive.mutateAsync({ spaceId: selectedSpace.id, archived });
      if (archived) {
        setIsSpaceEditorOpen(false);
        setSelectedSpace(null);
        await loadConversations({ spaceId: null });
      }
    } catch (error) {
      toast.error('Could not update space', { message: errorMessage(error) });
    }
  };

  const restoreArchivedSpace = async (spaceId: string) => {
    try {
      await mutations.archive.mutateAsync({ spaceId, archived: false });
    } catch (error) {
      toast.error('Could not update space', { message: errorMessage(error) });
    }
  };

  const toggleSpaceDeepResearchDefault = () => {
    const next = !spaceDeepResearchDefault;
    setSpaceDeepResearchDefault(next);
    if (next) {
      toast.warning('Space Deep Research default enabled', {
        message:
          'New turns in this space may take significantly longer because deep research performs recursive retrieval.',
        duration: 5000,
      });
    }
  };

  return {
    isSpaceEditorOpen,
    setIsSpaceEditorOpen,
    isCreatingSpace,
    isSavingSpace: mutations.update.isPending,
    isArchivingSpace: mutations.archive.isPending && mutations.archive.variables?.spaceId === selectedSpaceId,
    isRestoringSpace: mutations.archive.isPending && mutations.archive.variables?.spaceId !== selectedSpaceId,
    createSpace,
    saveSpaceEnvironment,
    setSelectedSpaceArchived,
    restoreArchivedSpace,
    toggleSpaceDeepResearchDefault,
    spaceNameDraft,
    setSpaceNameDraft,
    spaceDescriptionDraft,
    setSpaceDescriptionDraft,
    spaceIconDraft,
    setSpaceIconDraft,
    spaceAccentDraft,
    setSpaceAccentDraft,
    spacePromptDraft,
    setSpacePromptDraft,
    spaceKbDefault,
    setSpaceKbDefault,
    spaceStrictSourcesDefault,
    setSpaceStrictSourcesDefault,
    spaceWebDefault,
    setSpaceWebDefault,
    spaceDeepResearchDefault,
    setSpaceDeepResearchDefault,
  };
}
