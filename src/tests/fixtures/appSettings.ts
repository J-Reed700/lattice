/**
 * One complete `AppSettings` document for tests.
 *
 * The settings repository is the source of truth for every settings surface,
 * so tests that render one need a whole document to hand back from
 * `getSettings`. Building it here keeps the shape in one place: when the Rust
 * DTO grows a category, exactly one fixture has to follow it.
 */

import type { AppSettings } from '../../types/api/settings';

export function makeAppSettings(overrides: Partial<AppSettings> = {}): AppSettings {
  return {
    indexing: {
      chunkSize: 1000,
      autoIndexNewFiles: true,
      fileTypes: ['pdf'],
      indexedPaths: [],
      excludePatterns: [],
    },
    search: {
      maxResults: 10,
      retrievalTuning: {
        wikiSearchMaxResults: 5,
        webSearchMaxResults: 5,
        readWebPages: true,
        webPageFetchTimeoutSecs: 12,
        deepResearchDepth: 3,
        deepResearchBranchQueries: 3,
        externalSearchMaxWikiTerms: 8,
        externalSearchMaxWebTerms: 12,
        externalSearchQueryMaxChars: 220,
        rerankMaxCandidates: 12,
        rerankQueryMaxChars: 1000,
        sufficiencyMinTopScore: 0.35,
        sufficiencyMinTermCoverage: 0.4,
        sufficiencyRetryEnabled: true,
      },
      vectorIndexCompression: { mode: 'none', dims: 512, quantization: 'i8' },
      summaryIndexEnabled: false,
    },
    llm: {
      provider: 'auto',
      llamaCpp: { url: 'http://localhost:8080', model: '', authHeaderName: '' },
      model: 'gpt-oss:20b',
      temperature: 0.7,
      topP: 0.8,
      topK: 20,
      repeatPenalty: 1.0,
      presencePenalty: 1.5,
      answerThinking: false,
      thinkingOverride: 'auto',
      thinkingSampling: { temperature: 1, topP: 0.95, topK: 20, presencePenalty: 1.5, repeatPenalty: 1 },
      speculativeDecoding: { mode: 'off' },
      maxTokens: 2048,
      contextWindow: 8192,
      localContextWindow: null,
      localModelConfigs: {},
      visionDeclarations: {},
      modelWindows: {},
      ollamaUrl: 'http://localhost:11434',
      ollamaConfigured: false,
      ollamaUtilityModel: '',
      ollamaAuthHeaderName: '',
      timeoutSeconds: 30,
      streamResponses: true,
      prompts: {
        systemPrompt: '',
        greetingPromptTemplate: '',
        ragPromptTemplate: '',
        noContextPromptTemplate: '',
      },
      verification: { enabled: false, temperature: 0, topP: 1, topK: 1 },
      toolOutput: {
        excerptChars: 220,
        highlightTermsMax: 6,
        templates: {
          defaultTemplate: '',
          getDocumentTemplate: '',
          semanticSearchTemplate: '',
        },
      },
      router: {
        enabled: false,
        model: 'phi',
        timeoutMs: 7000,
        maxTokens: 256,
        temperature: 0.1,
        ambiguityThreshold: 0.5,
        preferLastDocument: false,
        promptTemplate: '',
        clarifyPromptTemplate: '',
      },
      learningModel: null,
      verifierModel: null,
      utilityModel: null,
      externalModelDirectories: [],
      customTools: [],
      boundedConversationMemory: true,
    },
    ui: {
      theme: 'system',
      fontSize: 14,
      showPreview: true,
      resultsPerPage: 20,
      enableAnimations: true,
    },
    sync: {
      syncEnabled: false,
      syncUrl: '',
      syncIntervalMinutes: 5,
      autoSync: false,
      syncOnStartup: false,
    },
    backup: {
      autoBackupEnabled: false,
      backupFrequency: 'daily',
      backupRetentionDays: 7,
      backupPath: '',
      compressBackups: true,
    },
    privacy: {
      telemetryEnabled: false,
      crashReporting: false,
    },
    vault: {
      vaultPath: '',
      enabled: false,
      watchExternalChanges: false,
    },
    onboarding: {
      firstRunDismissed: false,
    },
    sourcing: {
      finders: {},
      searxngUrl: null,
      contact: null,
      archiveFallback: true,
      finderConcurrency: 4,
    },
    ...overrides,
  };
}
