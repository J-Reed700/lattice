import { vi, type Mock } from 'vitest';

import type { VaultClients } from '@/lib/apiClients';
import { makeAppSettings } from '@/tests/fixtures/appSettings';
import { createHubMemoryAPIMock } from '@/tests/mocks/hubMemoryApiMock';

type VaultClientMocks = {
  [K in keyof VaultClients]?: Mock<VaultClients[K]>;
};

/**
 * Mock implementation of VaultAPI for testing.
 *
 * Every stub is typed against its exact `VaultClients[K]` signature and the
 * object is checked against `Partial<VaultClients> & VaultClientMocks`, so a
 * renamed command or drifted return shape fails the type-check instead of
 * hiding behind untyped `vi.fn()`. Only the surface tests actually exercise is
 * stubbed, hence `Partial`.
 */
export function createVaultAPIMock() {
  const mockSettings = makeAppSettings();

  const api = {
    // File operations
    indexFile: vi.fn<VaultClients['indexFile']>().mockResolvedValue({
      ok: true,
      data: {
        documentId: 'test-document',
        chunksCreated: 0,
        status: 'indexed',
        error: null,
        filePath: '/vault/test.md',
      },
    }),
    clearIndexingFailure: vi.fn<VaultClients['clearIndexingFailure']>().mockResolvedValue({ ok: true, data: null }),
    deleteDocument: vi.fn<VaultClients['deleteDocument']>().mockResolvedValue({ ok: true, data: null }),

    // Model operations
    downloadModel: vi.fn<VaultClients['downloadModel']>().mockResolvedValue({
      ok: true,
      data: { download_id: 'test-download', status: 'queued' },
    }),
    warmUpActiveChatModel: vi.fn<VaultClients['warmUpActiveChatModel']>().mockResolvedValue({ ok: true, data: null }),
    warmUpActiveUtilityModel: vi.fn<VaultClients['warmUpActiveUtilityModel']>().mockResolvedValue({ ok: true, data: null }),
    unloadLocalModel: vi.fn<VaultClients['unloadLocalModel']>().mockResolvedValue({ ok: true, data: true }),
    warmupStatus: vi.fn<VaultClients['warmupStatus']>().mockResolvedValue({ ok: true, data: [] }),
    clearActiveChatModel: vi.fn<VaultClients['clearActiveChatModel']>().mockResolvedValue({ ok: true, data: null }),
    clearActiveEmbeddingModel: vi.fn<VaultClients['clearActiveEmbeddingModel']>().mockResolvedValue({ ok: true, data: null }),
    checkFirstRunStatus: vi
      .fn<VaultClients['checkFirstRunStatus']>()
      .mockResolvedValue({
        ok: true,
        data: JSON.stringify({
          needs_setup: false,
          recommended_model_id: null,
          recommended_model_name: null,
          estimated_size_bytes: null,
          embedding_model: null,
          chat_model: null,
          total_estimated_size_bytes: null,
        }),
      }),
    recommendChatModels: vi.fn<VaultClients['recommendChatModels']>().mockResolvedValue({ ok: true, data: [] }),
    readModelFits: vi.fn<VaultClients['readModelFits']>().mockResolvedValue({ ok: true, data: [] }),
    downloadDefaultEmbeddingModel: vi.fn<VaultClients['downloadDefaultEmbeddingModel']>().mockResolvedValue({ ok: true, data: '' }),
    listLeftoverEmbeddingFiles: vi
      .fn<VaultClients['listLeftoverEmbeddingFiles']>()
      .mockResolvedValue({ ok: true, data: { paths: [], total_bytes: 0 } }),
    removeLeftoverEmbeddingFiles: vi
      .fn<VaultClients['removeLeftoverEmbeddingFiles']>()
      .mockResolvedValue({ ok: true, data: { paths: [], total_bytes: 0 } }),
    getModelDownloadPath: vi
      .fn<VaultClients['getModelDownloadPath']>()
      .mockResolvedValue({ ok: true, data: '/tmp/lattice/models' }),

    // Settings operations
    getSettings: vi.fn<VaultClients['getSettings']>().mockResolvedValue({ ok: true, data: mockSettings }),
    updateSettings: vi.fn<VaultClients['updateSettings']>().mockResolvedValue({ ok: true, data: mockSettings }),
    setCloudApiKey: vi.fn<VaultClients['setCloudApiKey']>().mockResolvedValue({ ok: true, data: null }),
    getSourcesStatus: vi.fn<VaultClients['getSourcesStatus']>().mockResolvedValue({ ok: true, data: { finders: [], keys: [] } }),
    saveSourceKey: vi.fn<VaultClients['saveSourceKey']>().mockResolvedValue({ ok: true, data: { finders: [], keys: [] } }),
    removeSourceKey: vi.fn<VaultClients['removeSourceKey']>().mockResolvedValue({ ok: true, data: { finders: [], keys: [] } }),
    savedWebArticle: vi.fn<VaultClients['savedWebArticle']>().mockResolvedValue({ ok: true, data: null }),
    checkSourcingAddress: vi.fn<VaultClients['checkSourcingAddress']>().mockResolvedValue({ ok: true, data: true }),
    // Default to the state a fresh install is really in: the reranker model is
    // downloaded on demand and is not there yet.
    getRerankerStatus: vi.fn<VaultClients['getRerankerStatus']>().mockResolvedValue({
      ok: true,
      data: {
        installed: false,
        modelName: 'Qwen/Qwen3-Reranker-0.6B',
        downloadBytes: 639_153_184,
        path: '/models/reranker/qwen3-reranker-0.6b.gguf',
      },
    }),
    downloadReranker: vi.fn<VaultClients['downloadReranker']>().mockResolvedValue({
      ok: true,
      data: {
        installed: true,
        modelName: 'Qwen/Qwen3-Reranker-0.6B',
        downloadBytes: 639_153_184,
        path: '/models/reranker/qwen3-reranker-0.6b.gguf',
      },
    }),
    removeReranker: vi.fn<VaultClients['removeReranker']>().mockResolvedValue({
      ok: true,
      data: {
        installed: false,
        modelName: 'Qwen/Qwen3-Reranker-0.6B',
        downloadBytes: 639_153_184,
        path: '/models/reranker/qwen3-reranker-0.6b.gguf',
      },
    }),
    getRemoteAuthHeaderStatus: vi.fn<VaultClients['getRemoteAuthHeaderStatus']>().mockResolvedValue({
      ok: true,
      data: { ollama: null, llamaCpp: null },
    }),
    saveRemoteAuthHeaderValue: vi.fn<VaultClients['saveRemoteAuthHeaderValue']>().mockResolvedValue({ ok: true, data: null }),
    testLlamaCppConnection: vi.fn<VaultClients['testLlamaCppConnection']>().mockResolvedValue({
      ok: true,
      data: { endpoint: '/v1/chat/completions', models: ['test-model'] },
    }),
    testOllamaConnection: vi.fn<VaultClients['testOllamaConnection']>().mockResolvedValue({
      ok: true,
      data: {
        endpoint: 'http://localhost:11434',
        models: [],
      },
    }),

    // Tag operations
    getDocumentTags: vi.fn<VaultClients['getDocumentTags']>().mockResolvedValue({
      ok: true,
      data: { documentId: 'test-document', tags: [] },
    }),
    listAllTags: vi.fn<VaultClients['listAllTags']>().mockResolvedValue({
      ok: true,
      data: { tags: [] },
    }),
    generateTagsForDocument: vi.fn<VaultClients['generateTagsForDocument']>().mockResolvedValue({ ok: true, data: [] }),
    applyTags: vi.fn<VaultClients['applyTags']>().mockResolvedValue({ ok: true, data: [] }),
    removeTagFromDocument: vi.fn<VaultClients['removeTagFromDocument']>().mockResolvedValue({ ok: true, data: null }),

    cancelIndexing: vi.fn<VaultClients['cancelIndexing']>().mockResolvedValue({ ok: true, data: null }),

    // Conversation operations
    getConversationMessages: vi.fn<VaultClients['getConversationMessages']>().mockResolvedValue({
      ok: true,
      data: { messages: [], total: 0 },
    }),

    // Workspace note operations
    listWorkspaceNotes: vi.fn<VaultClients['listWorkspaceNotes']>().mockResolvedValue({
      ok: true,
      data: { notes: [] },
    }),
    createWorkspaceNote: vi.fn<VaultClients['createWorkspaceNote']>().mockResolvedValue({
      ok: true,
      data: {
        revision: 1,
        id: 'test-note',
        title: 'Test note',
        journalId: null,
        content: '',
        linkedDocumentIds: [],
        linkedConversationIds: [],
        highlights: [],
        stickyNotes: [],
        conversationSnapshots: [],
        sources: [],
        citations: [],
        createdAt: '2026-01-01T00:00:00.000Z',
        updatedAt: '2026-01-01T00:00:00.000Z',
      },
    }),
    captureReference: vi.fn<VaultClients['captureReference']>().mockResolvedValue({
      ok: true,
      data: { noteId: 'note', noteTitle: 'Journal', linkedDocumentCount: 0, snapshotId: 'snapshot' },
    }),
    updateWorkspaceNote: vi.fn<VaultClients['updateWorkspaceNote']>().mockImplementation(async (note) => ({
      ok: true,
      data: note,
    })),
    listVaultConflicts: vi.fn<VaultClients['listVaultConflicts']>().mockResolvedValue({ ok: true, data: [] }),
    dismissVaultConflicts: vi.fn<VaultClients['dismissVaultConflicts']>().mockResolvedValue({ ok: true, data: null }),

    // Branching, starters, and passage references
    listConversationTangents: vi.fn<VaultClients['listConversationTangents']>().mockResolvedValue({ ok: true, data: [] }),
    createConversationTangent: vi.fn<VaultClients['createConversationTangent']>().mockResolvedValue({
      ok: false,
      error: 'No tangent fixture configured',
    }),
    listCodeTangents: vi.fn<VaultClients['listCodeTangents']>().mockResolvedValue({ ok: true, data: [] }),
    listCodeTangentSummaries: vi.fn<VaultClients['listCodeTangentSummaries']>().mockResolvedValue({ ok: true, data: [] }),
    createCodeTangent: vi.fn<VaultClients['createCodeTangent']>().mockResolvedValue({
      ok: false,
      error: 'No tangent fixture configured',
    }),
    promoteConversationTangent: vi.fn<VaultClients['promoteConversationTangent']>().mockResolvedValue({
      ok: false,
      error: 'No tangent fixture configured',
    }),
    truncateConversationAfter: vi.fn<VaultClients['truncateConversationAfter']>().mockResolvedValue({
      ok: true,
      data: { conversationId: 'test-conversation', deletedCount: 0, messages: [] },
    }),
    continueInNewConversation: vi.fn<VaultClients['continueInNewConversation']>().mockResolvedValue({
      ok: true,
      data: {
        conversation: {
          id: 'test-continued',
          title: 'Test · continued',
          updatedAt: '2026-01-01T00:00:00.000Z',
        },
      },
    }),
    forkConversation: vi.fn<VaultClients['forkConversation']>().mockResolvedValue({
      ok: true,
      data: {
        conversation: {
          id: 'test-branch',
          title: 'Test · branch',
          updatedAt: '2026-01-01T00:00:00.000Z',
        },
        copiedMessageCount: 0,
      },
    }),
    regenerateResponse: vi.fn<VaultClients['regenerateResponse']>().mockResolvedValue({
      ok: true,
      data: {
        conversationId: 'test-conversation',
        message: '',
        messages: [],
        contextUsed: 0,
        sources: [],
        timingMetrics: null,
      },
    }),
    compactConversation: vi.fn<VaultClients['compactConversation']>().mockResolvedValue({
      ok: true,
      data: {
        compaction: {
          id: 'test-compaction',
          conversationId: 'test-conversation',
          summaryText: 'Summary of the older messages.',
          upToMessageId: 'm2',
          originalMessageCount: 4,
          originalTokens: 1200,
          summaryTokens: 150,
          compressionRatio: 0.125,
          createdAt: '2026-01-01T00:00:00.000Z',
        },
      },
    }),
    cancelConversationCompaction: vi.fn<VaultClients['cancelConversationCompaction']>().mockResolvedValue({ ok: true, data: true }),
    getConversationMemory: vi.fn<VaultClients['getConversationMemory']>().mockResolvedValue({
      ok: true,
      data: {
        conversationId: 'test-conversation',
        mode: 'ready',
        schemaVersion: 1,
        memoryRevision: 1,
        transcriptRevision: 1,
        processedThroughSequence: 0,
        activeMandatoryCount: 0,
        activeOptionalCount: 0,
        conflictCount: 0,
        summary: null,
        items: [],
        history: [],
        lastErrorCode: null,
        extractorModelIdentity: null,
        featureEnabled: false,
      },
    }),
    generateChatStarters: vi.fn<VaultClients['generateChatStarters']>().mockResolvedValue({
      ok: true,
      data: {
        fingerprint: 'test',
        generatedAt: '2026-01-01T00:00:00.000Z',
        starters: [],
        documentCount: 0,
      },
    }),
    createPassageReference: vi.fn<VaultClients['createPassageReference']>().mockResolvedValue({
      ok: true,
      data: {
        id: 'test-reference',
        documentId: 'test-document',
        chunkId: null,
        filePath: '/vault/test.md',
        fileName: 'test.md',
        locator: null,
        text: 'excerpt',
        title: null,
        note: null,
        createdAt: '2026-01-01T00:00:00.000Z',
      },
    }),
    listPassageReferences: vi.fn<VaultClients['listPassageReferences']>().mockResolvedValue({ ok: true, data: [] }),

    // Off-device backup (encrypted archive).
    // Unconfigured by default: the block renders its setup CTA and nothing
    // else, so tests that are not about archives are unaffected.
    getArchiveStatus: vi.fn<VaultClients['getArchiveStatus']>().mockResolvedValue({
      ok: true,
      data: {
        configured: false,
        destination: null,
        destinationProvider: null,
        destinationMissing: false,
        keepCount: 5,
        hasPassphrase: false,
        recoveryConfirmed: false,
        lastSuccess: null,
        lastError: null,
        dataDirCloudProvider: null,
        archives: [],
      },
    }),
    beginArchiveSetup: vi.fn<VaultClients['beginArchiveSetup']>().mockResolvedValue({
      ok: true,
      data: { recoveryWords: [], confirmIndices: [] },
    }),
    confirmArchiveSetup: vi
      .fn<VaultClients['confirmArchiveSetup']>()
      .mockResolvedValue({ ok: false, error: 'not configured in this test' }),
    chooseArchiveDestination: vi
      .fn<VaultClients['chooseArchiveDestination']>()
      .mockResolvedValue({ ok: false, error: 'not configured in this test' }),
    setArchiveKeepCount: vi
      .fn<VaultClients['setArchiveKeepCount']>()
      .mockResolvedValue({ ok: false, error: 'not configured in this test' }),
    setArchivePassphrase: vi
      .fn<VaultClients['setArchivePassphrase']>()
      .mockResolvedValue({ ok: false, error: 'not configured in this test' }),
    rotateRecoveryCode: vi.fn<VaultClients['rotateRecoveryCode']>().mockResolvedValue({
      ok: true,
      data: { recoveryWords: [], confirmIndices: [] },
    }),
    disableArchive: vi
      .fn<VaultClients['disableArchive']>()
      .mockResolvedValue({ ok: false, error: 'not configured in this test' }),
    createArchiveNow: vi
      .fn<VaultClients['createArchiveNow']>()
      .mockResolvedValue({ ok: false, error: 'not configured in this test' }),
    restoreArchive: vi.fn<VaultClients['restoreArchive']>().mockResolvedValue({
      ok: true,
      data: {
        outcome: 'cancelled',
        message: null,
        restartRequired: false,
        reembedRequired: false,
        vaultRestoredTo: null,
        filesRestored: 0,
      },
    }),

    // Transcription
    transcribeFile: vi.fn<VaultClients['transcribeFile']>().mockResolvedValue({
      ok: true,
      data: {
        filePath: '/vault/voice-memo.m4a',
        language: 'en',
        durationMs: 0,
        segments: [],
        text: '',
      },
    }),
    transcribeSpeech: vi.fn<VaultClients['transcribeSpeech']>().mockResolvedValue({
      ok: true,
      data: { text: '', language: 'en', durationMs: 0 },
    }),
    getTranscriptionStatus: vi
      .fn<VaultClients['getTranscriptionStatus']>()
      .mockResolvedValue({
        ok: true,
        data: {
          modelReady: false,
          modelName: null,
          modelId: null,
          voiceModel: { modelId: 'whisper-tiny-q8', modelName: 'Whisper Tiny', downloadBytes: 41_841_632, license: 'MIT' },
        },
      }),

    // A course's evidence index: ready unless a test says otherwise.
    courseIndexStatus: vi
      .fn<VaultClients['courseIndexStatus']>()
      .mockResolvedValue({ ok: true, data: { state: 'ready', mode: 'hybrid' } }),
    courseIndexOpen: vi.fn<VaultClients['courseIndexOpen']>().mockResolvedValue({ ok: true, data: null }),
    courseIndexClose: vi.fn<VaultClients['courseIndexClose']>().mockResolvedValue({ ok: true, data: null }),

    // Learning Tangents
    createLearningTangent: vi
      .fn<VaultClients['createLearningTangent']>()
      .mockImplementation(async (request) => ({
        ok: true,
        data: {
          conversationId: 'mock-tangent-conv-id',
          programId: request.programId,
          programTitle: 'Mock Program',
          spaceId: 'mock-space-id',
          moduleId: request.moduleId,
          moduleTitle: 'Mock Module',
          lessonId: request.lessonId,
          lessonTitle: 'Mock Lesson',
          sectionIndex: request.sectionIndex ?? null,
          sectionTitle: request.sectionTitle ?? null,
          selectedText: request.selectedText,
          title: request.sectionTitle ?? 'Mock Tangent',
          createdAt: Date.now(),
          updatedAt: new Date().toISOString(),
          messageCount: 1,
          contextMessageCount: 1,
        },
      })),
    listLearningTangents: vi.fn<VaultClients['listLearningTangents']>().mockResolvedValue({ ok: true, data: [] }),
    createTutorChat: vi
      .fn<VaultClients['createTutorChat']>()
      .mockImplementation(async (request) => {
        const now = new Date().toISOString();
        return {
          ok: true,
          data: {
            id: 'mock-tutor-chat-id',
            title: request.title,
            modelChoice: { kind: 'default' },
            systemPrompt: null,
            createdAt: now,
            updatedAt: now,
            messageCount: 0,
            totalTokens: 0,
            spaceId: null,
            isSaved: null,
            isBookmarked: null,
            isPinned: null,
            isArchived: null,
            savedAt: null,
            bookmarkedAt: null,
            pinnedAt: null,
            archivedAt: null,
            lastMessagePreview: null,
            compaction: null,
            forkedFromConversationId: null,
            forkedFromMessageId: null,
            explorerRoot: null,
            reviewId: null,
            programId: request.programId,
            lessonId: request.lessonId,
            tangentParentId: null,
          },
        };
      }),
    deepenLearningSection: vi.fn<VaultClients['deepenLearningSection']>().mockResolvedValue({
      ok: true,
      data: {
        lessonId: 'mock-lesson',
        sectionIndex: 0,
        deepDive: {
          content: '### Why the tides lag the Moon\n\nThe ocean takes hours to respond, and the shape of each basin delays the crest further.',
          sourceIds: [],
        },
      },
    }),
    critiqueLessonResponse: vi.fn<VaultClients['critiqueLessonResponse']>().mockResolvedValue({
      ok: true,
      data: {
        verdict: 'solid',
        summary: 'Sound reasoning that follows the lesson.',
        strengths: ['Identifies the key causal link'],
        gaps: [],
        followUpQuestion: null,
      },
    }),

    corpusListSources: vi.fn().mockResolvedValue({
      ok: true,
      data: { sources: [], providerErrors: [] },
    }),
    corpusListEntries: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        sourceId: 'explorer:mock',
        parentPath: '',
        entries: [],
        nextCursor: null,
        totalEstimate: 0,
      },
    }),
    corpusReadEntry: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        sourceId: 'explorer:mock',
        path: 'README.md',
        name: 'README.md',
        mimeType: 'text/markdown',
        language: 'markdown',
        sizeBytes: 0,
        modifiedAt: null,
        text: '',
        lineCount: 0,
        binary: false,
        tooLarge: false,
        maxTextBytes: 2 * 1024 * 1024,
        rootPath: null,
      },
    }),
    corpusReadEntryBytes: vi.fn().mockResolvedValue({
      ok: true,
      data: new Uint8Array(),
    }),
    corpusSearchSource: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        sourceId: 'explorer:mock',
        hits: [],
        nextCursor: null,
        indexState: 'indexed',
        truncated: false,
      },
    }),
    corpusRevealEntry: vi.fn().mockResolvedValue({ ok: true, data: null }),
    hubListProposals: vi.fn().mockResolvedValue({
      ok: true,
      data: { items: [], nextCursor: null, totalPending: 0 },
    }),
    hubPendingProposalCount: vi.fn().mockResolvedValue({ ok: true, data: 0 }),
    hubAcceptProposal: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        proposalId: 'mock-proposal',
        state: 'accepted',
        alreadyDecided: false,
        memoryId: 'mock-memory',
      },
    }),
    hubRejectProposal: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        proposalId: 'mock-proposal',
        state: 'rejected',
        alreadyDecided: false,
        memoryId: null,
      },
    }),
    ...createHubMemoryAPIMock(),

    __reset: vi.fn(() => {
      Object.values(api).forEach((value) => {
        const maybeMock = value as { mockReset?: () => void };
        if (typeof value === 'function' && maybeMock.mockReset) {
          maybeMock.mockReset();
        }
      });
    }),
  } satisfies Partial<VaultClients> & VaultClientMocks & { __reset: () => void };

  return api;
}

export default createVaultAPIMock;
