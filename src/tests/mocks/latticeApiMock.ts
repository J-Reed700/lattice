import { vi } from 'vitest';

import type { VaultClients } from '@/lib/apiClients';

/**
 * Mock implementation of VaultAPI for testing.
 *
 * The object is checked against the composed facade: every method name must
 * exist on `VaultClients` and each stub must be assignable to the real
 * signature, so a renamed or removed command fails the type-check instead of
 * surfacing as `undefined is not a function` in an unrelated test. Only the
 * surface tests actually exercise is stubbed, hence `Partial`.
 */
export function createVaultAPIMock() {
  const mockSettings = {
    indexing: {
      chunkSize: 800,
      chunkOverlap: 120,
      batchSize: 100,
      autoIndexNewFiles: true,
      fileTypes: [],
      excludePatterns: [],
    },
    search: {
      maxResults: 10,
      similarityThreshold: 0.7,
      hybridSearchAlpha: 0.5,
      retrievalTuning: {
        docShortlistCandidateMin: 48,
        docShortlistCandidateMax: 192,
        docShortlistDocMin: 10,
        docShortlistDocMax: 32,
        shortlistGateMinCandidates: 8,
        shortlistGateMinDocs: 4,
        wikiSearchMaxResults: 5,
        webSearchMaxResults: 5,
        readWebPages: true,
        deepResearchDepth: 3,
        deepResearchBranchQueries: 3,
        externalSearchMaxWikiTerms: 8,
        externalSearchMaxWebTerms: 10,
        externalSearchQueryMaxChars: 1200,
        rerankMaxCandidates: 64,
        rerankQueryMaxChars: 6000,
        sufficiencyMinTopScore: 0.35,
        sufficiencyMinTermCoverage: 0.4,
        sufficiencyRetryEnabled: true,
        overlapMinHitsForMultiTerm: 2,
        docSupportMultiHitRatioFactor: 0.35,
        docSupportSingleHitRatioFactor: 0.65,
        docSupportMultiHitRatioMin: 0.18,
        docSupportMultiHitRatioMax: 0.4,
        docSupportSingleHitRatioMin: 0.3,
        docSupportSingleHitRatioMax: 0.55,
      },
      vectorIndexCompression: { mode: 'none', dims: 512, quantization: 'i8' },
      summaryIndexEnabled: false,
    },
    llm: {
      provider: 'auto',
      model: 'llama3.2:latest',
      temperature: 0.7,
      topP: 0.8,
      topK: 20,
      repeatPenalty: 1.0,
      presencePenalty: 1.5,
      answerThinking: false,
      thinkingOverride: 'auto',
      thinkingSampling: { temperature: 1, topP: 0.95, topK: 20, presencePenalty: 1.5, repeatPenalty: 1 },
      speculativeDecoding: { mode: 'off' },
      maxTokens: 131072,
      contextWindow: 131072,
      ollamaUrl: 'http://localhost:11434',
      ollamaAuthHeaderName: '',
      timeoutSeconds: 30,
      streamResponses: true,
      prompts: {
        systemPrompt:
          "You are Lattice, a precise research assistant. Use the user's documents when available. Cite sources using [#]. Never fabricate document IDs.",
        greetingPromptTemplate:
          'The user greeted you: "{question}". Reply briefly, warmly, and offer help with their knowledge base.',
        ragPromptTemplate:
          "Answer the user's question using only the provided context. Cite sources using [#]. If you need to call get_document, use the exact Document ID shown in the context.\n\nContext:\n{context}\n\nQuestion: {question}\n\nAnswer:",
        noContextPromptTemplate:
          'The user asked: "{question}"\n\nNo relevant documents were found in their knowledge base. Respond politely and ask if they\'d like to upload or specify a document.',
      },
      verification: {
        enabled: true,
      },
      toolOutput: {
        excerptChars: 4000,
        highlightTermsMax: 8,
        templates: {
          defaultTemplate: 'Tool output:\n{json}',
          getDocumentTemplate:
            'Document ID: {document_id}\nTitle: {title}\nChunks: {chunk_count}\nExcerpt: {excerpt}{truncated}',
          semanticSearchTemplate:
            'Search results (showing {shown} of {total_found}):\n{results}',
        },
      },
      router: {
        enabled: false,
        model: 'qwen3.5-4b-q4_k_m',
        timeoutMs: 350,
        maxTokens: 120,
        temperature: 0.1,
        ambiguityThreshold: 0.62,
        preferLastDocument: true,
        promptTemplate:
          'You are a routing assistant for a knowledge base chat.\nReturn ONLY valid JSON with the fields:\n- action: "use_last_document" | "new_search" | "clarify"\n- confidence: number from 0 to 1\n- clarify_question: string or null\n- rationale: short string\n\nUser query: {query}\nHas recent document: {has_recent_document}\nRecent document title: {recent_document_title}\n\nDecide whether the user is referring to the recent document or wants a new search. If uncertain, choose "clarify".\nJSON:',
        clarifyPromptTemplate:
          'Are you asking about the recent document ({recent_document_title}), or should I search for something else?',
      },
      externalModelDirectories: [],
      customTools: [],
      boundedConversationMemory: true,
    },
    ui: {
      theme: 'system',
      fontSize: 14,
      showPreview: true,
      resultsPerPage: 10,
      enableAnimations: true,
    },
    sync: {
      syncEnabled: false,
      syncUrl: '',
      syncIntervalMinutes: 30,
      autoSync: false,
      syncOnStartup: false,
    },
    backup: {
      autoBackupEnabled: false,
      backupFrequency: 'daily',
      backupRetentionDays: 30,
      backupPath: '',
      compressBackups: true,
    },
  };

  const api = {
    // File operations
    indexFile: vi.fn().mockResolvedValue({ success: true }),
    clearIndexingFailure: vi.fn().mockResolvedValue({ ok: true, data: null }),
    deleteDocument: vi.fn().mockResolvedValue({ success: true }),

    // Model operations
    downloadModel: vi.fn().mockResolvedValue({ success: true }),
    warmUpActiveChatModel: vi.fn().mockResolvedValue({ ok: true, data: null }),
    warmUpActiveUtilityModel: vi.fn().mockResolvedValue({ ok: true, data: null }),
    unloadLocalModel: vi.fn().mockResolvedValue({ ok: true, data: true }),
    warmupStatus: vi.fn().mockResolvedValue({ ok: true, data: [] }),
    clearActiveChatModel: vi.fn().mockResolvedValue({ ok: true, data: null }),
    clearActiveEmbeddingModel: vi.fn().mockResolvedValue({ ok: true, data: null }),
    checkFirstRunStatus: vi
      .fn()
      .mockResolvedValue({ ok: true, data: JSON.stringify({ needs_setup: false }) }),
    recommendChatModels: vi.fn().mockResolvedValue({ ok: true, data: [] }),
    readModelFits: vi.fn().mockResolvedValue({ ok: true, data: [] }),
    downloadDefaultEmbeddingModel: vi.fn().mockResolvedValue({ ok: true, data: '' }),
    listLeftoverEmbeddingFiles: vi
      .fn()
      .mockResolvedValue({ ok: true, data: { paths: [], total_bytes: 0 } }),
    removeLeftoverEmbeddingFiles: vi
      .fn()
      .mockResolvedValue({ ok: true, data: { paths: [], total_bytes: 0 } }),
    getModelDownloadPath: vi
      .fn()
      .mockResolvedValue({ ok: true, data: '/tmp/lattice/models' }),

    // Settings operations
    getSettings: vi.fn().mockResolvedValue(mockSettings),
    updateSettings: vi.fn().mockResolvedValue(mockSettings),
    setCloudApiKey: vi.fn().mockResolvedValue({ ok: true, data: null }),
    getSourcesStatus: vi.fn().mockResolvedValue({ ok: true, data: { finders: [], keys: [] } }),
    saveSourceKey: vi.fn().mockResolvedValue({ ok: true, data: { finders: [], keys: [] } }),
    removeSourceKey: vi.fn().mockResolvedValue({ ok: true, data: { finders: [], keys: [] } }),
    savedWebArticle: vi.fn().mockResolvedValue({ ok: true, data: null }),
    checkSourcingAddress: vi.fn().mockResolvedValue({ ok: true, data: true }),
    // Default to the state a fresh install is really in: the reranker model is
    // downloaded on demand and is not there yet.
    getRerankerStatus: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        installed: false,
        modelName: 'Qwen/Qwen3-Reranker-0.6B',
        downloadBytes: 639_153_184,
        path: '/models/reranker/qwen3-reranker-0.6b.gguf',
      },
    }),
    downloadReranker: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        installed: true,
        modelName: 'Qwen/Qwen3-Reranker-0.6B',
        downloadBytes: 639_153_184,
        path: '/models/reranker/qwen3-reranker-0.6b.gguf',
      },
    }),
    removeReranker: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        installed: false,
        modelName: 'Qwen/Qwen3-Reranker-0.6B',
        downloadBytes: 639_153_184,
        path: '/models/reranker/qwen3-reranker-0.6b.gguf',
      },
    }),
    getRemoteAuthHeaderStatus: vi.fn().mockResolvedValue({ ok: true, data: { ollama: false, llamaCpp: false } }),
    saveRemoteAuthHeaderValue: vi.fn().mockResolvedValue({ ok: true, data: null }),
    testLlamaCppConnection: vi.fn().mockResolvedValue({ ok: true, data: { endpoint: '/v1/chat/completions', models: ['test-model'] } }),
  testOllamaConnection: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        endpoint: 'http://localhost:11434',
        models: [],
      },
    }),

    // Tag operations
    getDocumentTags: vi.fn().mockResolvedValue({
      ok: true,
      data: { documentId: 'test-document', tags: [] },
    }),
    listAllTags: vi.fn().mockResolvedValue({
      ok: true,
      data: { tags: [] },
    }),
    generateTagsForDocument: vi.fn().mockResolvedValue({ ok: true, data: [] }),
    applyTags: vi.fn().mockResolvedValue({ ok: true, data: [] }),
    removeTagFromDocument: vi.fn().mockResolvedValue({ ok: true, data: null }),

    cancelIndexing: vi.fn().mockResolvedValue({ success: true }),

    // Conversation operations
    getConversationMessages: vi.fn().mockResolvedValue({
      ok: true,
      data: { messages: [], total: 0 },
    }),

    // Workspace note operations
    listWorkspaceNotes: vi.fn().mockResolvedValue({
      ok: true,
      data: { notes: [] },
    }),
    createWorkspaceNote: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        id: 'test-note',
        title: 'Test note',
        content: '',
        linkedDocumentIds: [],
        linkedConversationIds: [],
        highlights: [],
        stickyNotes: [],
        conversationSnapshots: [],
        createdAt: '2026-01-01T00:00:00.000Z',
        updatedAt: '2026-01-01T00:00:00.000Z',
      },
    }),
    captureReference: vi.fn().mockResolvedValue({ ok: true, data: { noteId: 'note', noteTitle: 'Journal', linkedDocumentCount: 0, snapshotId: 'snapshot' } }),
    updateWorkspaceNote: vi.fn().mockImplementation(async (note) => ({
      ok: true,
      data: note,
    })),
    listVaultConflicts: vi.fn().mockResolvedValue({ ok: true, data: [] }),
    dismissVaultConflicts: vi.fn().mockResolvedValue({ ok: true, data: null }),

    // Branching, starters, and passage references
    listConversationTangents: vi.fn().mockResolvedValue({ ok: true, data: [] }),
    createConversationTangent: vi.fn().mockResolvedValue({ ok: false, error: 'No tangent fixture configured' }),
    listCodeTangents: vi.fn().mockResolvedValue({ ok: true, data: [] }),
    listCodeTangentSummaries: vi.fn().mockResolvedValue({ ok: true, data: [] }),
    createCodeTangent: vi.fn().mockResolvedValue({ ok: false, error: 'No tangent fixture configured' }),
    promoteConversationTangent: vi.fn().mockResolvedValue({ ok: false, error: 'No tangent fixture configured' }),
    truncateConversationAfter: vi.fn().mockResolvedValue({
      ok: true,
      data: { conversationId: 'test-conversation', deletedCount: 0, messages: [] },
    }),
    continueInNewConversation: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        conversation: {
          id: 'test-continued',
          title: 'Test · continued',
          updatedAt: '2026-01-01T00:00:00.000Z',
        },
      },
    }),
    forkConversation: vi.fn().mockResolvedValue({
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
    regenerateResponse: vi.fn().mockResolvedValue({
      ok: true,
      data: { conversationId: 'test-conversation', messages: [], contextUsed: 0 },
    }),
    compactConversation: vi.fn().mockResolvedValue({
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
    getConversationMemory: vi.fn().mockResolvedValue({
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
    generateChatStarters: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        fingerprint: 'test',
        generatedAt: '2026-01-01T00:00:00.000Z',
        starters: [],
        documentCount: 0,
      },
    }),
    createPassageReference: vi.fn().mockResolvedValue({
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
    listPassageReferences: vi.fn().mockResolvedValue({ ok: true, data: [] }),

    // Off-device backup (encrypted archive).
    // Unconfigured by default: the block renders its setup CTA and nothing
    // else, so tests that are not about archives are unaffected.
    getArchiveStatus: vi.fn().mockResolvedValue({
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
    beginArchiveSetup: vi.fn().mockResolvedValue({
      ok: true,
      data: { recoveryWords: [], confirmIndices: [] },
    }),
    confirmArchiveSetup: vi
      .fn()
      .mockResolvedValue({ ok: false, error: 'not configured in this test' }),
    chooseArchiveDestination: vi
      .fn()
      .mockResolvedValue({ ok: false, error: 'not configured in this test' }),
    setArchiveKeepCount: vi
      .fn()
      .mockResolvedValue({ ok: false, error: 'not configured in this test' }),
    setArchivePassphrase: vi
      .fn()
      .mockResolvedValue({ ok: false, error: 'not configured in this test' }),
    rotateRecoveryCode: vi.fn().mockResolvedValue({
      ok: true,
      data: { recoveryWords: [], confirmIndices: [] },
    }),
    disableArchive: vi
      .fn()
      .mockResolvedValue({ ok: false, error: 'not configured in this test' }),
    createArchiveNow: vi
      .fn()
      .mockResolvedValue({ ok: false, error: 'not configured in this test' }),
    restoreArchive: vi.fn().mockResolvedValue({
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
    transcribeFile: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        filePath: '/vault/voice-memo.m4a',
        language: 'en',
        durationMs: 0,
        segments: [],
        text: '',
      },
    }),
    transcribeSpeech: vi.fn().mockResolvedValue({ ok: true, data: { text: '', language: 'en', durationMs: 0 } }),
    getTranscriptionStatus: vi
      .fn()
      .mockResolvedValue({ ok: true, data: {
        modelReady: false,
        modelName: null,
        voiceModel: { modelId: 'whisper-tiny-q8', modelName: 'Whisper Tiny', downloadBytes: 41_841_632, license: 'MIT' },
      } }),

    // A course's evidence index: ready unless a test says otherwise.
    courseIndexStatus: vi
      .fn()
      .mockResolvedValue({ ok: true, data: { state: 'ready', mode: 'hybrid' } }),
    courseIndexOpen: vi.fn().mockResolvedValue({ ok: true, data: null }),
    courseIndexClose: vi.fn().mockResolvedValue({ ok: true, data: null }),

    // Learning Tangents
    createLearningTangent: vi
      .fn()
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
    listLearningTangents: vi.fn().mockResolvedValue({ ok: true, data: [] }),
    createTutorChat: vi
      .fn()
      .mockImplementation(async (request) => ({
        ok: true,
        data: {
          id: 'mock-tutor-chat-id',
          title: request.title,
          programId: request.programId,
          lessonId: request.lessonId,
          updatedAt: new Date().toISOString(),
        },
      })),
    deepenLearningSection: vi.fn().mockResolvedValue({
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
    critiqueLessonResponse: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        verdict: 'solid',
        summary: 'Sound reasoning that follows the lesson.',
        strengths: ['Identifies the key causal link'],
        gaps: [],
        followUpQuestion: null,
      },
    }),

    getLocalAiDiagnostics: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        overallStatus: 'healthy',
        checkedAt: new Date().toISOString(),
        hardware: {
          platform: 'macOS',
          cpuArchitecture: 'aarch64',
          cpuModel: 'Apple M3 Pro',
          cpuCores: 12,
          appleSilicon: true,
          totalRamGb: 36,
          availableRamGb: 24,
          accelerationBackend: 'Metal',
          gpuName: 'Apple M3 Pro',
          gpuVramGb: 27,
          unifiedMemory: true,
          recommendedQuantizationTier: 'Q6_K / Q4_K_M (High quality)',
          recommendedQuantizationDetail: '27 GB unified memory fits 8B–24B models cleanly.',
        },
        sidecar: {
          status: 'ok',
          binaryName: 'llama-server',
          resolvedPath: '/Applications/Lattice.app/Contents/MacOS/llama-server',
          exists: true,
          executable: true,
          version: 'version: 9000',
          summary: 'Ready (version: 9000)',
          actionableFix: null,
        },
        chatModel: {
          status: 'ok',
          provider: 'local',
          modelName: 'Qwen3 8B',
          modelId: 'qwen3-8b',
          endpoint: 'bundled llama-server',
          reachable: true,
          loaded: true,
          availableModels: [],
          summary: 'Loaded and ready on bundled llama-server.',
          actionableFix: null,
        },
        embeddingModel: {
          status: 'ok',
          modelName: 'Qwen3 Embedding 0.6B',
          modelId: 'qwen3-embedding-0.6b',
          loaded: true,
          modelDimension: 1024,
          summary: 'Loaded and ready (1024 dimensions).',
          actionableFix: null,
        },
        vectorIndex: {
          status: 'ok',
          boundIdentity: 'sha256:mock',
          indexDimension: 1024,
          modelDimension: 1024,
          dimensionCompatible: true,
          indexedVectors: 10,
          totalChunks: 10,
          compression: 'Full (f32)',
          summary: 'Ready (1024d, Full (f32)).',
          actionableFix: null,
        },
        loadedRuntimeModels: [],
      },
    }),
    reconnectLocalAi: vi.fn().mockResolvedValue({
      ok: true,
      data: {
        overallStatus: 'healthy',
        checkedAt: new Date().toISOString(),
        hardware: {
          platform: 'macOS',
          cpuArchitecture: 'aarch64',
          cpuModel: 'Apple M3 Pro',
          cpuCores: 12,
          appleSilicon: true,
          totalRamGb: 36,
          availableRamGb: 24,
          accelerationBackend: 'Metal',
          gpuName: 'Apple M3 Pro',
          gpuVramGb: 27,
          unifiedMemory: true,
          recommendedQuantizationTier: 'Q6_K / Q4_K_M (High quality)',
          recommendedQuantizationDetail: '27 GB unified memory fits 8B–24B models cleanly.',
        },
        sidecar: {
          status: 'ok',
          binaryName: 'llama-server',
          resolvedPath: '/Applications/Lattice.app/Contents/MacOS/llama-server',
          exists: true,
          executable: true,
          version: 'version: 9000',
          summary: 'Ready (version: 9000)',
          actionableFix: null,
        },
        chatModel: {
          status: 'ok',
          provider: 'local',
          modelName: 'Qwen3 8B',
          modelId: 'qwen3-8b',
          endpoint: 'bundled llama-server',
          reachable: true,
          loaded: true,
          availableModels: [],
          summary: 'Loaded and ready on bundled llama-server.',
          actionableFix: null,
        },
        embeddingModel: {
          status: 'ok',
          modelName: 'Qwen3 Embedding 0.6B',
          modelId: 'qwen3-embedding-0.6b',
          loaded: true,
          modelDimension: 1024,
          summary: 'Loaded and ready (1024 dimensions).',
          actionableFix: null,
        },
        vectorIndex: {
          status: 'ok',
          boundIdentity: 'sha256:mock',
          indexDimension: 1024,
          modelDimension: 1024,
          dimensionCompatible: true,
          indexedVectors: 10,
          totalChunks: 10,
          compression: 'Full (f32)',
          summary: 'Ready (1024d, Full (f32)).',
          actionableFix: null,
        },
        loadedRuntimeModels: [],
      },
    }),

    __reset: vi.fn(() => {
      Object.values(api).forEach((value) => {
        const maybeMock = value as { mockReset?: () => void };
        if (typeof value === 'function' && maybeMock.mockReset) {
          maybeMock.mockReset();
        }
      });
    }),
  } satisfies Partial<VaultClients> & { __reset: () => void };

  return api;
}

export default createVaultAPIMock;
