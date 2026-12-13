// Main chat components
export { ChatView } from '@/features/chat/components/ChatView';
export { ChatPanel } from '@/features/chat/components/ChatPanel';
export { ConversationSidebar } from '@/features/chat/components/ConversationSidebar';
export { ConversationSpotlight } from '@/features/chat/components/ConversationSpotlight';
export { ConversationLinkedDocumentsPanel } from '@/features/chat/components/ConversationLinkedDocumentsPanel';
export { ConversationMemoryPanel } from '@/features/chat/components/ConversationMemoryPanel';
export { Message } from '@/features/chat/components/Message';

// Utility components
export { ChatDropStaging } from '@/features/chat/components/ChatDropStaging';
export { ChatModelNotice } from '@/features/chat/components/ChatModelNotice';
export { ChatStarters } from '@/features/chat/components/ChatStarters';
export { MessageEditor } from '@/features/chat/components/MessageEditor';
export { ModelPickerPopover } from '@/features/chat/components/ModelPickerPopover';
export { useChatFileDrop } from '@/features/chat/hooks/useChatFileDrop';
export type { StagedFile } from '@/features/chat/hooks/useChatFileDrop';
export {
  isReferencedSource,
  isVaultNoteSource,
  provenanceLabel,
  sourceProvenance,
} from '@/features/chat/model/sourceProvenance';
export type { SourceProvenance } from '@/features/chat/model/sourceProvenance';

// What a tangent on code reuses (src/features/code-tangents): the tangent's own conversation, the dock and panel
// it opens in, the chat inside it, and the list a parent thread is found in.
export type { ChatPanelProps } from '@/features/chat/components/ChatPanel';
export { TangentConversation } from '@/features/chat/components/tangents/TangentConversation';
export { TangentDock, TangentExpandButton } from '@/features/chat/components/tangents/TangentDock';
export { TangentPanel } from '@/features/chat/components/tangents/TangentPanel';
export { fetchConversationList } from '@/features/chat/api/conversationQueryData';
export { conversationUiStore } from '@/features/chat/stores/conversationUiStore';

// Shared bound-chat column & thread management (Explorer, Review) and Review's thread host bridge.
export { BoundChatColumn } from '@/features/chat/components/BoundChatColumn';
export type { BoundChatColumnProps, BoundChatThreads } from '@/features/chat/components/BoundChatColumn';
export { ChatExpandButton } from '@/features/chat/components/ChatExpandButton';
export type { ChatExpandButtonProps } from '@/features/chat/components/ChatExpandButton';
export {
  CHAT_EXPAND_ACTION_LABEL,
  CHAT_EXPAND_STAGES,
  DEFAULT_CHAT_EXPAND_STAGE,
  chatExpandActionLabel,
  cycleChatExpandStage,
  halfChatWidthPx,
  isChatExpanded,
  isChatWidescreen,
} from '@/features/chat/model/chatExpand';
export type { ChatExpandStage } from '@/features/chat/model/chatExpand';
export { useBoundThread } from '@/features/chat/hooks/useBoundThread';
export type { BoundThreads, UseBoundThreadOptions } from '@/features/chat/hooks/useBoundThread';
export { useRenameConversation } from '@/features/chat/hooks/useRenameConversation';
export {
  isReviewHostingRoot,
  revealInReview,
  revealOnDiskInReview,
  reviewFocusFor,
  setReviewThreadHost,
} from '@/features/chat/model/reviewThreadHost';
